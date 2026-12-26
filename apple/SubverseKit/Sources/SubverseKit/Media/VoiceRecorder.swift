import AVFoundation
import Dispatch
import Foundation
import Observation
import SwiftUI

/// Thread-safe lock-guarded PCM accumulator used inside `AVAudioEngine`'s realtime input tap
/// so the audio thread never touches `@MainActor`.
private final class SampleCaptureBuffer: @unchecked Sendable {
    static let targetSampleRate: Double = 16_000
    static let liveBarCount: Int = 24

    private let lock = NSLock()
    private let targetFormat: AVAudioFormat
    private let converter: AVAudioConverter?
    private let startedAt = Date()

    private var samples: [Int16] = []
    private var bars: [Int] = Array(repeating: 8, count: SampleCaptureBuffer.liveBarCount)
    private var isClosed: Bool = false

    init(inputFormat: AVAudioFormat) throws {
        guard let target = AVAudioFormat(
            commonFormat: .pcmFormatInt16,
            sampleRate: Self.targetSampleRate,
            channels: 1,
            interleaved: true
        ) else {
            throw VoiceRecorderError.unsupportedAudioFormat
        }
        self.targetFormat = target
        if inputFormat.sampleRate == Self.targetSampleRate
            && inputFormat.channelCount == 1
            && inputFormat.commonFormat == .pcmFormatInt16
        {
            self.converter = nil
        } else {
            guard let conv = AVAudioConverter(from: inputFormat, to: target) else {
                throw VoiceRecorderError.converterUnavailable
            }
            self.converter = conv
        }
        self.samples.reserveCapacity(Int(Self.targetSampleRate) * 15)
    }

    func append(buffer: AVAudioPCMBuffer) {
        guard buffer.frameLength > 0 else { return }

        lock.lock()
        let closed = isClosed
        lock.unlock()
        if closed { return }

        let pcm16Chunk: [Int16]
        if let converter {
            let ratio = targetFormat.sampleRate / max(1.0, buffer.format.sampleRate)
            let capacity = AVAudioFrameCount(max(64, Int(ceil(Double(buffer.frameLength) * ratio)) + 32))
            guard let outBuf = AVAudioPCMBuffer(pcmFormat: targetFormat, frameCapacity: capacity) else {
                return
            }
            var provided = false
            var convError: NSError?
            let status = converter.convert(to: outBuf, error: &convError) { _, outStatus in
                if provided {
                    outStatus.pointee = .noDataNow
                    return nil
                }
                provided = true
                outStatus.pointee = .haveData
                return buffer
            }
            guard status != .error,
                  outBuf.frameLength > 0,
                  let ptr = outBuf.int16ChannelData?[0]
            else {
                return
            }
            pcm16Chunk = Array(UnsafeBufferPointer(start: ptr, count: Int(outBuf.frameLength)))
        } else if let ptr = buffer.int16ChannelData?[0] {
            pcm16Chunk = Array(UnsafeBufferPointer(start: ptr, count: Int(buffer.frameLength)))
        } else {
            return
        }

        guard !pcm16Chunk.isEmpty else { return }

        var peak: Int32 = 0
        for s in pcm16Chunk {
            let mag = abs(Int32(s))
            if mag > peak { peak = mag }
        }
        let norm = sqrt(min(max(Double(peak) / 24_000.0, 0.0), 1.0))
        let barLevel = min(max(Int((norm * 100.0).rounded()), 6), 100)

        lock.lock()
        if !isClosed {
            samples.append(contentsOf: pcm16Chunk)
            if bars.count >= Self.liveBarCount {
                bars.removeFirst()
            }
            bars.append(barLevel)
        }
        lock.unlock()
    }

    func snapshot() -> (elapsedMs: UInt64, bars: [Int]) {
        let elapsed = UInt64(max(0.0, Date().timeIntervalSince(startedAt) * 1000.0))
        lock.lock()
        let copyBars = bars
        lock.unlock()
        return (elapsed, copyBars)
    }

    func closeAndDrain() -> [Int16] {
        lock.lock()
        isClosed = true
        let out = samples
        samples.removeAll(keepingCapacity: false)
        lock.unlock()
        return out
    }
}

