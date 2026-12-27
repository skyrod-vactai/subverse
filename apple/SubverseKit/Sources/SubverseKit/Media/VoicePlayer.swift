import AVFoundation
import Dispatch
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

private struct PlaybackEngineSnapshot: Sendable {
    let isPlaying: Bool
    let currentTimeSecs: Double
    let durationSecs: Double
}

/// Dedicated background actor owning `AVAudioPlayer` creation, preparation, transport controls,
/// and `AudioSessionCoordinator` transitions so CoreAudio/AVAudioSession I/O never touches `@MainActor`.
private actor VoicePlaybackWorker {
    private let queue = DispatchSerialQueue(
        label: "org.skyrod.subverse.voice-player",
        qos: .userInitiated
    )

    nonisolated var unownedExecutor: UnownedSerialExecutor {
        queue.asUnownedSerialExecutor()
    }

    private var pendingChain: Task<Void, Never>?
    private var player: AVAudioPlayer?
    private var loadedAudioId: String?

    func startOrResume(
        audioId: String,
        bytes: Data?,
        speed: Float,
        initialFraction: Double?,
        delegate: VoicePlayer
    ) async throws -> PlaybackEngineSnapshot {
        let previous = pendingChain
        let task = Task<PlaybackEngineSnapshot, any Error> {
            _ = await previous?.value
            return try await self.performStartOrResume(
                audioId: audioId,
                bytes: bytes,
                speed: speed,
                initialFraction: initialFraction,
                delegate: delegate
            )
        }
        pendingChain = Task {
            _ = try? await task.value
        }
        return try await task.value
    }

    func pause(audioId: String) async -> PlaybackEngineSnapshot? {
        let previous = pendingChain
        let task = Task<PlaybackEngineSnapshot?, Never> {
            _ = await previous?.value
            return await self.performPause(audioId: audioId)
        }
        pendingChain = Task {
            _ = await task.value
        }
        return await task.value
    }

    func seek(
        audioId: String,
        bytes: Data?,
        speed: Float,
        fraction: Double,
        delegate: VoicePlayer
    ) async -> PlaybackEngineSnapshot? {
        let previous = pendingChain
        let task = Task<PlaybackEngineSnapshot?, Never> {
            _ = await previous?.value
            return self.performSeek(
                audioId: audioId,
                bytes: bytes,
                speed: speed,
                fraction: fraction,
                delegate: delegate
            )
        }
        pendingChain = Task {
            _ = await task.value
        }
        return await task.value
    }

    func setRate(_ speed: Float) async -> PlaybackEngineSnapshot? {
        let previous = pendingChain
        let task = Task<PlaybackEngineSnapshot?, Never> {
            _ = await previous?.value
            guard let existing = self.player else { return nil }
            existing.rate = speed
            return self.makeSnapshot(of: existing)
        }
        pendingChain = Task {
            _ = await task.value
        }
        return await task.value
    }

    func stopAll() async {
        let previous = pendingChain
        let task = Task {
            _ = await previous?.value
            await self.performStopAll()
        }
        pendingChain = task
        await task.value
    }

    func rewindOnFinish(playerObjectId: ObjectIdentifier) async -> PlaybackEngineSnapshot? {
        let previous = pendingChain
        let task = Task<PlaybackEngineSnapshot?, Never> {
            _ = await previous?.value
            guard let existing = self.player, ObjectIdentifier(existing) == playerObjectId else {
                return nil
            }
            existing.currentTime = 0
            await AudioSessionCoordinator.shared.deactivate(ifCurrent: .playback)
            return PlaybackEngineSnapshot(
                isPlaying: false,
                currentTimeSecs: 0,
                durationSecs: existing.duration
            )
        }
        pendingChain = Task {
            _ = await task.value
        }
        return await task.value
    }

    func stopOnDecodeError(playerObjectId: ObjectIdentifier) async -> Bool {
        let previous = pendingChain
        let task = Task<Bool, Never> {
            _ = await previous?.value
            guard let existing = self.player, ObjectIdentifier(existing) == playerObjectId else {
                return false
            }
            await self.performStopAll()
            return true
        }
        pendingChain = Task {
            _ = await task.value
        }
        return await task.value
    }

    func pollSnapshot(expectedAudioId: String) -> PlaybackEngineSnapshot? {
        guard loadedAudioId == expectedAudioId, let existing = player else {
            return nil
        }
        return makeSnapshot(of: existing)
    }

    // MARK: - Serialized Worker Operations

    private func performStartOrResume(
        audioId: String,
        bytes: Data?,
        speed: Float,
        initialFraction: Double?,
        delegate: VoicePlayer
    ) async throws -> PlaybackEngineSnapshot {
        if loadedAudioId == audioId, let existing = player {
            await AudioSessionCoordinator.shared.activatePlayback()
            if let frac = initialFraction, existing.duration > 0 {
                existing.currentTime = existing.duration * min(max(frac, 0.0), 1.0)
            } else if existing.duration > 0, existing.currentTime >= existing.duration - 0.03 {
                existing.currentTime = 0
            }
            existing.rate = speed
            let started = existing.play()
            if !started {
                await AudioSessionCoordinator.shared.deactivate(ifCurrent: .playback)
                throw NSError(
                    domain: "SubverseVoicePlayer",
                    code: 2,
                    userInfo: [NSLocalizedDescriptionKey: "Unable to start voice note playback."]
                )
            }
            return makeSnapshot(of: existing)
        }

        player?.stop()
        player = nil
        loadedAudioId = nil

        guard let rawBytes = bytes, !rawBytes.isEmpty else {
            await AudioSessionCoordinator.shared.deactivate(ifCurrent: .playback)
            throw NSError(
                domain: "SubverseVoicePlayer",
                code: 1,
                userInfo: [NSLocalizedDescriptionKey: "Voice note audio is still syncing from peers."]
            )
        }

        await AudioSessionCoordinator.shared.activatePlayback()

        let audioPlayer: AVAudioPlayer
        do {
            audioPlayer = try buildPlayer(from: rawBytes, speed: speed, delegate: delegate)
        } catch {
            await AudioSessionCoordinator.shared.deactivate(ifCurrent: .playback)
            throw error
        }

        if let frac = initialFraction, audioPlayer.duration > 0 {
            audioPlayer.currentTime = audioPlayer.duration * min(max(frac, 0.0), 1.0)
        }

        guard audioPlayer.play() else {
            await AudioSessionCoordinator.shared.deactivate(ifCurrent: .playback)
            throw NSError(
                domain: "SubverseVoicePlayer",
                code: 2,
                userInfo: [NSLocalizedDescriptionKey: "Unable to start voice note playback."]
            )
        }

        self.player = audioPlayer
        self.loadedAudioId = audioId
        return makeSnapshot(of: audioPlayer)
    }

    private func performPause(audioId: String) async -> PlaybackEngineSnapshot? {
        guard loadedAudioId == audioId, let existing = player else {
            await AudioSessionCoordinator.shared.deactivate(ifCurrent: .playback)
            return nil
        }
        existing.pause()
        await AudioSessionCoordinator.shared.deactivate(ifCurrent: .playback)
        return makeSnapshot(of: existing)
    }

    private func performSeek(
        audioId: String,
        bytes: Data?,
        speed: Float,
        fraction: Double,
        delegate: VoicePlayer
    ) -> PlaybackEngineSnapshot? {
        let clamped = min(max(fraction, 0.0), 1.0)
        if loadedAudioId != audioId || player == nil {
            guard let rawBytes = bytes, !rawBytes.isEmpty else { return nil }
            player?.stop()
            player = nil
            loadedAudioId = nil
            guard let prepared = try? buildPlayer(from: rawBytes, speed: speed, delegate: delegate) else {
                return nil
            }
            player = prepared
            loadedAudioId = audioId
        }
        guard let existing = player else { return nil }
        if existing.duration > 0 {
            existing.currentTime = existing.duration * clamped
        }
        return makeSnapshot(of: existing)
    }

    private func performStopAll() async {
        player?.stop()
        player = nil
        loadedAudioId = nil
        await AudioSessionCoordinator.shared.deactivate(ifCurrent: .playback)
    }

    private func buildPlayer(
        from rawBytes: Data,
        speed: Float,
        delegate: VoicePlayer
    ) throws -> AVAudioPlayer {
        let normalized = VoicePlayer.normalizeFlacStreamInfo(rawBytes)
        let audioPlayer: AVAudioPlayer
        if let flacPlayer = try? AVAudioPlayer(data: normalized, fileTypeHint: VoicePlayer.flacFileTypeHint) {
            audioPlayer = flacPlayer
        } else {
            audioPlayer = try AVAudioPlayer(data: normalized)
        }
        audioPlayer.delegate = delegate
        audioPlayer.enableRate = true
        audioPlayer.rate = speed
        _ = audioPlayer.prepareToPlay()
        return audioPlayer
    }

    private func makeSnapshot(of player: AVAudioPlayer) -> PlaybackEngineSnapshot {
        PlaybackEngineSnapshot(
            isPlaying: player.isPlaying,
            currentTimeSecs: player.currentTime,
            durationSecs: player.duration
        )
    }
}

