import Foundation
import Observation
import SwiftUI
@preconcurrency import SubverseCoreFFI

#if os(iOS)
import UIKit
#endif

// Rust `Arc<SubverseNode>` is `Send + Sync` with internal locking.
extension SubverseNode: @unchecked Sendable {}

public enum AppearanceMode: String, CaseIterable, Identifiable, Sendable {
    case system
    case light
    case dark

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .system: "System"
        case .light: "Light"
        case .dark: "Dark"
        }
    }

    public var colorScheme: ColorScheme? {
        switch self {
        case .system: nil
        case .light: .light
        case .dark: .dark
        }
    }
}

@MainActor
@Observable
public final class SubverseRuntime {
    private static let appearanceDefaultsKey = "org.skyrod.subverse.appearance_mode"

    public private(set) var isReady: Bool = false
    public private(set) var bootError: String?
    public private(set) var isBusy: Bool = false

    public private(set) var publicIdentity: PublicIdentity?
    public private(set) var onboardingStatus: OnboardingStatus?
    public private(set) var networkState: HostNetworkState = HostNetworkState(
        online: true,
        metered: false,
        saver: false,
        kind: "wifi"
    )
    public private(set) var meshStatus: PeerMeshStatus?
    public private(set) var savedRelays: [String] = []

    public private(set) var personas: [PersonaInfo] = []
    public private(set) var activePersona: PersonaInfo?
    public private(set) var linkedIdentities: [LinkedIdentityView] = []
    public private(set) var knownDevices: [VaultDeviceInfo] = []
    public private(set) var delegationInfo: DeviceDelegationInfo?

    public private(set) var qrIntroStage: QrIntroStage = .idle
    public private(set) var devicePairStage: PairDeviceStage = .idle
    public private(set) var pendingIntroductions: [PendingIntroView] = []
    public private(set) var trustedContacts: [ContactProvenance] = []

    public private(set) var weaves: [WeaveSummary] = []
    public private(set) var starterWeaves: [StarterWeaveInfo] = []
    public private(set) var stackPills: [StackPill] = []
    public private(set) var inspectedSlotTree: UiTree?
    public private(set) var wordSuggestions: [SuggestedWord] = []
    public private(set) var wordModules: [WordModuleCount] = []
    public private(set) var draftProjectedTypes: [String] = []
    public private(set) var wordCompletions: [WordCompletion] = []
    public private(set) var commandHistory: [HistoryEntry] = []
    public private(set) var schemaCount: Int = 0
    public private(set) var activeWeaveItems: [WeaveItem] = []
    public private(set) var activeWeaveScope: WeaveScopeView?
    public private(set) var activeWeavePersonaStatus: WeavePersonaStatus?
    public private(set) var activeContactProvenance: ContactProvenance?
    public private(set) var activeLocationShares: [ActiveLocationShareInfo] = []
    public private(set) var isSharingLocationBusy: Bool = false
    public private(set) var lastEvalOutput: String?
    public private(set) var weaveSubmitSeq: UInt64 = 0
    public private(set) var mapTileRevision: UInt64 = 0
    public private(set) var lastWeaveSubmitAt: Date = .distantPast

    public func markWeaveUserSubmit(weaveId: String?) {
        guard let wid = weaveId, wid != "workspace" else { return }
        weaveSubmitSeq &+= 1
        lastWeaveSubmitAt = Date()
    }

    public var selectedWeaveId: String? = nil
    public var selectedStackSlot: UInt32?
    public var selectedStackSlots: Set<UInt32> = []
    public var stackEditMode: Bool = false
    public var showHiddenWeaves: Bool = false
    public var appearanceMode: AppearanceMode {
        didSet {
            UserDefaults.standard.set(appearanceMode.rawValue, forKey: Self.appearanceDefaultsKey)
        }
    }

    public var bannerError: String?
    public var bannerToast: String?

    public let voiceRecorder = VoiceRecorder()
    public let voicePlayer = VoicePlayer()

    public private(set) var node: SubverseNode?
    public private(set) var host: ApplePlatformHost?

    private var isBooting: Bool = false
    private var eventLoopTask: Task<Void, Never>?
    private var pendingRefreshTask: Task<Void, Never>?
    private var draftSuggestTask: Task<Void, Never>?

    public init() {
        let saved = UserDefaults.standard.string(forKey: Self.appearanceDefaultsKey)
        self.appearanceMode = saved.flatMap(AppearanceMode.init(rawValue:)) ?? .system
    }

    public func bootIfNeeded(
        paths: SubversePaths? = nil,
        deviceName: String? = nil,
        secretStore: any SecretStore = DeviceLocalKeychainStore()
    ) {
        guard node == nil, !isBooting else { return }
        isBooting = true
        let resolvedName = deviceName ?? Self.defaultDeviceName()

        Task.detached(priority: .userInitiated) { [weak self] in
            do {
                let resolvedPaths = try paths ?? CacheSync.prepareDefaultPaths()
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
                let initialNet = platformHost.networkState()

                await MainActor.run {
                    guard let self else { return }
                    self.host = platformHost
                    self.node = createdNode
                    self.networkState = initialNet
                    self.isReady = true
                    self.isBooting = false
                    self.bootError = nil

                    SubverseNotifications.shared.configure { [weak self] weaveId in
                        self?.selectWeave(weaveId)
                    }
                    SubverseNotifications.shared.requestPermissionIfNeeded()
                    SubverseNotifications.shared.setActiveForegroundWeave(self.selectedWeaveId)

                    self.refreshAll()
                    self.startEventLoop(host: platformHost)
                    self.drainShareInbox()
                }
            } catch {
                let msg = error.localizedDescription
                await MainActor.run {
                    guard let self else { return }
                    self.bootError = msg
                    self.isReady = false
                    self.isBooting = false
                }
            }
        }
    }

    public func setAppForeground(_ foreground: Bool) {
        SubverseBackgroundSync.shared.handleSceneTransition(foreground: foreground, node: node)
        SubverseNotifications.shared.setActiveForegroundWeave(foreground ? selectedWeaveId : nil)
        guard let node else { return }
        Task.detached(priority: .utility) {
            node.setAppForeground(foreground: foreground)
        }
        if foreground {
            drainShareInbox()
        }
    }

    /// Ensures `SubverseNode` is booted and returns it for `BGAppRefreshTask` execution.
    nonisolated public func ensureBootedNodeForBackground() async -> SubverseNode? {
        if let existing = await MainActor.run(body: { self.node }) {
            return existing
        }
        await MainActor.run {
            self.bootIfNeeded()
        }
        for _ in 0..<80 {
            try? await Task.sleep(for: .milliseconds(100))
            if let booted = await MainActor.run(body: { self.node }) {
                return booted
            }
            let failed = await MainActor.run(body: { self.bootError != nil })
            if failed { break }
        }
        return await MainActor.run(body: { self.node })
    }