/// Dedicated background actor owning `AVAudioEngine` setup/teardown and `AudioSessionCoordinator`
/// recording activation/deactivation so microphone capture never blocks `@MainActor`.
private actor VoiceRecorderWorker {
    private let queue = DispatchSerialQueue(
        label: "org.skyrod.subverse.voice-recorder",
        qos: .userInitiated
    )

    nonisolated var unownedExecutor: UnownedSerialExecutor {
        queue.asUnownedSerialExecutor()
    }

    private var pendingChain: Task<Void, Never>?
    private var engine: AVAudioEngine?

    func startCapture() async throws -> SampleCaptureBuffer {
        let previous = pendingChain
        let task = Task<SampleCaptureBuffer, any Error> {
            _ = await previous?.value
            return try await self.performStartCapture()
        }
        pendingChain = Task {
            _ = try? await task.value
        }
        return try await task.value
    }

    func stopCapture() async {
        let previous = pendingChain
        let task = Task {
            _ = await previous?.value
            await self.performStopCapture()
        }
        pendingChain = task
        await task.value
    }

    private func performStartCapture() async throws -> SampleCaptureBuffer {
        if let existing = engine {
            existing.inputNode.removeTap(onBus: 0)
            existing.stop()
            engine = nil
        }

        try await AudioSessionCoordinator.shared.activateRecording()

        let audioEngine = AVAudioEngine()
        let inputNode = audioEngine.inputNode
        let hwFormat = inputNode.outputFormat(forBus: 0)
        guard hwFormat.sampleRate > 0, hwFormat.channelCount > 0 else {
            await AudioSessionCoordinator.shared.deactivate(ifCurrent: .recording)
            throw VoiceRecorderError.unsupportedAudioFormat
        }

        let bufferBox: SampleCaptureBuffer
        do {
            bufferBox = try SampleCaptureBuffer(inputFormat: hwFormat)
        } catch {
            await AudioSessionCoordinator.shared.deactivate(ifCurrent: .recording)
            throw error
        }

        inputNode.removeTap(onBus: 0)
        inputNode.installTap(onBus: 0, bufferSize: 1024, format: hwFormat) { pcmBuffer, _ in
            bufferBox.append(buffer: pcmBuffer)
        }

        audioEngine.prepare()
        do {
            try audioEngine.start()
        } catch {
            inputNode.removeTap(onBus: 0)
            await AudioSessionCoordinator.shared.deactivate(ifCurrent: .recording)
            throw VoiceRecorderError.engineStartFailed(error.localizedDescription)
        }

        self.engine = audioEngine
        return bufferBox
    }

    private func performStopCapture() async {
        if let eng = engine {
            eng.inputNode.removeTap(onBus: 0)
            eng.stop()
        }
        engine = nil
        await AudioSessionCoordinator.shared.deactivate(ifCurrent: .recording)
    }
}

public enum VoiceRecorderError: LocalizedError, Sendable {
    case permissionDenied
    case unsupportedAudioFormat
    case converterUnavailable
    case engineStartFailed(String)

    public var errorDescription: String? {
        switch self {
        case .permissionDenied:
            return "Microphone permission was denied. Enable Microphone access in System Settings."
        case .unsupportedAudioFormat:
            return "No compatible microphone input format was found on this device."
        case .converterUnavailable:
            return "Unable to initialize 16 kHz mono audio resampler."
        case .engineStartFailed(let reason):
            return "Could not start microphone capture: \(reason)"
        }
    }
}

/// Captures 16 kHz mono `Int16` PCM samples via `AVAudioEngine` + `AVAudioConverter`,
/// ready for `SubverseNode.ingestVoiceNotePcm` (which encodes FLAC + waveform in Rust).
@MainActor
@Observable
public final class VoiceRecorder {
    public static let sampleRate: UInt32 = 16_000
    public static let liveBarCount: Int = 24

    public private(set) var isRecording: Bool = false
    public private(set) var elapsedMs: UInt64 = 0
    public private(set) var liveBars: [Int] = Array(repeating: 6, count: VoiceRecorder.liveBarCount)

