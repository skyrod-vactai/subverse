import BackgroundTasks
import Combine
import Foundation
import SwiftUI
import UIKit

struct StagedShareEnvelope: Codable {
    enum PayloadKind: String, Codable {
        case text
        case vcard
        case ical
        case image
        case file
    }

    let kind: PayloadKind
    let filename: String?
    let mimeType: String?
    let text: String?
    let relativePayloadPath: String?
    let imageWidth: UInt32?
    let imageHeight: UInt32?
}

/// Lifecycle and state coordinator around `SubverseNode`, mirroring `SubverseRuntime.kt`
/// while adapting to iOS background execution (`BGTaskScheduler` + scene-phase background flush).
@MainActor
final class SubverseRuntime: ObservableObject {
    static let shared = SubverseRuntime()
    static let bgRefreshTaskId = "org.skyrod.subverse.sync"

    let cache = SubverseCache()
    let host = IosPlatformHost()

    @Published private(set) var isReady = false
    @Published private(set) var bootError: String?
    @Published private(set) var weaves: [WeaveSummary] = []
    @Published private(set) var starterWeaves: [StarterWeaveInfo] = []
    @Published private(set) var activeWeaveScope: WeaveScopeView?
    @Published private(set) var stackPills: [StackPill] = []
    @Published private(set) var peerCount: UInt32 = 0
    @Published private(set) var meshStatus: PeerMeshStatus?
    @Published private(set) var onboardingStatus: OnboardingStatus?
    @Published var selectedWeaveId: String? = "workspace"
    @Published private(set) var lastShareNotice: String?

    private(set) var node: SubverseNode?
    private var cancellables = Set<AnyCancellable>()
    private var bootStarted = false
    private var activeBgFlushTask: UIBackgroundTaskIdentifier = .invalid

    private init() {
        SubverseNotifications.shared.configure()
        SubverseNotifications.shared.onOpenWeaveRequested = { [weak self] weaveId in
            Task { @MainActor in
                self?.selectWeave(weaveId)
            }
        }
    }

    nonisolated static func registerBackgroundTasks() {
        BGTaskScheduler.shared.register(
            forTaskWithIdentifier: bgRefreshTaskId,
            using: nil
        ) { task in
            guard let refreshTask = task as? BGAppRefreshTask else {
                task.setTaskCompleted(success: false)
                return
            }
            handleBackgroundRefresh(refreshTask)
        }
    }

    private nonisolated static func handleBackgroundRefresh(_ task: BGAppRefreshTask) {
        scheduleNextBackgroundRefresh()
        let work = Task.detached(priority: .utility) { () -> Bool in
            let nodeOpt = await MainActor.run { SubverseRuntime.shared.node }
            let targetNode: SubverseNode
            if let existing = nodeOpt {
                targetNode = existing
            } else {
                await SubverseRuntime.shared.bootIfNeeded()
                guard let booted = await MainActor.run(body: { SubverseRuntime.shared.node }) else {
                    return false
                }
                targetNode = booted
            }
            _ = targetNode.syncOnceForBackground(waitMs: 6_000)
            return true
        }

        task.expirationHandler = {
            work.cancel()
        }

        Task {
            let ok = await work.value
            task.setTaskCompleted(success: ok)
        }
    }

    nonisolated static func scheduleNextBackgroundRefresh() {
        let req = BGAppRefreshTaskRequest(identifier: bgRefreshTaskId)
        req.earliestBeginDate = Date(timeIntervalSinceNow: 15 * 60)
        try? BGTaskScheduler.shared.submit(req)
    }

    func bootIfNeeded() async {
        guard !bootStarted else { return }
        bootStarted = true

        let cache = self.cache
        let host = self.host
        let deviceName = UIDevice.current.name

        host.startMonitoring()

        let createdNode = await Task.detached(priority: .userInitiated) { () -> SubverseNode in
            cache.prepare()
            let node = SubverseNode(
                cachePath: cache.dataDir.path,
                schemasPath: cache.schemasDir.path,
                dbPath: cache.dbURL.path,
                deviceName: deviceName,
                host: host
            )
            host.attachedNode = node
            node.setAppForeground(foreground: true)
            return node
        }.value

        self.node = createdNode
        subscribeToHostEvents()
        await refreshAllSnapshots()
        self.isReady = true
        SubverseNotifications.shared.requestPermissionIfNeeded()
        await ingestPendingSharedItems()
    }