    public func drainShareInbox(inboxDirectory: URL? = nil) {
        guard let node else { return }
        guard let dir = inboxDirectory ?? ShareInboxDrainer.defaultInboxDirectory() else {
            return
        }
        let wid = selectedWeaveId ?? "workspace"
        Task.detached(priority: .userInitiated) { [weak self] in
            let (count, firstErr) = ShareInboxDrainer.drain(inboxDirectory: dir, node: node)
            guard count > 0 || firstErr != nil else { return }
            await self?.syncStackAndSuggestions(node: node, weaveId: wid, focusSlot: 0)
            await MainActor.run {
                guard let self else { return }
                self.refreshWeaves()
                if let firstErr {
                    self.bannerError = firstErr
                }
                if count > 0 {
                    self.showToast("Imported \(count) shared item\(count == 1 ? "" : "s") onto Stack")
                }
            }
        }
    }

    public func handleIncomingURL(_ url: URL) {
        guard url.scheme?.lowercased() == ShareInboxDrainer.deepLinkScheme else { return }
        let host = url.host?.lowercased() ?? ""
        if host == ShareInboxDrainer.ingestInboxHost {
            drainShareInbox()
            selectWeave("workspace")
        } else if host == "weave" {
            let wid = url.lastPathComponent.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
            if !wid.isEmpty {
                selectWeave(wid)
            }
        }
    }

    public var visibleWeaves: [WeaveSummary] {
        weaves.filter { showHiddenWeaves || !$0.isHidden }
    }

    public var selectedWeave: WeaveSummary? {
        guard let id = selectedWeaveId else { return nil }
        return weaves.first { $0.weaveId == id }
    }

    public func selectWeave(_ weaveId: String?) {
        selectedWeaveId = weaveId
        SubverseNotifications.shared.setActiveForegroundWeave(weaveId)
        guard let node else { return }
        Task.detached(priority: .userInitiated) {
            node.setActiveForegroundWeave(weaveId: weaveId)
            if let weaveId {
                _ = node.selectWeaveAsOwner(weaveId: weaveId)
            }
        }
        refreshActiveWeave()
        refreshPersonas()
        updateDraftIntelligence(draft: "")
    }

    public func refreshAll() {
        guard let node else { return }
        let selectedId = self.selectedWeaveId
        let inspectedIdx = self.selectedStackSlot
        if let host {
            self.networkState = host.networkState()
        }
        Task.detached(priority: .userInitiated) { [weak self] in
            let publicId = node.publicIdentity()
            let onboarding = node.onboardingStatus()
            let mesh = node.peerMeshStatus()
            let relays = node.savedRelays()
            let personas = node.personas()
            let activePersona = node.activePersona()
            let linked = node.linkedIdentities()
            let devices = node.knownDevices()
            let delegation = node.deviceDelegationInfo()
            let qr = node.qrIntroStatus()
            let pair = node.devicePairStatus()
            let pending = node.pendingIntroductions()
            let contacts = node.trustedContacts()
            let weaves = node.weaves()
            let starters = node.starterWeaves()
            let stack = node.stackStrip()
            let schemasCnt = node.loadedSchemas().count
            let history = node.commandHistory()

            let resolvedSel: String?
            if let sel = selectedId, weaves.contains(where: { $0.weaveId == sel }) {
                resolvedSel = sel
            } else {
                resolvedSel = nil
            }

            let validInspected: UInt32? = {
                if let idx = inspectedIdx, Int(idx) < stack.count { return idx }
                return nil
            }()
            let slotTree = validInspected.flatMap { node.inspectSlot(index: $0) }
            let sugg = node.suggestWordsForDraft(weaveId: resolvedSel ?? "workspace", draftBeforeCursor: "")

            let scope = resolvedSel.map { node.weaveScopeView(weaveId: $0) }
            let weavePersona = resolvedSel.flatMap { node.weavePersonaStatus(weaveId: $0) }
            let peerRoot = resolvedSel.flatMap { wid in
                weaves.first(where: { $0.weaveId == wid })?.peerRootAddress
            }
            let provenance = peerRoot.flatMap { $0.isEmpty ? nil : node.contactProvenance(peerAddress: $0) }

            await MainActor.run {
                guard let self else { return }
                self.publicIdentity = publicId
                self.onboardingStatus = onboarding
                self.meshStatus = mesh
                self.savedRelays = relays
                self.personas = personas
                self.activePersona = activePersona
                self.linkedIdentities = linked
                self.knownDevices = devices
                self.delegationInfo = delegation
                self.qrIntroStage = qr
                self.devicePairStage = pair
                self.pendingIntroductions = pending
                self.trustedContacts = contacts
                self.weaves = weaves
                self.starterWeaves = starters
                self.stackPills = stack
                self.selectedStackSlot = validInspected
                self.inspectedSlotTree = slotTree
                self.selectedStackSlots = self.selectedStackSlots.filter { Int($0) < stack.count }
                self.wordSuggestions = sugg.words
                self.wordModules = sugg.modules
                self.draftProjectedTypes = sugg.draftProjectedTypes
                self.commandHistory = history
                self.schemaCount = schemasCnt
                self.selectedWeaveId = resolvedSel
                self.activeWeaveScope = scope
                self.activeWeaveItems = scope?.items ?? []
                self.activeWeavePersonaStatus = weavePersona
                self.activeContactProvenance = provenance
            }
        }
    }

    public func refreshMesh() {
        guard let node else { return }
        if let host {
            self.networkState = host.networkState()
        }
        Task.detached(priority: .userInitiated) { [weak self] in
            let status = node.peerMeshStatus()
            let relays = node.savedRelays()
            await MainActor.run {
                self?.meshStatus = status
                self?.savedRelays = relays
            }
        }
    }

    public func refreshPersonas() {
        guard let node else { return }
        Task.detached(priority: .userInitiated) { [weak self] in
            let publicId = node.publicIdentity()
            let personas = node.personas()
            let activePersona = node.activePersona()
            let linked = node.linkedIdentities()
            let devices = node.knownDevices()
            let delegation = node.deviceDelegationInfo()
            let pending = node.pendingIntroductions()
            let contacts = node.trustedContacts()
            await MainActor.run {
                guard let self else { return }
                self.publicIdentity = publicId
                self.personas = personas
                self.activePersona = activePersona
                self.linkedIdentities = linked
                self.knownDevices = devices
                self.delegationInfo = delegation
                self.pendingIntroductions = pending
                self.trustedContacts = contacts
            }
        }
    }

    public func refreshWeaves() {
        guard let node else { return }
        let selectedId = self.selectedWeaveId
        Task.detached(priority: .userInitiated) { [weak self] in
            let weaves = node.weaves()
            let starters = node.starterWeaves()
            let pending = node.pendingIntroductions()
            let contacts = node.trustedContacts()
            let scope = selectedId.map { node.weaveScopeView(weaveId: $0) }
            let weavePersona = selectedId.flatMap { node.weavePersonaStatus(weaveId: $0) }
            let peerRoot = selectedId.flatMap { wid in
                weaves.first(where: { $0.weaveId == wid })?.peerRootAddress
            }
            let provenance = peerRoot.flatMap { $0.isEmpty ? nil : node.contactProvenance(peerAddress: $0) }
            await MainActor.run {
                guard let self else { return }
                self.weaves = weaves
                self.starterWeaves = starters
                self.pendingIntroductions = pending
                self.trustedContacts = contacts
                if self.selectedWeaveId == selectedId {
                    self.activeWeaveScope = scope
                    self.activeWeaveItems = scope?.items ?? []
                    self.activeWeavePersonaStatus = weavePersona
                    self.activeContactProvenance = provenance
                }
            }
        }
    }