    private let worker = VoiceRecorderWorker()
    private var captureBuffer: SampleCaptureBuffer?
    private var meterTask: Task<Void, Never>?
    private var isStarting: Bool = false
    private var generation: UInt64 = 0

    public init() {}

    public func start() async throws {
        if isRecording || isStarting { return }
        isStarting = true
        generation &+= 1
        let gen = generation
        defer { isStarting = false }

        let granted = await AVAudioApplication.requestRecordPermission()
        guard granted else {
            throw VoiceRecorderError.permissionDenied
        }
        guard generation == gen else { return }

        let bufferBox = try await worker.startCapture()
        guard generation == gen else {
            _ = bufferBox.closeAndDrain()
            let worker = self.worker
            Task {
                await worker.stopCapture()
            }
            return
        }

        self.captureBuffer = bufferBox
        self.elapsedMs = 0
        self.liveBars = Array(repeating: 6, count: Self.liveBarCount)
        self.isRecording = true

        self.meterTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(80))
                guard let self, self.isRecording, let box = self.captureBuffer else { break }
                let snap = box.snapshot()
                self.elapsedMs = snap.elapsedMs
                self.liveBars = snap.bars
            }
        }
    }

    /// Stops recording and returns `(sampleRate: 16_000, samples: [Int16])`.
    public func stop() -> (sampleRate: UInt32, samples: [Int16]) {
        let samples = teardownCaptureAndDrain()
        return (Self.sampleRate, samples)
    }

    public func cancel() {
        _ = teardownCaptureAndDrain()
    }

    private func teardownCaptureAndDrain() -> [Int16] {
        generation &+= 1
        meterTask?.cancel()
        meterTask = nil
        let samples = captureBuffer?.closeAndDrain() ?? []
        captureBuffer = nil
        isRecording = false
        elapsedMs = 0
        liveBars = Array(repeating: 6, count: Self.liveBarCount)

        let worker = self.worker
        Task {
            await worker.stopCapture()
        }
        return samples
    }
}

/// Live 24-bar voice-note recording banner displayed above the composer while capturing.
public struct VoiceRecordingBannerView: View {
    public let elapsedMs: UInt64
    public let liveBars: [Int]
    public let canSendDirectlyToWeave: Bool
    public let onCancel: () -> Void
    public let onSaveToStack: () -> Void
    public let onSendToWeave: () -> Void

    public init(
        elapsedMs: UInt64,
        liveBars: [Int],
        canSendDirectlyToWeave: Bool,
        onCancel: @escaping () -> Void,
        onSaveToStack: @escaping () -> Void,
        onSendToWeave: @escaping () -> Void
    ) {
        self.elapsedMs = elapsedMs
        self.liveBars = liveBars
        self.canSendDirectlyToWeave = canSendDirectlyToWeave
        self.onCancel = onCancel
        self.onSaveToStack = onSaveToStack
        self.onSendToWeave = onSendToWeave
    }

    public var body: some View {
        HStack(spacing: 10) {
            Circle()
                .fill(Color.red)
                .frame(width: 9, height: 9)

            Text(VoicePlayer.formatDurationMs(elapsedMs))
                .font(.caption.monospacedDigit().weight(.semibold))
                .frame(minWidth: 38, alignment: .leading)

            HStack(alignment: .center, spacing: 2) {
                ForEach(Array(liveBars.enumerated()), id: \.offset) { _, bar in
                    Capsule()
                        .fill(Color.red.opacity(0.82))
                        .frame(width: 3, height: max(4, CGFloat(bar) / 100.0 * 24.0))
                }
            }
            .frame(height: 26)

            Spacer(minLength: 4)

            Button(role: .destructive, action: onCancel) {
                Image(systemName: "trash")
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .help("Discard recording")

            Button(action: onSaveToStack) {
                Label("→ Stack", systemImage: "square.stack.3d.up")
                    .font(.caption.weight(.medium))
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .help("Save Voice Note onto Stack (#0)")

            if canSendDirectlyToWeave {
                Button(action: onSendToWeave) {
                    Label("Send", systemImage: "arrow.up.circle.fill")
                        .font(.caption.weight(.semibold))
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .help("Save and send Voice Note to active weave")
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(Color.red.opacity(0.08))
    }
}
