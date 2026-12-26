import AVFoundation
import Foundation
import Observation
import UniformTypeIdentifiers

/// Immutable snapshot of active voice-note playback passed into `UiRenderCallbacks`
/// so `UiNodeView` audio cards update their playhead, scrub bar, and sticky speed badge cleanly.
public struct ActiveVoicePlayback: Equatable, Sendable {
    public let audioId: String
    public let isPlaying: Bool
    public let progress: Double
    public let positionMs: UInt64
    public let durationMs: UInt64
    public let speed: Float

    public init(
        audioId: String,
        isPlaying: Bool,
        progress: Double,
        positionMs: UInt64,
        durationMs: UInt64,
        speed: Float
    ) {
        self.audioId = audioId
        self.isPlaying = isPlaying
        self.progress = progress
        self.positionMs = positionMs
        self.durationMs = durationMs
        self.speed = speed
    }
}

/// Single-clip in-memory FLAC/audio player backed by `AVAudioPlayer(data:)` with:
/// - Single-player lockout (starting clip B stops clip A; zero auto-advance)
/// - Sticky pitch-preserving playback speed (`1× / 1.5× / 2×` via `enableRate = true`)
/// - 48-bar waveform normalization and drag-to-scrub seeking
@MainActor
@Observable
public final class VoicePlayer: NSObject, AVAudioPlayerDelegate {
    nonisolated public static let waveformBarCount: Int = 48
    nonisolated public static let flacFileTypeHint: String = UTType(filenameExtension: "flac")?.identifier ?? "org.xiph.flac"

    public private(set) var activePlayback: ActiveVoicePlayback?
    public private(set) var stickySpeed: Float = 1.0

    private var player: AVAudioPlayer?
    private var activeAudioId: String?
    private var fallbackDurationMs: UInt64 = 0
    private var tickerTask: Task<Void, Never>?

    public override init() {
        super.init()
    }

    // MARK: - Pure Helpers

    nonisolated public static func nextSpeed(_ current: Float) -> Float {
        if abs(current - 1.0) < 0.05 { return 1.5 }
        if abs(current - 1.5) < 0.05 { return 2.0 }
        return 1.0
    }

    nonisolated public static func speedLabel(_ speed: Float) -> String {
        if abs(speed - 1.5) < 0.05 { return "1.5×" }
        if abs(speed - 2.0) < 0.05 { return "2×" }
        return "1×"
    }

    nonisolated public static func formatDurationMs(_ ms: UInt64) -> String {
        let totalSecs = Int(ms / 1000)
        return String(format: "%d:%02d", totalSecs / 60, totalSecs % 60)
    }

    /// Resamples an arbitrary byte waveform (`0...255`) into `barCount` (`48`) normalized levels in `0.12...1.0`.
    nonisolated public static func resampleWaveform(_ raw: Data, barCount: Int = VoicePlayer.waveformBarCount) -> [Double] {
        guard barCount > 0 else { return [] }
        guard !raw.isEmpty else {
            return Array(repeating: 0.22, count: barCount)
        }
        let bytes = Array(raw)
        var out: [Double] = []
        out.reserveCapacity(barCount)
        for i in 0..<barCount {
            let start = (i * bytes.count) / barCount
            let end = max(start + 1, ((i + 1) * bytes.count) / barCount)
            var peak: UInt8 = 0
            for idx in start..<min(end, bytes.count) {
                if bytes[idx] > peak { peak = bytes[idx] }
            }
            let frac = Double(peak) / 255.0
            out.append(min(max(frac, 0.14), 1.0))
        }
        return out
    }

    // MARK: - Playback Controls