    func handleScenePhase(_ phase: ScenePhase) {
        guard let node else { return }
        switch phase {
        case .active:
            endBackgroundFlushIfNeeded()
            SubverseNotifications.shared.activeForegroundWeaveId = selectedWeaveId
            Task.detached(priority: .userInitiated) { [host] in
                node.setAppForeground(foreground: true)
                node.notifyNetworkChanged(state: host.networkState())
                IosPimBridge.shared.refreshActiveDomains(node: node)
            }
            Task {
                await ingestPendingSharedItems()
                await refreshAllSnapshots()
            }
        case .inactive:
            break
        case .background:
            SubverseNotifications.shared.activeForegroundWeaveId = nil
            Self.scheduleNextBackgroundRefresh()
            beginShortBackgroundFlush(node: node)
        @unknown default:
            break
        }
    }

    func selectWeave(_ weaveId: String?) {
        selectedWeaveId = weaveId
        SubverseNotifications.shared.activeForegroundWeaveId = weaveId
        if let weaveId {
            SubverseNotifications.shared.cancelForWeave(weaveId)
        }
        guard let node else { return }
        Task.detached(priority: .userInitiated) {
            node.setActiveForegroundWeave(weaveId: weaveId)
        }
        Task { await refreshStackAndWeaves() }
    }