/// Single-clip in-memory FLAC/audio player backed by `AVAudioPlayer(data:)` with:
/// - Single-player lockout (starting clip B stops clip A; zero auto-advance)
/// - Sticky pitch-preserving playback speed (`1× / 1.5× / 2×` via `enableRate = true`)
/// - 48-bar waveform normalization and drag-to-scrub seeking
/// - Off-main-thread `AVAudioSession` activation/deactivation (`activate`/`deactivate` on iOS 27+)
@MainActor
@Observable
public final class VoicePlayer: NSObject, AVAudioPlayerDelegate {
    nonisolated public static let waveformBarCount: Int = 48
    nonisolated public static let flacFileTypeHint: String = UTType(filenameExtension: "flac")?.identifier ?? "org.xiph.flac"

    public private(set) var activePlayback: ActiveVoicePlayback?
    public private(set) var stickySpeed: Float = 1.0

    private let worker = VoicePlaybackWorker()
    private var activeAudioId: String?
    private var activeBytes: Data?
    private var fallbackDurationMs: UInt64 = 0
    private var knownDurationMs: UInt64 = 0
    private var pendingSeekFraction: Double?
    private var isPlayingIntent: Bool = false
    private var generation: UInt64 = 0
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

    /// Resamples an arbitrary byte waveform (`0...255`) into `barCount` (`48`) normalized levels in `0.14...1.0`.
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

