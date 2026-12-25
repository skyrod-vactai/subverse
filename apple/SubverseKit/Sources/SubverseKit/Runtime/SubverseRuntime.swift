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

    public private(set) var weaves: [WeaveSummary] = []
    public private(set) var starterWeaves: [StarterWeaveInfo] = []
    public private(set) var stackPills: [StackPill] = []
    public private(set) var activeWeaveItems: [WeaveItem] = []
    public private(set) var activeWeavePersonaStatus: WeavePersonaStatus?
    public private(set) var lastEvalOutput: String?

    public var selectedWeaveId: String? = "workspace"
    public var showHiddenWeaves: Bool = false
    public var appearanceMode: AppearanceMode {
        didSet {
            UserDefaults.standard.set(appearanceMode.rawValue, forKey: Self.appearanceDefaultsKey)
        }
    }

    public var bannerError: String?
    public var bannerToast: String?

    public private(set) var node: SubverseNode?
    public private(set) var host: ApplePlatformHost?

    private var eventLoopTask: Task<Void, Never>?
    private var pendingRefreshTask: Task<Void, Never>?

    public init() {
        let saved = UserDefaults.standard.string(forKey: Self.appearanceDefaultsKey)
        self.appearanceMode = saved.flatMap(AppearanceMode.init(rawValue:)) ?? .system
    }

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
            self.networkState = platformHost.networkState()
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

    public var visibleWeaves: [WeaveSummary] {
        weaves.filter { showHiddenWeaves || !$0.isHidden }
    }

    public var selectedWeave: WeaveSummary? {
        guard let id = selectedWeaveId else { return nil }
        return weaves.first { $0.weaveId == id }
    }

    public func selectWeave(_ weaveId: String?) {
        selectedWeaveId = weaveId
        guard let node else { return }
        Task.detached(priority: .userInitiated) {
            node.setActiveForegroundWeave(weaveId: weaveId)
            if let weaveId {
                _ = node.selectWeaveAsOwner(weaveId: weaveId)
            }
        }
        refreshActiveWeave()
        refreshPersonas()
    }

    public func refreshAll() {
        guard let node else { return }
        if let host {
            self.networkState = host.networkState()
        }
        self.publicIdentity = node.publicIdentity()
        self.onboardingStatus = node.onboardingStatus()
        self.meshStatus = node.peerMeshStatus()
        self.savedRelays = node.savedRelays()
        self.personas = node.personas()
        self.activePersona = node.activePersona()
        self.linkedIdentities = node.linkedIdentities()
        self.knownDevices = node.knownDevices()
        self.delegationInfo = node.deviceDelegationInfo()
        self.weaves = node.weaves()
        self.starterWeaves = node.starterWeaves()
        self.stackPills = node.stackStrip()

        if let sel = selectedWeaveId, !weaves.contains(where: { $0.weaveId == sel }) {
            selectedWeaveId = weaves.first?.weaveId
        }
        refreshActiveWeave()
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
        self.publicIdentity = node.publicIdentity()
        self.personas = node.personas()
        self.activePersona = node.activePersona()
        self.linkedIdentities = node.linkedIdentities()
        self.knownDevices = node.knownDevices()
        self.delegationInfo = node.deviceDelegationInfo()
    }

    public func refreshWeaves() {
        guard let node else { return }
        self.weaves = node.weaves()
        self.starterWeaves = node.starterWeaves()
        refreshActiveWeave()
    }

    public func refreshActiveWeave() {
        guard let node, let wid = selectedWeaveId else {
            self.activeWeaveItems = []
            self.activeWeavePersonaStatus = nil
            return
        }
        self.activeWeaveItems = node.weaveItems(weaveId: wid)
        self.activeWeavePersonaStatus = node.weavePersonaStatus(weaveId: wid)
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
            selectedWeaveId = "workspace"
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

    // MARK: - Basic Weave / REPL Actions (expanded in Milestones 2–3)

    public func sendTextToSelectedWeave(_ text: String) {
        guard let node, let wid = selectedWeaveId else { return }
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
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
        let outcome = node.evalKcats(weaveId: wid, code: code)
        self.stackPills = node.stackStrip()
        self.refreshActiveWeave()
        if outcome.ok {
            let top = stackPills.first?.summary ?? "(empty stack)"
            self.lastEvalOutput = "OK (depth \(outcome.stackDepth)) · ToS: \(top)"
        } else {
            self.lastEvalOutput = "Error: \(outcome.errorMessage ?? "unknown")"
            self.bannerError = outcome.errorMessage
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
                    self.stackPills = self.node?.stackStrip() ?? []
                case .weaveUpdated(let weaveId):
                    self.scheduleCoalescedWeaveRefresh(changedWeaveId: weaveId)
                case .networkChanged(let state):
                    self.networkState = state
                    self.refreshMesh()
                case .peersChanged:
                    self.refreshMesh()
                case .onboardingChanged:
                    self.refreshAll()
                case .notify, .qrIntroChanged, .devicePairChanged:
                    break
                }
            }
        }
    }

    private func scheduleCoalescedWeaveRefresh(changedWeaveId: String) {
        pendingRefreshTask?.cancel()
        pendingRefreshTask = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .milliseconds(60))
            guard !Task.isCancelled, let self else { return }
            self.weaves = self.node?.weaves() ?? []
            if self.selectedWeaveId == changedWeaveId {
                self.refreshActiveWeave()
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
