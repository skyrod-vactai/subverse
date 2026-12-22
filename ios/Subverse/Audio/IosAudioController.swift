import AVFoundation
import Combine
import Foundation

struct ActiveAudioPlayback: Equatable {
    let audioId: String
    let playing: Bool
    let progress: Float
    let positionMs: Int64
    let durationMs: Int64
    let speed: Float
}

/// Captures mono 16-bit PCM at 16 kHz via `AVAudioEngine` + `AVAudioConverter`,
/// ready for `SubverseNode.ingestVoiceNotePcm(title:sampleRate:samplesI16:)`.
final class IosVoiceRecorder: ObservableObject {
    static let sampleRate: UInt32 = 16_000
    static let liveBarCount = 24

    @Published private(set) var isRecording = false
    @Published private(set) var elapsedMs: Int64 = 0
    @Published private(set) var liveBars: [Int] = Array(repeating: 6, count: 24)

    private let engine = AVAudioEngine()
    private let sampleLock = NSLock()
    private var capturedSamples: [Int16] = []
    private var barsWindow: [Int] = Array(repeating: 6, count: 24)
    private var startedAt: Date?

    func start() throws {
        guard !isRecording else { return }

        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.playAndRecord, mode: .spokenAudio, options: [.defaultToSpeaker, .allowBluetooth])
        try session.setActive(true)

        let inputNode = engine.inputNode
        let hwFormat = inputNode.outputFormat(forBus: 0)
        guard let targetFormat = AVAudioFormat(
            commonFormat: .pcmFormatInt16,
            sampleRate: Double(Self.sampleRate),
            channels: 1,
            interleaved: true
        ), let converter = AVAudioConverter(from: hwFormat, to: targetFormat) else {
            throw NSError(
                domain: "SubverseAudio",
                code: -1,
                userInfo: [NSLocalizedDescriptionKey: "Unable to configure 16 kHz mono PCM audio converter"]
            )
        }

        sampleLock.lock()
        capturedSamples.removeAll(keepingCapacity: true)
        barsWindow = Array(repeating: 6, count: Self.liveBarCount)
        sampleLock.unlock()

        let startDate = Date()
        startedAt = startDate

        inputNode.removeTap(onBus: 0)
        inputNode.installTap(onBus: 0, bufferSize: 2048, format: hwFormat) { [weak self] buffer, _ in
            guard let self else { return }
            let ratio = targetFormat.sampleRate / hwFormat.sampleRate
            let capacity = AVAudioFrameCount(Double(buffer.frameLength) * ratio + 32)
            guard let outBuffer = AVAudioPCMBuffer(pcmFormat: targetFormat, frameCapacity: capacity) else {
                return
            }

            var provided = false
            var convError: NSError?
            converter.convert(to: outBuffer, error: &convError) { _, outStatus in
                if provided {
                    outStatus.pointee = .noDataNow
                    return nil
                }
                provided = true
                outStatus.pointee = .haveData
                return buffer
            }

            guard convError == nil,
                  outBuffer.frameLength > 0,
                  let ch0 = outBuffer.int16ChannelData?[0] else {
                return
            }

            let count = Int(outBuffer.frameLength)
            var peak: Int32 = 0
            self.sampleLock.lock()
            for i in 0..<count {
                let s = ch0[i]
                self.capturedSamples.append(s)
                let absVal = abs(Int32(s))
                if absVal > peak {
                    peak = absVal
                }
            }
            let norm = sqrt(min(max(Float(peak) / 24_000.0, 0.0), 1.0))
            let level = min(max(Int((norm * 100.0).rounded()), 6), 100)
            if self.barsWindow.count >= Self.liveBarCount {
                self.barsWindow.removeFirst()
            }
            self.barsWindow.append(level)
            let snapshotBars = self.barsWindow
            self.sampleLock.unlock()

            let elapsed = Int64(Date().timeIntervalSince(startDate) * 1000.0)
            DispatchQueue.main.async {
                self.liveBars = snapshotBars
                self.elapsedMs = max(0, elapsed)
            }
        }

        engine.prepare()
        try engine.start()
        DispatchQueue.main.async {
            self.isRecording = true
            self.elapsedMs = 0
            self.liveBars = Array(repeating: 6, count: Self.liveBarCount)
        }
    }

    func stop() -> (sampleRate: UInt32, samples: [Int16]) {
        stopInternal()
        sampleLock.lock()
        let out = capturedSamples
        capturedSamples.removeAll()
        sampleLock.unlock()
        return (Self.sampleRate, out)
    }

    func cancel() {
        stopInternal()
        sampleLock.lock()
        capturedSamples.removeAll()
        sampleLock.unlock()
    }

    private func stopInternal() {
        if engine.isRunning {
            engine.inputNode.removeTap(onBus: 0)
            engine.stop()
        }
        DispatchQueue.main.async {
            self.isRecording = false
            self.elapsedMs = 0
            self.liveBars = Array(repeating: 6, count: Self.liveBarCount)
        }
    }
}