    /// Normalizes fixed-blocksize (`0xFFF8`) FLAC `STREAMINFO` headers produced by `flacenc`
    /// where `min_block_size` was lowered to the trailing frame's sample count rather than matching
    /// `max_block_size` per RFC 9639 §8.2 (preventing CoreAudio `AudioQueueNew` error `2003329396`).
    nonisolated public static func normalizeFlacStreamInfo(_ raw: Data) -> Data {
        guard raw.count >= 44 else { return raw }
        let bytes = [UInt8](raw)
        guard bytes[0] == 0x66, bytes[1] == 0x4C, bytes[2] == 0x61, bytes[3] == 0x43 else {
            return raw
        }
        guard (bytes[4] & 0x7F) == 0,
              bytes[5] == 0x00, bytes[6] == 0x00, bytes[7] == 0x22
        else {
            return raw
        }
        let minBlock = (UInt16(bytes[8]) << 8) | UInt16(bytes[9])
        let maxBlock = (UInt16(bytes[10]) << 8) | UInt16(bytes[11])
        guard minBlock > 0, minBlock < maxBlock else {
            return raw
        }

        var offset = 4
        while offset + 4 <= bytes.count {
            let header = bytes[offset]
            let isLast = (header & 0x80) != 0
            let length = (Int(bytes[offset + 1]) << 16)
                | (Int(bytes[offset + 2]) << 8)
                | Int(bytes[offset + 3])
            offset += 4 + length
            if isLast { break }
        }
        guard offset + 2 <= bytes.count,
              bytes[offset] == 0xFF,
              bytes[offset + 1] == 0xF8
        else {
            return raw
        }

        var patched = raw
        let base = patched.startIndex
        patched[base + 8] = bytes[10]
        patched[base + 9] = bytes[11]
        return patched
    }

    // MARK: - Playback Controls