    public func refreshActiveWeave() {
        guard let node, let wid = selectedWeaveId else {
            self.activeWeaveItems = []
            self.activeWeaveScope = nil
            self.activeWeavePersonaStatus = nil
            self.activeContactProvenance = nil
            return
        }
        let peerRoot = weaves.first(where: { $0.weaveId == wid })?.peerRootAddress
        Task.detached(priority: .userInitiated) { [weak self] in
            let scope = node.weaveScopeView(weaveId: wid)
            let weavePersona = node.weavePersonaStatus(weaveId: wid)
            let provenance = peerRoot.flatMap { $0.isEmpty ? nil : node.contactProvenance(peerAddress: $0) }
            await MainActor.run {
                guard let self, self.selectedWeaveId == wid else { return }
                self.activeWeaveScope = scope
                self.activeWeaveItems = scope.items
                self.activeWeavePersonaStatus = weavePersona
                self.activeContactProvenance = provenance
            }
        }
    }

    // MARK: - Weave Scope & Item Actions

    public func setWeaveFocus(weaveId: String, focusId: String?) {
        guard let node else { return }
        node.setWeaveFocus(weaveId: weaveId, focusId: focusId)
        refreshActiveWeave()
    }

    public func popWeaveFocus(weaveId: String) -> Bool {
        guard let node else { return false }
        let changed = node.popWeaveFocus(weaveId: weaveId)
        if changed {
            refreshActiveWeave()
        }
        return changed
    }

    public func setWeaveScopeMode(weaveId: String, mode: CollectionMode) {
        guard let node else { return }
        node.setWeaveScopeMode(weaveId: weaveId, mode: mode)
        refreshActiveWeave()
    }

    public func tapItemHandle(_ handle: String) {
        guard let node else { return }
        Task.detached(priority: .userInitiated) { [weak self] in
            node.tapItemHandle(handle: handle)
            let pills = node.stackStrip()
            await MainActor.run {
                guard let self else { return }
                self.stackPills = pills
                self.refreshActiveWeave()
                self.showToast("Pushed item to Stack")
            }
        }
    }

    public func payInvoice(weaveId: String, invoiceId: String) {
        guard let node else { return }
        Task.detached(priority: .userInitiated) { [weak self] in
            let ok = node.payInvoice(weaveId: weaveId, invoiceId: invoiceId)
            await MainActor.run {
                self?.refreshActiveWeave()
                if ok {
                    self?.showToast("Opened Lightning wallet")
                } else {
                    self?.bannerError = "Unable to launch Lightning payment URI"
                }
            }
        }
    }

    public func ensureDocumentSynced(_ handleOrStreamId: String) async -> UiTree? {
        guard let node else { return nil }
        return await Task.detached(priority: .userInitiated) {
            _ = node.ensureDocumentSynced(docHandleOrStreamId: handleOrStreamId)
            return node.inspectItemByHandleOrId(handleOrId: handleOrStreamId)
        }.value
    }

    // MARK: - Voice Notes, Media Ingest, File Export, Documents & Threading

    public func startVoiceRecording() {
        voicePlayer.stop()
        Task {
            do {
                try await voiceRecorder.start()
            } catch {
                bannerError = error.localizedDescription
            }
        }
    }

    public func cancelVoiceRecording() {
        voiceRecorder.cancel()
    }

    public func finishVoiceRecording(sendToWeaveId: String?) {
        guard let node else {
            voiceRecorder.cancel()
            return
        }
        let captured = voiceRecorder.stop()
        guard captured.samples.count >= Int(captured.sampleRate / 4) else {
            showToast("Voice note too short")
            return
        }
        let wid = selectedWeaveId ?? "workspace"
        let formatter = DateFormatter()
        formatter.dateFormat = "HH:mm"
        let title = "Voice Note \(formatter.string(from: Date()))"

        Task.detached(priority: .userInitiated) { [weak self] in
            let outcome = node.ingestVoiceNotePcm(
                title: title,
                sampleRate: captured.sampleRate,
                samplesI16: captured.samples
            )
            var sendErr: String?
            if outcome.ok, let targetWid = sendToWeaveId {
                let sendOut = node.sendStackSlotToWeave(slotIdx: 0, weaveId: targetWid)
                if !sendOut.ok {
                    sendErr = sendOut.errorMessage ?? "Saved voice note to Stack, but failed sending to weave"
                }
            }
            await self?.syncStackAndSuggestions(node: node, weaveId: wid, focusSlot: 0)
            await MainActor.run {
                guard let self else { return }
                self.refreshWeaves()
                if !outcome.ok {
                    self.bannerError = outcome.errorMessage ?? "Failed encoding voice note"
                } else if let sendErr {
                    self.bannerError = sendErr
                } else if sendToWeaveId != nil {
                    self.showToast("Sent Voice Note")
                } else {
                    self.showToast("Saved Voice Note onto Stack (#0)")
                }
            }
        }
    }

    public func toggleAudioPlayback(audioId: String, itemHandle: String?, durationMs: UInt64) {
        guard let node else { return }
        if voicePlayer.activePlayback?.audioId == audioId {
            try? voicePlayer.togglePlay(audioId: audioId, durationMs: durationMs) { nil }
            return
        }
        guard let handle = itemHandle, !handle.isEmpty else {
            bannerError = "Audio handle unavailable"
            return
        }
        Task.detached(priority: .userInitiated) { [weak self] in
            let bytes = node.readAudioBytes(itemHandle: handle)
            await MainActor.run {
                guard let self else { return }
                do {
                    try self.voicePlayer.togglePlay(audioId: audioId, durationMs: durationMs) { bytes }
                } catch {
                    self.bannerError = error.localizedDescription
                }
            }
        }
    }

    public func seekAudioPlayback(audioId: String, itemHandle: String?, durationMs: UInt64, fraction: Double) {
        guard let node else { return }
        if voicePlayer.activePlayback?.audioId == audioId {
            voicePlayer.seek(audioId: audioId, durationMs: durationMs, fraction: fraction) { nil }
            return
        }
        guard let handle = itemHandle, !handle.isEmpty else { return }
        Task.detached(priority: .userInitiated) { [weak self] in
            let bytes = node.readAudioBytes(itemHandle: handle)
            await MainActor.run {
                self?.voicePlayer.seek(audioId: audioId, durationMs: durationMs, fraction: fraction) { bytes }
            }
        }
    }

    public func cycleAudioSpeed() {
        voicePlayer.cycleSpeed()
    }