/// Single-clip in-memory FLAC/audio player backed by `AVAudioPlayer`, mirroring `AndroidVoicePlayer`.
final class IosVoicePlayer: NSObject, ObservableObject, AVAudioPlayerDelegate {
    @Published private(set) var activePlayback: ActiveAudioPlayback?
    @Published private(set) var stickySpeed: Float = 1.0

    private var player: AVAudioPlayer?
    private var activeId: String?
    private var fallbackDurationMs: Int64 = 0
    private var timer: Timer?

    func playOrToggle(audioId: String, rawBytes: Data, durationMs: Int64) throws {
        if activeId == audioId, let p = player {
            if p.isPlaying {
                p.pause()
                stopTimer()
                publishSnapshot()
            } else {
                if p.currentTime >= p.duration {
                    p.currentTime = 0
                }
                p.rate = stickySpeed
                p.play()
                startTimer()
                publishSnapshot()
            }
            return
        }
        guard !rawBytes.isEmpty else { return }
        try startNewClip(audioId: audioId, rawBytes: rawBytes, durationMs: durationMs, offsetMs: 0)
    }

    func seekFraction(audioId: String, rawBytes: Data?, durationMs: Int64, fraction: Float) throws {
        let clamped = min(max(fraction, 0.0), 1.0)
        if activeId == audioId, let p = player {
            let durSec = p.duration > 0 ? p.duration : (Double(max(durationMs, 1)) / 1000.0)
            p.currentTime = durSec * Double(clamped)
            publishSnapshot()
            return
        }
        guard let rawBytes, !rawBytes.isEmpty else { return }
        let offsetMs = Int64((Double(max(durationMs, 0)) * Double(clamped)).rounded())
        try startNewClip(audioId: audioId, rawBytes: rawBytes, durationMs: durationMs, offsetMs: offsetMs)
    }

    func cycleSpeed() {
        let next: Float
        if abs(stickySpeed - 1.0) < 0.05 {
            next = 1.5
        } else if abs(stickySpeed - 1.5) < 0.05 {
            next = 2.0
        } else {
            next = 1.0
        }
        stickySpeed = next
        player?.rate = next
        if activeId != nil {
            publishSnapshot()
        }
    }

    func stop() {
        stopTimer()
        player?.stop()
        player = nil
        activeId = nil
        fallbackDurationMs = 0
        activePlayback = nil
    }

    func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
        stop()
    }

    private func startNewClip(audioId: String, rawBytes: Data, durationMs: Int64, offsetMs: Int64) throws {
        stop()
        let session = AVAudioSession.sharedInstance()
        try? session.setCategory(.playback, mode: .spokenAudio)
        try? session.setActive(true)

        let p = try AVAudioPlayer(data: rawBytes)
        p.delegate = self
        p.enableRate = true
        p.prepareToPlay()
        p.rate = stickySpeed
        if offsetMs > 0 {
            p.currentTime = min(Double(offsetMs) / 1000.0, max(p.duration, 0.0))
        }
        activeId = audioId
        fallbackDurationMs = max(durationMs, 1)
        player = p
        p.play()
        publishSnapshot()
        startTimer()
    }

    private func publishSnapshot() {
        guard let id = activeId, let p = player else {
            activePlayback = nil
            return
        }
        let durMs = p.duration > 0 ? Int64((p.duration * 1000.0).rounded()) : max(fallbackDurationMs, 1)
        let posMs = min(max(Int64((p.currentTime * 1000.0).rounded()), 0), durMs)
        let progress = durMs > 0 ? min(max(Float(posMs) / Float(durMs), 0.0), 1.0) : 0.0
        activePlayback = ActiveAudioPlayback(
            audioId: id,
            playing: p.isPlaying,
            progress: progress,
            positionMs: posMs,
            durationMs: durMs,
            speed: stickySpeed
        )
    }

    private func startTimer() {
        stopTimer()
        timer = Timer.scheduledTimer(withTimeInterval: 0.05, repeats: true) { [weak self] _ in
            guard let self else { return }
            if self.player?.isPlaying != true {
                self.stopTimer()
            }
            self.publishSnapshot()
        }
    }

    private func stopTimer() {
        timer?.invalidate()
        timer = nil
    }
}