    public func togglePlay(audioId: String, durationMs: UInt64, loadBytes: () -> Data?) throws {
        if activeAudioId == audioId {
            if isPlayingIntent {
                generation &+= 1
                let gen = generation
                isPlayingIntent = false
                stopTicker()
                publishOptimistic(isPlaying: false)
                let worker = self.worker
                Task { @MainActor [weak self] in
                    let snap = await worker.pause(audioId: audioId)
                    guard let self, self.generation == gen, self.activeAudioId == audioId else { return }
                    if let snap {
                        self.applySnapshot(snap, forceIsPlaying: false)
                    }
                }
            } else {
                if let existing = activePlayback, existing.progress >= 0.995 {
                    pendingSeekFraction = 0.0
                    publishFraction(0.0, isPlaying: true)
                } else {
                    publishOptimistic(isPlaying: true)
                }
                startOrResumeAsync(audioId: audioId, bytes: activeBytes)
            }
            return
        }

        guard let bytes = loadBytes(), !bytes.isEmpty else {
            stop()
            throw NSError(
                domain: "SubverseVoicePlayer",
                code: 1,
                userInfo: [NSLocalizedDescriptionKey: "Voice note audio is still syncing from peers."]
            )
        }

        stopTicker()
        activeAudioId = audioId
        activeBytes = bytes
        fallbackDurationMs = durationMs
        knownDurationMs = durationMs
        pendingSeekFraction = nil
        activePlayback = ActiveVoicePlayback(
            audioId: audioId,
            isPlaying: true,
            progress: 0.0,
            positionMs: 0,
            durationMs: durationMs,
            speed: stickySpeed
        )
        startOrResumeAsync(audioId: audioId, bytes: bytes)
    }

    public func seek(audioId: String, durationMs: UInt64, fraction: Double, loadBytes: () -> Data?) {
        let clamped = min(max(fraction, 0.0), 1.0)
        if activeAudioId != audioId {
            guard let bytes = loadBytes(), !bytes.isEmpty else { return }
            stopTicker()
            generation &+= 1
            isPlayingIntent = false
            activeAudioId = audioId
            activeBytes = bytes
            fallbackDurationMs = durationMs
            knownDurationMs = durationMs
        }

        guard activeAudioId == audioId else { return }
        pendingSeekFraction = clamped
        publishFraction(clamped, isPlaying: isPlayingIntent)

        let gen = generation
        let speed = stickySpeed
        let bytes = activeBytes
        let worker = self.worker
        Task { @MainActor [weak self] in
            guard let self else { return }
            let snap = await worker.seek(
                audioId: audioId,
                bytes: bytes,
                speed: speed,
                fraction: clamped,
                delegate: self
            )
            guard self.generation == gen, self.activeAudioId == audioId else { return }
            if let snap {
                self.pendingSeekFraction = nil
                self.applySnapshot(snap, forceIsPlaying: self.isPlayingIntent ? nil : false)
            }
        }
    }

    public func cycleSpeed() {
        stickySpeed = Self.nextSpeed(stickySpeed)
        publishOptimistic(isPlaying: isPlayingIntent)
        let speed = stickySpeed
        let gen = generation
        let worker = self.worker
        Task { @MainActor [weak self] in
            let snap = await worker.setRate(speed)
            guard let self, self.generation == gen, self.activeAudioId != nil else { return }
            if let snap {
                self.applySnapshot(snap, forceIsPlaying: self.isPlayingIntent ? nil : false)
            }
        }
    }

    public func stop() {
        generation &+= 1
        stopTicker()
        isPlayingIntent = false
        activeAudioId = nil
        activeBytes = nil
        fallbackDurationMs = 0
        knownDurationMs = 0
        pendingSeekFraction = nil
        activePlayback = nil
        let worker = self.worker
        Task {
            await worker.stopAll()
        }
    }

    // MARK: - AVAudioPlayerDelegate