    public func shareLocation(durationMs: UInt64, sendToWeaveId: String?) {
        guard let node, !isSharingLocationBusy else { return }
        isSharingLocationBusy = true
        bannerError = nil
        let wid = selectedWeaveId ?? "workspace"
        if let targetWid = sendToWeaveId, targetWid != "workspace" {
            markWeaveUserSubmit(weaveId: targetWid)
        }
        Task.detached(priority: .userInitiated) { [weak self] in
            let outcome = node.shareLocation(durationMs: durationMs, sendToWeaveId: sendToWeaveId)
            let shares = node.activeLocationShares()
            await self?.syncStackAndSuggestions(node: node, weaveId: wid, focusSlot: sendToWeaveId == nil ? 0 : nil)
            await MainActor.run {
                guard let self else { return }
                self.isSharingLocationBusy = false
                self.activeLocationShares = shares
                self.refreshWeaves()
                if outcome.ok {
                    if sendToWeaveId != nil {
                        self.showToast(durationMs == 0 ? "Shared current location" : "Started live location share")
                    } else {
                        self.showToast(durationMs == 0 ? "Pushed Location onto Stack (#0)" : "Pushed Live Location stream onto Stack (#0)")
                    }
                } else {
                    self.bannerError = outcome.errorMessage ?? "Location permission denied or unavailable"
                }
            }
        }
    }

    public func stopLocationShare(streamId: String? = nil) {
        guard let node else { return }
        let wid = selectedWeaveId ?? "workspace"
        Task.detached(priority: .userInitiated) { [weak self] in
            _ = node.stopLocationShare(streamId: streamId)
            let shares = node.activeLocationShares()
            await self?.syncStackAndSuggestions(node: node, weaveId: wid)
            await MainActor.run {
                guard let self else { return }
                self.activeLocationShares = shares
                self.refreshWeaves()
                self.showToast("Stopped live location sharing")
            }
        }
    }

    public func ingestExternalData(
        filename: String,
        mimeHint: String? = nil,
        data: Data,
        sendToWeaveId: String? = nil
    ) {
        guard let node else { return }
        let wid = selectedWeaveId ?? "workspace"
        Task.detached(priority: .userInitiated) { [weak self] in
            let (outcome, kindLabel) = MediaIngest.ingestSmart(
                node: node,
                filename: filename,
                mimeHint: mimeHint,
                data: data
            )
            var sendErr: String?
            if outcome.ok, let targetWid = sendToWeaveId {
                let sendOut = node.sendStackSlotToWeave(slotIdx: 0, weaveId: targetWid)
                if !sendOut.ok {
                    sendErr = sendOut.errorMessage
                }
            }
            await self?.syncStackAndSuggestions(node: node, weaveId: wid, focusSlot: 0)
            await MainActor.run {
                guard let self else { return }
                self.refreshWeaves()
                if !outcome.ok {
                    self.bannerError = outcome.errorMessage ?? "Failed importing \(filename)"
                } else if let sendErr {
                    self.bannerError = sendErr
                } else if sendToWeaveId != nil {
                    self.showToast("Sent \(kindLabel) '\(filename)'")
                } else {
                    self.showToast("Added \(kindLabel) '\(filename)' to Stack (#0)")
                }
            }
        }
    }

    public func exportFileForOpen(itemHandle: String) async -> Result<URL, FileOpenError> {
        guard let node else {
            return .failure(.exportFailed("Subverse node is not ready"))
        }
        let exported = await Task.detached(priority: .userInitiated) {
            node.exportFileAttachment(itemHandle: itemHandle, forOpen: true)
        }.value
        return FileOpenBridge.validateSafeToOpen(exported)
    }

    public func exportFileForSave(itemHandle: String) async -> Result<PendingFileSave, FileOpenError> {
        guard let node else {
            return .failure(.exportFailed("Subverse node is not ready"))
        }
        return await Task.detached(priority: .userInitiated) { () -> Result<PendingFileSave, FileOpenError> in
            let res = node.exportFileAttachment(itemHandle: itemHandle, forOpen: false)
            guard res.ok, let path = res.path, !path.isEmpty else {
                return .failure(.exportFailed(res.errorMessage ?? "Unable to export file copy"))
            }
            do {
                let bytes = try Data(contentsOf: URL(fileURLWithPath: path))
                return .success(PendingFileSave(data: bytes, filename: res.filename, mimeType: res.mimeType))
            } catch {
                return .failure(.exportFailed("Failed reading exported file: \(error.localizedDescription)"))
            }
        }.value
    }

    public func loadStackMarkdownSnippets() async -> [(pill: StackPill, snippet: String)] {
        guard let node else { return [] }
        let pills = self.stackPills
        return await Task.detached(priority: .userInitiated) {
            pills.compactMap { pill in
                guard let snip = node.stackSlotMarkdownSnippet(index: pill.index), !snip.isEmpty else {
                    return nil
                }
                return (pill, snip)
            }
        }.value
    }

    public func previewMarkdownDraftAsync(title: String, summary: String, markdownBody: String) async -> UiTree? {
        guard let node else { return nil }
        return await Task.detached(priority: .userInitiated) {
            node.previewMarkdownDraft(title: title, summary: summary, markdownBody: markdownBody)
        }.value
    }

    public func createDocument(
        title: String,
        summary: String,
        markdownBody: String,
        sendToWeaveId: String?
    ) async -> String? {
        guard let node else { return "Subverse node is not ready" }
        let wid = selectedWeaveId ?? "workspace"
        let (outcome, sendErr) = await Task.detached(priority: .userInitiated) { () -> (EvalOutcome, String?) in
            let out = node.createDocumentToStack(title: title, summary: summary, markdownBody: markdownBody)
            var sErr: String?
            if out.ok, let targetWid = sendToWeaveId {
                let sOut = node.sendStackSlotToWeave(slotIdx: 0, weaveId: targetWid)
                if !sOut.ok {
                    sErr = sOut.errorMessage ?? "Created document on Stack, but failed sending to weave"
                }
            }
            return (out, sErr)
        }.value
        await syncStackAndSuggestions(node: node, weaveId: wid, focusSlot: 0)
        refreshWeaves()
        if !outcome.ok {
            return outcome.errorMessage ?? "Failed creating document"
        }
        if let sendErr {
            bannerError = sendErr
            return nil
        }
        showToast(sendToWeaveId != nil ? "Published '\(title)'" : "Saved '\(title)' to Stack (#0)")
        return nil
    }

    public func resolveCitationTree(targetId: String, streamId: String?, itemHandle: String?) async -> UiTree? {
        guard let node else { return nil }
        return await Task.detached(priority: .userInitiated) {
            if let handle = itemHandle, !handle.isEmpty {
                _ = node.ensureDocumentSynced(docHandleOrStreamId: handle)
                if let tree = node.inspectItemByHandleOrId(handleOrId: handle) {
                    return tree
                }
            }
            if let sid = streamId, !sid.isEmpty {
                _ = node.ensureDocumentSynced(docHandleOrStreamId: sid)
            }
            if !targetId.isEmpty {
                _ = node.ensureDocumentSynced(docHandleOrStreamId: targetId)
                if let tree = node.inspectItemByHandleOrId(handleOrId: targetId) {
                    return tree
                }
            }
            if let sid = streamId, !sid.isEmpty {
                return node.inspectItemByHandleOrId(handleOrId: sid)
            }
            return nil
        }.value
    }

