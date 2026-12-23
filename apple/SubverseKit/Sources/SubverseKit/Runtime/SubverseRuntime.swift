import Foundation
import Observation
import SubverseCoreFFI

#if os(iOS)
import UIKit
#endif

// Rust `Arc<SubverseNode>` is `Send + Sync` with internal locking.
extension SubverseNode: @unchecked Sendable {}

@MainActor
@Observable
public final class SubverseRuntime {
    public private(set) var isReady: Bool = false
    public private(set) var bootError: String?
    public private(set) var publicIdentity: PublicIdentity?
    public private(set) var onboardingStatus: OnboardingStatus?
    public private(set) var meshStatus: PeerMeshStatus?
    public private(set) var weaves: [WeaveSummary] = []
    public private(set) var stackPills: [StackPill] = []
    public private(set) var lastEvalOutput: String?

    public private(set) var node: SubverseNode?
    public private(set) var host: ApplePlatformHost?

    private var eventLoopTask: Task<Void, Never>?

    public init() {}

    public func bootIfNeeded(
        paths: SubversePaths? = nil,
        deviceName: String? = nil,
        secretStore: any SecretStore = DeviceLocalKeychainStore()
    ) {
        guard node == nil else { return }

        do {
            let resolvedPaths = try paths ?? CacheSync.prepareDefaultPaths()
            let resolvedName = deviceName ?? Self.defaultDeviceName()
            let platformHost = ApplePlatformHost(secretStore: secretStore)
            let createdNode = SubverseNode(
                cachePath: resolvedPaths.cacheDir.path,
                schemasPath: resolvedPaths.schemasDir.path,
                dbPath: resolvedPaths.dbPath.path,
                deviceName: resolvedName,
                host: platformHost
            )
            platformHost.attach(node: createdNode)
            platformHost.startMonitoring()

            self.host = platformHost
            self.node = createdNode
            self.isReady = true
            self.bootError = nil

            refreshAll()
            startEventLoop(host: platformHost)
        } catch {
            self.bootError = error.localizedDescription
            self.isReady = false
        }
    }

    public func setAppForeground(_ foreground: Bool) {
        guard let node else { return }
        Task.detached(priority: .utility) {
            node.setAppForeground(foreground: foreground)
        }
    }

    public func refreshAll() {
        guard let node else { return }
        self.publicIdentity = node.publicIdentity()
        self.onboardingStatus = node.onboardingStatus()
        self.meshStatus = node.peerMeshStatus()
        self.weaves = node.weaves()
        self.stackPills = node.stackStrip()
    }

    public func evalSmokeKcats(_ code: String) {
        guard let node else { return }
        let outcome = node.evalKcats(weaveId: "workspace", code: code)
        self.stackPills = node.stackStrip()
        if outcome.ok {
            let top = stackPills.first?.summary ?? "(empty stack)"
            self.lastEvalOutput = "OK (depth \(outcome.stackDepth)) · ToS: \(top)"
        } else {
            self.lastEvalOutput = "Error: \(outcome.errorMessage ?? "unknown")"
        }
    }

    private func startEventLoop(host: ApplePlatformHost) {
        eventLoopTask?.cancel()
        eventLoopTask = Task { [weak self] in
            for await event in host.events {
                guard !Task.isCancelled, let self else { break }
                switch event {
                case .stackChanged:
                    self.stackPills = self.node?.stackStrip() ?? []
                case .weaveUpdated:
                    self.weaves = self.node?.weaves() ?? []
                case .networkChanged, .peersChanged:
                    self.meshStatus = self.node?.peerMeshStatus()
                case .onboardingChanged:
                    self.onboardingStatus = self.node?.onboardingStatus()
                    self.publicIdentity = self.node?.publicIdentity()
                    self.weaves = self.node?.weaves() ?? []
                case .notify, .qrIntroChanged, .devicePairChanged:
                    break
                }
            }
        }
    }

    private static func defaultDeviceName() -> String {
        #if os(iOS)
        return UIDevice.current.name
        #elseif os(macOS)
        return Host.current().localizedName ?? "Mac"
        #else
        return "Apple Device"
        #endif
    }
}