    nonisolated public func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
        let playerId = ObjectIdentifier(player)
        Task { @MainActor [weak self] in
            await self?.handlePlaybackFinished(playerObjectId: playerId)
        }
    }

    nonisolated public func audioPlayerDecodeErrorDidOccur(_ player: AVAudioPlayer, error: (any Error)?) {
        let playerId = ObjectIdentifier(player)
        Task { @MainActor [weak self] in
            await self?.handleDecodeError(playerObjectId: playerId)
        }
    }

    // MARK: - Internal Coordination

    private func startOrResumeAsync(audioId: String, bytes: Data?) {
        generation &+= 1
        let gen = generation
        isPlayingIntent = true
        stopTicker()

        let speed = stickySpeed
        let seekFraction = pendingSeekFraction
        pendingSeekFraction = nil
        let worker = self.worker

        Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                let snap = try await worker.startOrResume(
                    audioId: audioId,
                    bytes: bytes,
                    speed: speed,
                    initialFraction: seekFraction,
                    delegate: self
                )
                guard self.generation == gen, self.activeAudioId == audioId, self.isPlayingIntent else {
                    return
                }
                self.applySnapshot(snap, forceIsPlaying: true)
                self.startTicker(audioId: audioId, generation: gen)
            } catch {
                guard self.generation == gen, self.activeAudioId == audioId else { return }
                self.stop()
            }
        }
    }

    private func handlePlaybackFinished(playerObjectId: ObjectIdentifier) async {
        guard let snap = await worker.rewindOnFinish(playerObjectId: playerObjectId) else {
            return
        }
        guard activeAudioId != nil else { return }
        generation &+= 1
        stopTicker()
        isPlayingIntent = false
        pendingSeekFraction = nil
        applySnapshot(snap, forceIsPlaying: false)
    }

    private func handleDecodeError(playerObjectId: ObjectIdentifier) async {
        let matched = await worker.stopOnDecodeError(playerObjectId: playerObjectId)
        guard matched else { return }
        generation &+= 1
        stopTicker()
        isPlayingIntent = false
        activeAudioId = nil
        activeBytes = nil
        fallbackDurationMs = 0
        knownDurationMs = 0
        pendingSeekFraction = nil
        activePlayback = nil
    }

    private func startTicker(audioId: String, generation gen: UInt64) {
        stopTicker()
        let worker = self.worker
        tickerTask = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(60))
                guard let self,
                      !Task.isCancelled,
                      self.generation == gen,
                      self.activeAudioId == audioId,
                      self.isPlayingIntent
                else {
                    break
                }
                guard let snap = await worker.pollSnapshot(expectedAudioId: audioId) else {
                    continue
                }
                guard !Task.isCancelled,
                      self.generation == gen,
                      self.activeAudioId == audioId,
                      self.isPlayingIntent
                else {
                    break
                }
                if snap.isPlaying {
                    self.applySnapshot(snap, forceIsPlaying: nil)
                } else {
                    self.isPlayingIntent = false
                    self.stopTicker()
                    self.publishFraction(0.0, isPlaying: false)
                    Task {
                        await AudioSessionCoordinator.shared.deactivate(ifCurrent: .playback)
                    }
                    break
                }
            }
        }
    }

    private func stopTicker() {
        tickerTask?.cancel()
        tickerTask = nil
    }

    private func effectiveDurationMs(from snapshotDurationSecs: Double? = nil) -> UInt64 {
        if let secs = snapshotDurationSecs, secs > 0 {
            let ms = UInt64((secs * 1000.0).rounded())
            knownDurationMs = ms
            return ms
        }
        return knownDurationMs > 0 ? knownDurationMs : fallbackDurationMs
    }

    private func applySnapshot(_ snap: PlaybackEngineSnapshot, forceIsPlaying: Bool?) {
        guard let audioId = activeAudioId else {
            activePlayback = nil
            return
        }
        let durMs = effectiveDurationMs(from: snap.durationSecs)
        let posMs = min(durMs, UInt64(max(0.0, (snap.currentTimeSecs * 1000.0).rounded())))
        let progress = durMs > 0 ? min(max(Double(posMs) / Double(durMs), 0.0), 1.0) : 0.0
        activePlayback = ActiveVoicePlayback(
            audioId: audioId,
            isPlaying: forceIsPlaying ?? snap.isPlaying,
            progress: progress,
            positionMs: posMs,
            durationMs: durMs,
            speed: stickySpeed
        )
    }

    private func publishFraction(_ clamped: Double, isPlaying: Bool) {
        guard let audioId = activeAudioId else {
            activePlayback = nil
            return
        }
        let durMs = effectiveDurationMs()
        let posMs = UInt64((Double(durMs) * clamped).rounded())
        activePlayback = ActiveVoicePlayback(
            audioId: audioId,
            isPlaying: isPlaying,
            progress: clamped,
            positionMs: posMs,
            durationMs: durMs,
            speed: stickySpeed
        )
    }

    private func publishOptimistic(isPlaying: Bool) {
        guard let audioId = activeAudioId else {
            activePlayback = nil
            return
        }
        let prev = activePlayback
        let durMs = prev?.durationMs ?? effectiveDurationMs()
        let posMs = prev?.positionMs ?? 0
        let progress = prev?.progress ?? 0.0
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
