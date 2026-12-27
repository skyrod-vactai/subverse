import AVFoundation
import Dispatch
import Foundation

/// Serializes all `AVAudioSession` category switches, activations, and deactivations on a dedicated
/// background serial queue so `VoicePlayer` and `VoiceRecorder` never block `@MainActor`, never trigger
/// main-thread `AVAudioSession` hang diagnostics, and never race session transitions against each other.
actor AudioSessionCoordinator {
    static let shared = AudioSessionCoordinator()

    enum Client: Sendable {
        case playback
        case recording
    }

    private let queue = DispatchSerialQueue(
        label: "org.skyrod.subverse.audio-session",
        qos: .userInitiated
    )

    nonisolated var unownedExecutor: UnownedSerialExecutor {
        queue.asUnownedSerialExecutor()
    }

    private var pendingChain: Task<Void, Never>?
    private var activeClient: Client?
    private var isSessionActive: Bool = false

    func activatePlayback() async {
        let previous = pendingChain
        let task = Task {
            _ = await previous?.value
            await self.performActivatePlayback()
        }
        pendingChain = task
        await task.value
    }

    func activateRecording() async throws {
        let previous = pendingChain
        let task = Task<Void, any Error> {
            _ = await previous?.value
            try await self.performActivateRecording()
        }
        pendingChain = Task {
            _ = try? await task.value
        }
        try await task.value
    }

    func deactivate(ifCurrent client: Client) async {
        let previous = pendingChain
        let task = Task {
            _ = await previous?.value
            await self.performDeactivate(ifCurrent: client)
        }
        pendingChain = task
        await task.value
    }

    // MARK: - Serialized Session Primitives

    private func performActivatePlayback() async {
        #if os(iOS)
        if activeClient == .playback, isSessionActive {
            return
        }
        if isSessionActive, activeClient != .playback {
            await deactivateRaw()
            isSessionActive = false
        }
        if activeClient != .playback {
            try? AVAudioSession.sharedInstance().setCategory(
                .playback,
                mode: .spokenAudio,
                options: [.duckOthers]
            )
        }
        await activateRawBestEffort()
        activeClient = .playback
        isSessionActive = true
        #endif
    }

    private func performActivateRecording() async throws {
        #if os(iOS)
        if isSessionActive, activeClient != .recording {
            await deactivateRaw()
            isSessionActive = false
        }
        try AVAudioSession.sharedInstance().setCategory(
            .playAndRecord,
            mode: .spokenAudio,
            options: [.defaultToSpeaker, .allowBluetoothHFP]
        )
        try await activateRawThrowing()
        activeClient = .recording
        isSessionActive = true
        #endif
    }

    private func performDeactivate(ifCurrent client: Client) async {
        #if os(iOS)
        guard activeClient == client else { return }
        activeClient = nil
        guard isSessionActive else { return }
        isSessionActive = false
        await deactivateRaw()
        #endif
    }

    #if os(iOS)
    private func activateRawBestEffort() async {
        if #available(iOS 27.0, *) {
            _ = try? await AVAudioSession.sharedInstance().activate(options: [])
        } else {
            try? AVAudioSession.sharedInstance().setActive(true, options: [])
        }
    }

    private func activateRawThrowing() async throws {
        if #available(iOS 27.0, *) {
            _ = try await AVAudioSession.sharedInstance().activate(options: [])
        } else {
            try AVAudioSession.sharedInstance().setActive(true, options: [])
        }
    }

    private func deactivateRaw() async {
        if #available(iOS 27.0, *) {
            _ = try? await AVAudioSession.sharedInstance().deactivate(options: [.notifyOthersOnDeactivation])
        } else {
            try? AVAudioSession.sharedInstance().setActive(false, options: [.notifyOthersOnDeactivation])
        }
    }
    #endif
}