    func enableStarterBattery(_ batteryId: String) async -> EvalOutcome? {
        guard let node else { return nil }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.enableBatteryWeave(batteryId: batteryId)
        }.value
        await refreshAllSnapshots()
        return outcome
    }

    func presentHandleInNativeApp(_ handle: String) async -> EvalOutcome? {
        guard let node else { return nil }
        return await Task.detached(priority: .userInitiated) {
            node.presentHandleInNativeApp(itemHandle: handle)
        }.value
    }

    func handlePimKind(_ handle: String) -> String? {
        node?.handlePimKind(handleId: handle)
    }

    func evaluateKcats(code: String) async -> EvalOutcome? {
        guard let node else { return nil }
        let weaveId = selectedWeaveId ?? "workspace"
        let outcome = await Task.detached(priority: .userInitiated) {
            node.evalKcats(weaveId: weaveId, code: code)
        }.value
        await refreshStackAndWeaves()
        return outcome
    }

    func sendMessageToActiveWeave(_ text: String) async {
        guard let node, let weaveId = selectedWeaveId, !text.isEmpty else { return }
        await Task.detached(priority: .userInitiated) {
            node.sendToWeave(weaveId: weaveId, text: text)
        }.value
        await refreshStackAndWeaves()
    }

    func refreshAllSnapshots() async {
        guard let node else { return }
        let activeId = selectedWeaveId
        let snap = await Task.detached(priority: .userInitiated) {
            (
                node.weaves(),
                node.starterWeaves(),
                activeId.map { node.weaveScopeView(weaveId: $0) },
                node.stackStrip(),
                node.peerMeshStatus(),
                node.onboardingStatus()
            )
        }.value
        self.weaves = snap.0
        self.starterWeaves = snap.1
        self.activeWeaveScope = snap.2
        self.stackPills = snap.3
        self.meshStatus = snap.4
        self.peerCount = UInt32(snap.4.connectedPeers.count)
        self.onboardingStatus = snap.5
    }

    func refreshStackAndWeaves() async {
        guard let node else { return }
        let activeId = selectedWeaveId
        let snap = await Task.detached(priority: .userInitiated) {
            (
                node.weaves(),
                node.starterWeaves(),
                activeId.map { node.weaveScopeView(weaveId: $0) },
                node.stackStrip()
            )
        }.value
        self.weaves = snap.0
        self.starterWeaves = snap.1
        self.activeWeaveScope = snap.2
        self.stackPills = snap.3
    }

    func ingestPendingSharedItems() async {
        guard let node else { return }
        let inboxDir = cache.sharedInboxDir
        let count = await Task.detached(priority: .userInitiated) { () -> Int in
            let fm = FileManager.default
            guard let files = try? fm.contentsOfDirectory(at: inboxDir, includingPropertiesForKeys: nil) else {
                return 0
            }
            let manifests = files
                .filter { $0.pathExtension == "json" }
                .sorted { $0.lastPathComponent < $1.lastPathComponent }
            guard !manifests.isEmpty else { return 0 }

            var ingested = 0
            let decoder = JSONDecoder()
            for manifestURL in manifests {
                guard let raw = try? Data(contentsOf: manifestURL),
                      let env = try? decoder.decode(StagedShareEnvelope.self, from: raw) else {
                    try? fm.removeItem(at: manifestURL)
                    continue
                }
                let payloadURL = env.relativePayloadPath.map { inboxDir.appendingPathComponent($0) }
                let outcome: EvalOutcome? = {
                    switch env.kind {
                    case .text:
                        guard let text = env.text, !text.isEmpty else { return nil }
                        return node.ingestSharedText(text: text)
                    case .vcard:
                        if let text = env.text, !text.isEmpty {
                            return node.ingestSharedVcard(vcfText: text)
                        }
                        if let url = payloadURL, let vcf = try? String(contentsOf: url, encoding: .utf8) {
                            return node.ingestSharedVcard(vcfText: vcf)
                        }
                        return nil
                    case .ical:
                        if let text = env.text, !text.isEmpty {
                            return node.ingestSharedIcal(icsText: text)
                        }
                        if let url = payloadURL, let ics = try? String(contentsOf: url, encoding: .utf8) {
                            return node.ingestSharedIcal(icsText: ics)
                        }
                        return nil
                    case .image:
                        guard let url = payloadURL, let bytes = try? Data(contentsOf: url) else { return nil }
                        return node.ingestSharedImage(
                            filename: env.filename ?? "shared.jpg",
                            mimeType: env.mimeType ?? "image/jpeg",
                            width: env.imageWidth ?? 0,
                            height: env.imageHeight ?? 0,
                            imageBytes: bytes
                        )
                    case .file:
                        guard let url = payloadURL, let bytes = try? Data(contentsOf: url) else { return nil }
                        return node.ingestFileAttachment(
                            filename: env.filename ?? url.lastPathComponent,
                            mimeType: env.mimeType ?? "application/octet-stream",
                            fileBytes: bytes
                        )
                    }
                }()

                if outcome?.ok == true {
                    ingested += 1
                }
                if let url = payloadURL {
                    try? fm.removeItem(at: url)
                }
                try? fm.removeItem(at: manifestURL)
            }
            return ingested
        }.value

        if count > 0 {
            lastShareNotice = "Ingested \(count) shared item\(count == 1 ? "" : "s") onto ToS"
            await refreshStackAndWeaves()
        }
    }

    private func subscribeToHostEvents() {
        host.eventsSubject
            .receive(on: DispatchQueue.main)
            .sink { [weak self] event in
                guard let self else { return }
                switch event {
                case .stackChanged, .weaveUpdated:
                    Task { await self.refreshStackAndWeaves() }
                case let .peersChanged(count):
                    self.peerCount = count
                    Task {
                        if let node = self.node {
                            let status = await Task.detached { node.peerMeshStatus() }.value
                            self.meshStatus = status
                        }
                    }
                case .networkChanged, .onboardingChanged, .qrIntroChanged, .devicePairChanged:
                    Task { await self.refreshAllSnapshots() }
                case .notify:
                    break
                }
            }
            .store(in: &cancellables)
    }

    private func beginShortBackgroundFlush(node: SubverseNode) {
        endBackgroundFlushIfNeeded()
        activeBgFlushTask = UIApplication.shared.beginBackgroundTask(withName: "SubverseBackgroundFlush") { [weak self] in
            Task { @MainActor in
                self?.endBackgroundFlushIfNeeded()
            }
        }
        Task.detached(priority: .utility) { [weak self] in
            node.setAppForeground(foreground: false)
            _ = node.syncOnceForBackground(waitMs: 1_500)
            await MainActor.run {
                self?.endBackgroundFlushIfNeeded()
            }
        }
    }

    private func endBackgroundFlushIfNeeded() {
        if activeBgFlushTask != .invalid {
            UIApplication.shared.endBackgroundTask(activeBgFlushTask)
            activeBgFlushTask = .invalid
        }
    }
}