    public func inspectItemRelationsAsync(targetId: String) async -> ItemRelationsView? {
        guard let node, !targetId.isEmpty else { return nil }
        return await Task.detached(priority: .userInitiated) {
            node.inspectItemRelations(targetId: targetId)
        }.value
    }

    public func inspectItemRelationsBundle(
        targetId: String,
        itemHandle: String?
    ) async -> (tree: UiTree?, relations: ItemRelationsView?) {
        guard let node else { return (nil, nil) }
        return await Task.detached(priority: .userInitiated) {
            let lookup = (itemHandle?.isEmpty == false) ? itemHandle! : targetId
            let tree = lookup.isEmpty ? nil : node.inspectItemByHandleOrId(handleOrId: lookup)
            let rel = targetId.isEmpty ? nil : node.inspectItemRelations(targetId: targetId)
            return (tree, rel)
        }.value
    }

    public func responseTargetsAsync(itemHandle: String, activeWeaveId: String?) async -> [ResponseTargetOption] {
        guard let node else { return [] }
        return await Task.detached(priority: .userInitiated) {
            node.responseTargetsForHandle(itemHandle: itemHandle, activeWeaveId: activeWeaveId)
        }.value
    }

    public func explainIdentityResolutionAsync(signerAddress: String, weaveId: String?) async -> IdentityResolutionView? {
        guard let node else { return nil }
        return await Task.detached(priority: .userInitiated) {
            node.explainIdentityResolution(signerAddress: signerAddress, weaveId: weaveId)
        }.value
    }

    public func sendResponseAsync(
        targetHandle: String,
        destKind: String,
        destId: String,
        text: String,
        stackSlot: UInt32?
    ) async -> String? {
        guard let node else { return "Subverse node is not ready" }
        let wid = selectedWeaveId ?? "workspace"
        let outcome = await Task.detached(priority: .userInitiated) {
            node.sendResponse(
                targetHandle: targetHandle,
                destKind: destKind,
                destId: destId,
                text: text,
                stackSlot: stackSlot
            )
        }.value
        await syncStackAndSuggestions(node: node, weaveId: wid)
        refreshWeaves()
        if !outcome.ok {
            return outcome.errorMessage ?? "Failed sending response"
        }
        showToast("Sent response")
        return nil
    }

    // MARK: - QR Introductions & Multi-Device Pairing

    public func refreshQrIntroStage() {
        guard let node else { return }
        self.qrIntroStage = node.qrIntroStatus()
        if case .completed(_, let weaveId) = self.qrIntroStage {
            refreshWeaves()
            if !weaveId.isEmpty {
                selectWeave(weaveId)
            }
        }
    }

    public func startQrIntro(choice: IntroIdentityChoice? = nil) async {
        guard let node else { return }
        let stage = await Task.detached(priority: .userInitiated) {
            if let choice {
                node.startQrIntroWithChoice(choice: choice)
            } else {
                node.startQrIntroduction()
            }
        }.value
        self.qrIntroStage = stage
    }