    public func togglePlay(audioId: String, durationMs: UInt64, loadBytes: () -> Data?) throws {
        if activeAudioId == audioId, let existing = player {
            if existing.isPlaying {
                existing.pause()
                stopTicker()
                publishState(isPlaying: false)
            } else {
                configurePlaybackSession()
                if existing.duration > 0, existing.currentTime >= existing.duration - 0.03 {
                    existing.currentTime = 0
                }
                existing.rate = stickySpeed
                existing.play()
                startTicker()
                publishState(isPlaying: true)
            }
            return
        }

        stop()
        guard let bytes = loadBytes(), !bytes.isEmpty else {
            throw NSError(
                domain: "SubverseVoicePlayer",
                code: 1,
                userInfo: [NSLocalizedDescriptionKey: "Voice note audio is still syncing from peers."]
            )
        }

        configurePlaybackSession()
        let audioPlayer: AVAudioPlayer
        if let flacPlayer = try? AVAudioPlayer(data: bytes, fileTypeHint: Self.flacFileTypeHint) {
            audioPlayer = flacPlayer
        } else {
            audioPlayer = try AVAudioPlayer(data: bytes)
        }
        audioPlayer.delegate = self
        audioPlayer.enableRate = true
        audioPlayer.rate = stickySpeed
        audioPlayer.prepareToPlay()

        self.player = audioPlayer
        self.activeAudioId = audioId
        self.fallbackDurationMs = durationMs

        audioPlayer.play()
        startTicker()
        publishState(isPlaying: true)
    }

    public func seek(audioId: String, durationMs: UInt64, fraction: Double, loadBytes: () -> Data?) {
        let clamped = min(max(fraction, 0.0), 1.0)
        if activeAudioId != audioId || player == nil {
            guard let bytes = loadBytes(), !bytes.isEmpty else { return }
            stop()
            let loaded = (try? AVAudioPlayer(data: bytes, fileTypeHint: Self.flacFileTypeHint))
                ?? (try? AVAudioPlayer(data: bytes))
            guard let audioPlayer = loaded else { return }
            audioPlayer.delegate = self
            audioPlayer.enableRate = true
            audioPlayer.rate = stickySpeed
            audioPlayer.prepareToPlay()
            self.player = audioPlayer
            self.activeAudioId = audioId
            self.fallbackDurationMs = durationMs
        }

        guard let existing = player else { return }
        let totalSecs = existing.duration > 0 ? existing.duration : Double(durationMs) / 1000.0
        if totalSecs > 0 {
            existing.currentTime = totalSecs * clamped
        }
        publishState(isPlaying: existing.isPlaying)
    }

    public func cycleSpeed() {
        stickySpeed = Self.nextSpeed(stickySpeed)
        if let existing = player {
            existing.rate = stickySpeed
            publishState(isPlaying: existing.isPlaying)
        }
    }

    public func stop() {
        stopTicker()
        player?.stop()
        player = nil
        activeAudioId = nil
        fallbackDurationMs = 0
        activePlayback = nil
    }

    // MARK: - AVAudioPlayerDelegate

    nonisolated public func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
        Task { @MainActor [weak self] in
            self?.handlePlaybackFinished()
        }
    }

    nonisolated public func audioPlayerDecodeErrorDidOccur(_ player: AVAudioPlayer, error: (any Error)?) {
        Task { @MainActor [weak self] in
            self?.stop()
        }
    }

    private func handlePlaybackFinished() {
        stopTicker()
        player?.currentTime = 0
        publishState(isPlaying: false)
    }

    // MARK: - Internal State & Session

    private func configurePlaybackSession() {
        #if os(iOS)
        let session = AVAudioSession.sharedInstance()
        try? session.setCategory(.playback, mode: .spokenAudio, options: [.duckOthers])
        try? session.setActive(true, options: [])
        #endif
    }

    private func startTicker() {
        stopTicker()
        tickerTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(60))
                guard let self, let existing = self.player else { break }
                self.publishState(isPlaying: existing.isPlaying)
                if !existing.isPlaying { break }
            }
        }
    }

    private func stopTicker() {
        tickerTask?.cancel()
        tickerTask = nil
    }

    private func publishState(isPlaying: Bool) {
        guard let audioId = activeAudioId, let existing = player else {
            activePlayback = nil
            return
        }
        let durMs: UInt64 = existing.duration > 0
            ? UInt64((existing.duration * 1000.0).rounded())
            : fallbackDurationMs
        let posMs = min(durMs, UInt64(max(0.0, (existing.currentTime * 1000.0).rounded())))
        let progress = durMs > 0 ? min(max(Double(posMs) / Double(durMs), 0.0), 1.0) : 0.0
        activePlayback = ActiveVoicePlayback(
            audioId: audioId,
            isPlaying: isPlaying,
            progress: progress,
            positionMs: posMs,
            durationMs: durMs,
            speed: stickySpeed
        )
    }
}