    public func submitScannedQr(_ payload: String) async -> EvalOutcome? {
        guard let node else { return nil }
        let clean = payload.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else { return nil }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.submitScannedQr(qrPayload: clean)
        }.value
        self.qrIntroStage = node.qrIntroStatus()
        if !outcome.ok {
            bannerError = outcome.errorMessage ?? "Invalid QR payload"
        }
        return outcome
    }

    public func confirmQrIntro(sessionId: String, localName: String, introPolicy: IntroPolicy) async -> EvalOutcome? {
        guard let node else { return nil }
        isBusy = true
        defer { isBusy = false }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.confirmQrIntroduction(sessionId: sessionId, localName: localName, introPolicy: introPolicy)
        }.value
        refreshAll()
        if outcome.ok, case .completed(_, let weaveId) = self.qrIntroStage, !weaveId.isEmpty {
            selectWeave(weaveId)
            showToast("Connected with \(localName)")
        }
        return outcome
    }

    public func cancelQrIntro() {
        guard let node else { return }
        node.cancelQrIntroduction()
        self.qrIntroStage = node.qrIntroStatus()
    }

    public func refreshDevicePairStage() {
        guard let node else { return }
        self.devicePairStage = node.devicePairStatus()
        if case .completed = self.devicePairStage {
            refreshAll()
        }
    }

    public func startPairNewDevice() async {
        guard let node else { return }
        let stage = await Task.detached(priority: .userInitiated) {
            node.startPairNewDevice()
        }.value
        self.devicePairStage = stage
    }

    public func submitScannedPairQr(_ payload: String) async -> EvalOutcome? {
        guard let node else { return nil }
        let clean = payload.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty else { return nil }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.submitScannedPairQr(qrPayload: clean)
        }.value
        self.devicePairStage = node.devicePairStatus()
        return outcome
    }

    public func confirmDevicePairing(sessionId: String) async -> EvalOutcome? {
        guard let node else { return nil }
        isBusy = true
        defer { isBusy = false }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.confirmDevicePairing(sessionId: sessionId)
        }.value
        refreshAll()
        if outcome.ok {
            showToast("Device paired!")
        }
        return outcome
    }

    public func revokeDevice(
        phrase: String,
        passphrase: String,
        targetChildHashB64: String,
        reason: String?
    ) async -> String? {
        guard let node else { return "Subverse node is not ready" }
        isBusy = true
        defer { isBusy = false }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.revokeDeviceWithMnemonic(
                phrase: phrase,
                passphrase: passphrase,
                targetChildHashB64: targetChildHashB64,
                reason: reason
            )
        }.value
        refreshAll()
        if outcome.ok {
            showToast("Revoked device & rotated Vault keys")
            return nil
        }
        return outcome.errorMessage ?? "Device revocation failed"
    }

    public func upgradeDeviceDelegation(phrase: String, passphrase: String) async -> String? {
        guard let node else { return "Subverse node is not ready" }
        isBusy = true
        defer { isBusy = false }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.upgradeDelegationWithMnemonic(phrase: phrase, passphrase: passphrase)
        }.value
        refreshAll()
        if outcome.ok {
            showToast("Upgraded device delegation to Hop-1")
            return nil
        }
        return outcome.errorMessage ?? "Delegation upgrade failed"
    }

    public func testWeaveNotifyPolicyAsync(weaveId: String, predicate: String) async -> NotifyTestReport? {
        guard let node else { return nil }
        return await Task.detached(priority: .userInitiated) {
            node.testWeaveNotifyPolicy(weaveId: weaveId, predicate: predicate)
        }.value
    }

    public func setWeaveNotifyPolicyAsync(weaveId: String, predicate: String?) async -> String? {
        guard let node else { return "Subverse node is not ready" }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.setWeaveNotifyPolicy(weaveId: weaveId, predicate: predicate)
        }.value
        refreshWeaves()
        if outcome.ok {
            showToast(predicate == nil ? "Reset notification policy" : "Saved notification policy")
            return nil
        }
        return outcome.errorMessage ?? "Invalid notification predicate"
    }

    public func cancelDevicePairing() {
        guard let node else { return }
        node.cancelDevicePairing()
        self.devicePairStage = node.devicePairStatus()
    }

    // MARK: - Brokered Introductions & Contact Trust

    public func introduceContacts(partyAAddress: String, partyBAddress: String, note: String?) async -> EvalOutcome? {
        guard let node else { return nil }
        isBusy = true
        defer { isBusy = false }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.introduceContacts(partyAAddress: partyAAddress, partyBAddress: partyBAddress, note: note)
        }.value
        refreshWeaves()
        if outcome.ok {
            showToast("Sent introduction")
        }
        return outcome
    }

    public func acceptIntroduction(inviteId: String, localName: String, introPolicy: IntroPolicy) async -> EvalOutcome? {
        guard let node else { return nil }
        isBusy = true
        defer { isBusy = false }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.acceptIntroduction(inviteId: inviteId, localName: localName, introPolicy: introPolicy)
        }.value
        refreshAll()
        if outcome.ok {
            showToast("Accepted introduction")
        }
        return outcome
    }

    public func ignoreIntroduction(inviteId: String) async -> EvalOutcome? {
        guard let node else { return nil }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.ignoreIntroduction(inviteId: inviteId)
        }.value
        refreshAll()
        return outcome
    }

    public func updateContactTrust(peerAddress: String, localName: String, introPolicy: IntroPolicy) async {
        guard let node else { return }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.updateContactTrust(peerAddress: peerAddress, localName: localName, introPolicy: introPolicy)
        }.value
        refreshWeaves()
        if outcome.ok {
            showToast("Updated contact")
        } else {
            bannerError = outcome.errorMessage ?? "Could not update contact"
        }
    }

    public func startFreshAnonChat(existingPeerWeaveId: String) async {
        guard let node else { return }
        let res = await Task.detached(priority: .userInitiated) {
            node.startFreshAnonChatWeave(existingPeerWeaveId: existingPeerWeaveId)
        }.value
        refreshAll()
        if res.ok, let wid = res.weaveId {
            selectWeave(wid)
            showToast("Started fresh anonymous chat")
        } else {
            bannerError = res.errorMessage ?? "Could not start anonymous chat"
        }
    }

    public func linkPersonaInWeave(weaveId: String, targetRootAddress: String) async {
        guard let node else { return }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.linkPersonaInWeave(weaveId: weaveId, targetRootAddress: targetRootAddress)
        }.value
        refreshAll()
        if outcome.ok {
            showToast("Linked persona in conversation")
        } else {
            bannerError = outcome.errorMessage ?? "Could not link persona"
        }
    }

    // MARK: - Onboarding Actions

    public func recordEntropy(bytes: Data) {
        guard let node else { return }
        let nanos = UInt64(DispatchTime.now().uptimeNanoseconds)
        let status = node.recordUserEntropy(eventBytes: bytes, timestampNanos: nanos)
        self.onboardingStatus = status
    }

    public func generateOnboardingSeed() async -> EvalOutcome? {
        guard let node else { return nil }
        isBusy = true
        defer { isBusy = false }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.generateOnboardingSeed()
        }.value
        refreshAll()
        if !outcome.ok {
            bannerError = outcome.errorMessage ?? "Failed to generate recovery seed"
        }
        return outcome
    }

    public func confirmSeedBackup(wordA: String, wordB: String) async -> EvalOutcome? {
        guard let node else { return nil }
        isBusy = true
        defer { isBusy = false }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.confirmSeedBackup(wordA: wordA, wordB: wordB)
        }.value
        refreshAll()
        return outcome
    }

    public func skipSeedBackupAcceptingRisk() async -> EvalOutcome? {
        guard let node else { return nil }
        isBusy = true
        defer { isBusy = false }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.skipSeedBackupAcceptingRisk()
        }.value
        refreshAll()
        return outcome
    }

    public func restoreFromMnemonic(phrase: String, passphrase: String) async -> EvalOutcome? {
        guard let node else { return nil }
        isBusy = true
        defer { isBusy = false }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.restoreFromMnemonic(phrase: phrase, passphrase: passphrase)
        }.value
        refreshAll()
        return outcome
    }

    public func suggestMnemonicWords(prefix: String, limit: UInt32 = 6) -> [String] {
        guard let node else { return [] }
        return node.suggestMnemonicWords(prefix: prefix, limit: limit)
    }

    public func parseVcardForProfile(_ vcfText: String) -> ParsedProfileDraft? {
        node?.parseVcardForProfile(vcfText: vcfText)
    }

    public func completeProfileSetup(
        displayName: String,
        bio: String,
        checkedFields: [ProfileFieldItem],
        avatar: AvatarUpload?,
        privateShippingAddress: String?
    ) async -> EvalOutcome? {
        guard let node else { return nil }
        isBusy = true
        defer { isBusy = false }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.completeProfileSetup(
                displayName: displayName,
                bio: bio,
                checkedFields: checkedFields,
                avatar: avatar,
                privateShippingAddress: privateShippingAddress
            )
        }.value
        refreshAll()
        return outcome
    }

    // MARK: - Persona & Profile Actions

    public func activePersonaProfileDraft() -> ParsedProfileDraft? {
        node?.activePersonaProfileDraft()
    }

    public func switchActivePersona(rootOrLabel: String) async {
        guard let node else { return }
        let res = await Task.detached(priority: .userInitiated) {
            node.switchActivePersona(rootOrLabel: rootOrLabel)
        }.value
        refreshAll()
        if res.ok {
            showToast("Switched persona to \(res.persona?.displayName ?? rootOrLabel)")
        } else {
            bannerError = res.errorMessage ?? "Could not switch persona"
        }
    }

    public func createNamedPersona(
        displayName: String,
        avatarGlyph: String?,
        patch: PersonaProfilePatch?
    ) async -> EvalOutcome? {
        guard let node else { return nil }
        isBusy = true
        defer { isBusy = false }
        let res = await Task.detached(priority: .userInitiated) { () -> EvalOutcome in
            let created = node.createNamedPersonaAction(displayName: displayName, avatarGlyph: avatarGlyph)
            guard created.ok else {
                return EvalOutcome(
                    ok: false,
                    errorMessage: created.errorMessage ?? "Failed creating persona",
                    stackDepth: 0
                )
            }
            if let patch {
                return node.applyProfilePatch(patch: patch)
            }
            return EvalOutcome(ok: true, errorMessage: nil, stackDepth: 0)
        }.value
        refreshAll()
        if res.ok {
            showToast("Created persona \(displayName)")
        }
        return res
    }

    public func createAnonymousPersona(labelHint: String? = nil) async {
        guard let node else { return }
        let res = await Task.detached(priority: .userInitiated) {
            node.createAnonymousPersonaAction(labelHint: labelHint)
        }.value
        refreshAll()
        if res.ok {
            showToast("Created anonymous persona")
        } else {
            bannerError = res.errorMessage ?? "Failed creating anonymous persona"
        }
    }

    public func applyProfilePatch(_ patch: PersonaProfilePatch) async -> EvalOutcome? {
        guard let node else { return nil }
        isBusy = true
        defer { isBusy = false }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.applyProfilePatch(patch: patch)
        }.value
        refreshAll()
        if outcome.ok {
            showToast("Profile updated")
        }
        return outcome
    }

    // MARK: - Weave Lifecycle Actions

    public func enableBatteryWeave(_ batteryId: String) async {
        guard let node else { return }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.enableBatteryWeave(batteryId: batteryId)
        }.value
        refreshWeaves()
        if outcome.ok {
            showToast("Enabled starter weave")
        } else {
            bannerError = outcome.errorMessage ?? "Could not enable starter weave"
        }
    }

    public func setWeavePaused(_ weaveId: String, paused: Bool) async {
        guard let node else { return }
        let outcome = await Task.detached(priority: .userInitiated) {
            paused ? node.pauseWeave(weaveId: weaveId) : node.resumeWeave(weaveId: weaveId)
        }.value
        refreshWeaves()
        if !outcome.ok {
            bannerError = outcome.errorMessage ?? "Failed updating weave state"
        }
    }

    public func setWeaveHidden(_ weaveId: String, hidden: Bool) async {
        guard let node else { return }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.setWeaveHidden(weaveId: weaveId, hidden: hidden)
        }.value
        refreshWeaves()
        if !outcome.ok {
            bannerError = outcome.errorMessage ?? "Failed updating weave visibility"
        }
    }

    public func deleteWeave(_ weaveId: String) async {
        guard let node else { return }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.deleteWeave(weaveId: weaveId)
        }.value
        if selectedWeaveId == weaveId {
            selectedWeaveId = nil
        }
        refreshWeaves()
        if outcome.ok {
            showToast("Deleted weave")
        } else {
            bannerError = outcome.errorMessage ?? "Failed deleting weave"
        }
    }

    public func inspectWeaveProgram(_ weaveId: String) -> String? {
        node?.inspectWeaveProgram(weaveId: weaveId)
    }

    // MARK: - Network Relay Actions

    public func connectRelay(_ multiaddr: String) async -> EvalOutcome? {
        guard let node else { return nil }
        let trimmed = multiaddr.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.connectRelay(multiaddr: trimmed)
        }.value
        refreshMesh()
        if outcome.ok {
            showToast("Connected relay")
        } else {
            bannerError = outcome.errorMessage ?? "Failed connecting relay"
        }
        return outcome
    }

    public func removeSavedRelay(_ multiaddr: String) async {
        guard let node else { return }
        let outcome = await Task.detached(priority: .userInitiated) {
            node.removeSavedRelay(multiaddr: multiaddr)
        }.value
        refreshMesh()
        if !outcome.ok {
            bannerError = outcome.errorMessage ?? "Failed removing relay"
        }
    }

    // MARK: - Weave Messaging & REPL Actions

    public func sendTextToSelectedWeave(_ text: String) {
        guard let node, let wid = selectedWeaveId else { return }
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        markWeaveUserSubmit(weaveId: wid)
        Task.detached(priority: .userInitiated) { [weak self] in
            node.sendToWeave(weaveId: wid, text: trimmed)
            await MainActor.run {
                self?.refreshActiveWeave()
                self?.refreshWeaves()
            }
        }
    }

    public func evalSmokeKcats(_ code: String, weaveId: String? = nil) {
        guard let node else { return }
        let wid = weaveId ?? selectedWeaveId ?? "workspace"
        markWeaveUserSubmit(weaveId: wid)
        let inspectedIdx = self.selectedStackSlot
        Task.detached(priority: .userInitiated) { [weak self] in
            let outcome = node.evalKcats(weaveId: wid, code: code)
            let pills = node.stackStrip()
            let newInspected: UInt32? = pills.isEmpty ? nil : (inspectedIdx.flatMap { Int($0) < pills.count ? $0 : 0 } ?? 0)
            let slotTree = newInspected.flatMap { node.inspectSlot(index: $0) }
            let sugg = node.suggestWordsForDraft(weaveId: wid, draftBeforeCursor: "")
            let history = node.commandHistory()
            await MainActor.run {
                guard let self else { return }
                self.stackPills = pills
                self.selectedStackSlot = newInspected
                self.inspectedSlotTree = slotTree
                self.selectedStackSlots = self.selectedStackSlots.filter { Int($0) < pills.count }
                self.wordSuggestions = sugg.words
                self.wordModules = sugg.modules
                self.draftProjectedTypes = sugg.draftProjectedTypes
                self.wordCompletions = []
                self.commandHistory = history
                self.refreshWeaves()
                if outcome.ok {
                    let top = pills.first?.summary ?? "(empty stack)"
                    self.lastEvalOutput = "OK (depth \(outcome.stackDepth)) · ToS: \(top)"
                } else {
                    self.lastEvalOutput = "Error: \(outcome.errorMessage ?? "unknown")"
                    self.bannerError = outcome.errorMessage
                }
            }
        }
    }

    // MARK: - Stack Workbench & REPL Intelligence

    public func inspectStackSlot(_ index: UInt32?) {
        selectedStackSlot = index
        guard let node, let index else {
            inspectedSlotTree = nil
            return
        }
        Task.detached(priority: .userInitiated) { [weak self] in
            let tree = node.inspectSlot(index: index)
            await MainActor.run {
                guard let self, self.selectedStackSlot == index else { return }
                self.inspectedSlotTree = tree
            }
        }
    }

    public func toggleMultiSelectStackSlot(_ index: UInt32) {
        if selectedStackSlots.contains(index) {
            selectedStackSlots.remove(index)
        } else {
            selectedStackSlots.insert(index)
        }
    }

    public func dropStackSlot(_ index: UInt32) {
        guard let node else { return }
        let wid = selectedWeaveId ?? "workspace"
        Task.detached(priority: .userInitiated) { [weak self] in
            node.dropSlot(index: index)
            await self?.syncStackAndSuggestions(node: node, weaveId: wid)
        }
    }

    public func dropSelectedStackSlots() {
        guard let node, !selectedStackSlots.isEmpty else { return }
        let indicesDesc = selectedStackSlots.sorted(by: >)
        selectedStackSlots.removeAll()
        let wid = selectedWeaveId ?? "workspace"
        Task.detached(priority: .userInitiated) { [weak self] in
            for idx in indicesDesc {
                node.dropSlot(index: idx)
            }
            await self?.syncStackAndSuggestions(node: node, weaveId: wid)
        }
    }

    public func reorderStack(from: UInt32, to: UInt32) {
        guard let node, from != to else { return }
        let wid = selectedWeaveId ?? "workspace"
        Task.detached(priority: .userInitiated) { [weak self] in
            node.reorderStack(fromIdx: from, toIdx: to)
            await self?.syncStackAndSuggestions(node: node, weaveId: wid, focusSlot: to)
        }
    }

    public func swapTopTwo() {
        guard stackPills.count >= 2 else { return }
        reorderStack(from: 0, to: 1)
    }

    public func putIntoContainer(valueIdx: UInt32, containerIdx: UInt32) {
        guard let node, valueIdx != containerIdx else { return }
        let wid = selectedWeaveId ?? "workspace"
        Task.detached(priority: .userInitiated) { [weak self] in
            let outcome = node.putInto(valueIdx: valueIdx, containerIdx: containerIdx)
            await self?.syncStackAndSuggestions(node: node, weaveId: wid)
            await MainActor.run {
                if outcome.ok {
                    self?.showToast("Put item into container (📮)")
                } else {
                    self?.bannerError = outcome.errorMessage ?? "Could not put item into container"
                }
            }
        }
    }

    public func sendStackSlotToWeave(slotIdx: UInt32, weaveId: String) {
        guard let node else { return }
        markWeaveUserSubmit(weaveId: weaveId)
        Task.detached(priority: .userInitiated) { [weak self] in
            let outcome = node.sendStackSlotToWeave(slotIdx: slotIdx, weaveId: weaveId)
            await self?.syncStackAndSuggestions(node: node, weaveId: weaveId)
            await MainActor.run {
                guard let self else { return }
                self.refreshWeaves()
                if outcome.ok {
                    self.showToast("Sent Stack item #\(slotIdx)")
                } else {
                    self.bannerError = outcome.errorMessage ?? "Cannot send this item to weave"
                }
            }
        }
    }

    public func sendSelectedStackSlotsToWeave(weaveId: String) {
        guard let node, !selectedStackSlots.isEmpty else { return }
        markWeaveUserSubmit(weaveId: weaveId)
        let indicesAsc = selectedStackSlots.sorted()
        selectedStackSlots.removeAll()
        Task.detached(priority: .userInitiated) { [weak self] in
            var firstErr: String?
            var sent = 0
            for idx in indicesAsc {
                let out = node.sendStackSlotToWeave(slotIdx: idx, weaveId: weaveId)
                if out.ok {
                    sent += 1
                } else if firstErr == nil {
                    firstErr = out.errorMessage
                }
            }
            await self?.syncStackAndSuggestions(node: node, weaveId: weaveId)
            await MainActor.run {
                guard let self else { return }
                self.refreshWeaves()
                if let firstErr {
                    self.bannerError = firstErr
                } else if sent > 0 {
                    self.showToast("Sent \(sent) Stack item\(sent == 1 ? "" : "s")")
                }
            }
        }
    }

    public func updateDraftIntelligence(draft: String, weaveId: String? = nil) {
        guard let node else { return }
        let wid = weaveId ?? selectedWeaveId ?? "workspace"
        draftSuggestTask?.cancel()
        draftSuggestTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .milliseconds(35))
            guard !Task.isCancelled else { return }
            let scan = KcatsDraftScanner.scan(draftBeforeCursor: draft)
            let prefix = (!scan.inString && !scan.inComment) ? scan.trailingPrefix : ""
            Task.detached(priority: .userInitiated) { [weak self] in
                let sugg = node.suggestWordsForDraft(weaveId: wid, draftBeforeCursor: draft)
                let comps: [WordCompletion] = prefix.isEmpty
                    ? []
                    : Array(node.completeKcatsToken(weaveId: wid, prefix: prefix, draftBeforeCursor: draft).prefix(10))
                await MainActor.run {
                    guard let self else { return }
                    self.wordSuggestions = sugg.words
                    self.wordModules = sugg.modules
                    self.draftProjectedTypes = sugg.draftProjectedTypes
                    self.wordCompletions = comps
                }
            }
        }
    }

    public func refreshHistory() {
        guard let node else { return }
        Task.detached(priority: .userInitiated) { [weak self] in
            let hist = node.commandHistory()
            await MainActor.run {
                self?.commandHistory = hist
            }
        }
    }

    private nonisolated func syncStackAndSuggestions(node: SubverseNode, weaveId: String, focusSlot: UInt32? = nil) async {
        let pills = node.stackStrip()
        let sugg = node.suggestWordsForDraft(weaveId: weaveId, draftBeforeCursor: "")
        let history = node.commandHistory()
        let shares = node.activeLocationShares()
        let currentInspected = await MainActor.run { focusSlot ?? self.selectedStackSlot }
        let validInspected: UInt32? = currentInspected.flatMap { Int($0) < pills.count ? $0 : (pills.isEmpty ? nil : 0) }
        let slotTree = validInspected.flatMap { node.inspectSlot(index: $0) }
        await MainActor.run {
            self.stackPills = pills
            self.selectedStackSlot = validInspected
            self.inspectedSlotTree = slotTree
            self.selectedStackSlots = self.selectedStackSlots.filter { Int($0) < pills.count }
            self.wordSuggestions = sugg.words
            self.wordModules = sugg.modules
            self.draftProjectedTypes = sugg.draftProjectedTypes
            self.commandHistory = history
            self.activeLocationShares = shares
        }
    }

    public func showToast(_ message: String) {
        bannerToast = message
        Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(2.5))
            if self?.bannerToast == message {
                self?.bannerToast = nil
            }
        }
    }

    // MARK: - Event Loop (Coalesced)

    private func startEventLoop(host: ApplePlatformHost) {
        eventLoopTask?.cancel()
        eventLoopTask = Task { [weak self] in
            for await event in host.events {
                guard !Task.isCancelled, let self else { break }
                switch event {
                case .stackChanged:
                    if let node = self.node {
                        let wid = self.selectedWeaveId ?? "workspace"
                        Task.detached(priority: .userInitiated) { [weak self] in
                            await self?.syncStackAndSuggestions(node: node, weaveId: wid)
                        }
                    }
                case .weaveUpdated(let weaveId):
                    self.mapTileRevision &+= 1
                    self.scheduleCoalescedWeaveRefresh(changedWeaveId: weaveId)
                case .networkChanged(let state):
                    self.networkState = state
                    self.refreshMesh()
                case .peersChanged:
                    self.refreshMesh()
                case .onboardingChanged:
                    self.refreshAll()
                case .qrIntroChanged:
                    self.refreshQrIntroStage()
                case .devicePairChanged:
                    self.refreshDevicePairStage()
                case .notify(let notification):
                    SubverseNotifications.shared.post(notification)
                }
            }
        }
    }

    private func scheduleCoalescedWeaveRefresh(changedWeaveId: String) {
        pendingRefreshTask?.cancel()
        pendingRefreshTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .milliseconds(80))
            guard !Task.isCancelled, let self, let node = self.node else { return }
            let selectedId = self.selectedWeaveId
            Task.detached(priority: .userInitiated) { [weak self] in
                let weaves = node.weaves()
                let pending = node.pendingIntroductions()
                let scope = (selectedId == changedWeaveId) ? selectedId.map { node.weaveScopeView(weaveId: $0) } : nil
                await MainActor.run {
                    guard let self else { return }
                    self.weaves = weaves
                    self.pendingIntroductions = pending
                    if let scope, self.selectedWeaveId == changedWeaveId {
                        self.activeWeaveScope = scope
                        self.activeWeaveItems = scope.items
                    }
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
