import PhotosUI
import SwiftUI
import UniformTypeIdentifiers
@preconcurrency import SubverseCoreFFI

/// Instant-read top-bar Persona Badge distinguishing anonymous sessions (cloaked icon)
/// from named public profiles (VisualHash / avatar / glyph) without requiring a tap.
public struct PersonaBadgeButton: View {
    @Bindable var runtime: SubverseRuntime
    let action: () -> Void

    public init(runtime: SubverseRuntime, action: @escaping () -> Void) {
        self.runtime = runtime
        self.action = action
    }

    public var body: some View {
        let persona = runtime.activePersona
        Button(action: action) {
            HStack(spacing: 6) {
                if persona?.isAnonymous == true {
                    CloakedPersonaBadge(size: 24)
                } else if let avatarBytes = runtime.publicIdentity?.avatarBytes,
                          let img = AvatarImageHelper.swiftUIImage(from: avatarBytes) {
                    img
                        .resizable()
                        .scaledToFill()
                        .frame(width: 24, height: 24)
                        .clipShape(Circle())
                } else if let addr = persona?.rootAddress ?? runtime.publicIdentity?.address, !addr.isEmpty {
                    VisualHashAvatar(rootId: addr, size: 24)
                } else {
                    Image(systemName: "person.crop.circle")
                }

                #if os(macOS)
                Text(persona?.displayName ?? runtime.publicIdentity?.displayName ?? "Identity")
                    .font(.callout.weight(.medium))
                    .lineLimit(1)
                #endif
            }
        }
        .help(persona?.isAnonymous == true ? "Active Persona: Anonymous" : "Active Persona: \(persona?.displayName ?? "Identity")")
    }
}

public enum ProfileEditorMode: Identifiable {
    case createNew
    case editActive

    public var id: String {
        switch self {
        case .createNew: "createNew"
        case .editActive: "editActive"
        }
    }
}

/// Identity & Persona management sheet matching Desktop's Identity drawer and Android's Persona sheet.
public struct PersonaIdentitySheet: View {
    @Bindable var runtime: SubverseRuntime
    @Environment(\.dismiss) private var dismiss

    @State private var editorMode: ProfileEditorMode?
    @State private var peekTarget: (label: String, id: String)?
    @State private var showQrIntro = false
    @State private var showLinkDevice = false
    @State private var showIntroduceContacts = false
    @State private var acceptingPendingIntro: PendingIntroView?
    @State private var revokingDevice: VaultDeviceInfo?
    @State private var showUpgradeDelegation = false

    public init(runtime: SubverseRuntime) {
        self.runtime = runtime
    }

    public var body: some View {
        NavigationStack {
            List {
                activeIdentitySection
                connectionsSection
                personasSection
                devicesSection
                if !runtime.linkedIdentities.isEmpty {
                    linkedIdentitiesSection
                }
                appearanceSection
            }
            .navigationTitle("Identity & Personas")
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
            .sheet(item: $editorMode) { mode in
                PersonaProfileEditorSheet(runtime: runtime, mode: mode)
            }
            .sheet(isPresented: Binding(
                get: { peekTarget != nil },
                set: { if !$0 { peekTarget = nil } }
            )) {
                if let target = peekTarget {
                    PeekIdSheet(label: target.label, rawId: target.id)
                }
            }
            .sheet(isPresented: $showQrIntro) {
                QrIntroSheet(runtime: runtime)
            }
            .sheet(isPresented: $showLinkDevice) {
                LinkNewDeviceSheet(runtime: runtime, startAsNewDevice: false)
            }
            .sheet(isPresented: $showIntroduceContacts) {
                IntroduceContactsSheet(runtime: runtime)
            }
            .sheet(isPresented: Binding(
                get: { acceptingPendingIntro != nil },
                set: { if !$0 { acceptingPendingIntro = nil } }
            )) {
                if let intro = acceptingPendingIntro {
                    AcceptIntroSheet(
                        runtime: runtime,
                        inviteId: intro.inviteId,
                        suggestedName: intro.subjectDisplayName
                    )
                }
            }
            .sheet(isPresented: Binding(
                get: { revokingDevice != nil },
                set: { if !$0 { revokingDevice = nil } }
            )) {
                if let dev = revokingDevice {
                    DeviceMnemonicAuthSheet(runtime: runtime, mode: .revoke(dev))
                }
            }
            .sheet(isPresented: $showUpgradeDelegation) {
                DeviceMnemonicAuthSheet(runtime: runtime, mode: .upgradeHop1)
            }
        }
        .frame(minWidth: 380, minHeight: 460)
        .onAppear { runtime.refreshPersonas() }
    }

    private var activeIdentitySection: some View {
        Section("Active Persona") {
            let persona = runtime.activePersona
            let addr = persona?.rootAddress ?? runtime.publicIdentity?.address ?? ""
            HStack(spacing: 12) {
                if persona?.isAnonymous == true {
                    CloakedPersonaBadge(size: 46)
                } else if let bytes = runtime.publicIdentity?.avatarBytes,
                          let img = AvatarImageHelper.swiftUIImage(from: bytes) {
                    img
                        .resizable()
                        .scaledToFill()
                        .frame(width: 46, height: 46)
                        .clipShape(Circle())
                } else if !addr.isEmpty {
                    VisualHashAvatar(rootId: addr, size: 46)
                }

                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(persona?.displayName ?? runtime.publicIdentity?.displayName ?? "Unknown")
                            .font(.headline)
                        if persona?.isAnonymous == true {
                            Text("Anonymous")
                                .font(.caption2.weight(.semibold))
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(.secondary.opacity(0.18), in: Capsule())
                        }
                    }
                    if !addr.isEmpty {
                        Button {
                            peekTarget = (persona?.displayName ?? "Root Address", addr)
                        } label: {
                            Text(addr)
                                .font(.caption.monospaced())
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                                .truncationMode(.middle)
                        }
                        .buttonStyle(.plain)
                    }
                    if let bio = runtime.publicIdentity?.bio, !bio.isEmpty, persona?.isAnonymous != true {
                        Text(bio)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                            .textSelection(.enabled)
                    }
                }
                Spacer()
            }

            if persona?.isAnonymous != true {
                Button {
                    editorMode = .editActive
                } label: {
                    Label("Edit Public Profile", systemImage: "pencil")
                }
            }
        }
    }

    private var connectionsSection: some View {
        Section("Connections & Devices") {
            Button {
                showQrIntro = true
            } label: {
                Label("Introduce In Person (QR)", systemImage: "qrcode")
            }

            Button {
                showIntroduceContacts = true
            } label: {
                Label("Introduce Two Contacts", systemImage: "person.2.wave.2")
            }

            Button {
                showLinkDevice = true
            } label: {
                Label("Link New Device", systemImage: "laptopcomputer.and.iphone")
            }

            ForEach(runtime.pendingIntroductions, id: \.inviteId) { pending in
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(pending.introducerName) → \(pending.subjectDisplayName)")
                            .font(.callout.weight(.medium))
                        if let note = pending.note, !note.isEmpty {
                            Text(note).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                    Spacer()
                    Button("Accept") {
                        acceptingPendingIntro = pending
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                }
            }
        }
    }

    private var personasSection: some View {
        Section("Personas (\"Worlds\")") {
            ForEach(runtime.personas, id: \.rootAddress) { p in
                Button {
                    guard !p.isActive else { return }
                    Task {
                        await runtime.switchActivePersona(rootOrLabel: p.rootAddress)
                    }
                } label: {
                    HStack(spacing: 10) {
                        if p.isAnonymous {
                            CloakedPersonaBadge(size: 30)
                        } else {
                            VisualHashAvatar(rootId: p.rootAddress, size: 30)
                        }
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 5) {
                                if !p.avatarGlyph.isEmpty {
                                    Text(p.avatarGlyph)
                                }
                                Text(p.displayName)
                                    .font(.body.weight(p.isActive ? .semibold : .regular))
                                    .foregroundStyle(.primary)
                            }
                            Text(p.isAnonymous ? (p.rootPublished ? "Anonymous · Published" : "Anonymous · Unpublished (Zero Footprint)") : p.rootAddress)
                                .font(.caption2.monospaced())
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                                .truncationMode(.middle)
                        }
                        Spacer()
                        if p.isActive {
                            Image(systemName: "checkmark.circle.fill")
                                .foregroundStyle(.tint)
                        }
                    }
                }
                .contextMenu {
                    Button {
                        peekTarget = (p.displayName, p.rootAddress)
                    } label: {
                        Label("Inspect Root ID", systemImage: "person.text.rectangle")
                    }
                    Button {
                        PlatformClipboard.copy(p.rootAddress)
                        runtime.showToast("Copied root address")
                    } label: {
                        Label("Copy Root Address", systemImage: "doc.on.doc")
                    }
                }
            }

            Button {
                editorMode = .createNew
            } label: {
                Label("New Named Persona", systemImage: "person.badge.plus")
            }

            Button {
                Task {
                    await runtime.createAnonymousPersona()
                }
            } label: {
                Label("New Anonymous Persona", systemImage: "eye.slash")
            }
        }
    }

    private var devicesSection: some View {
        Section("Devices & Delegation") {
            if let info = runtime.delegationInfo {
                LabeledContent("Delegation Hop Depth", value: "\(info.hopDepth)")
                LabeledContent("Known Devices", value: "\(info.knownDeviceCount)")
                if info.canUpgradeToDirect {
                    Button {
                        showUpgradeDelegation = true
                    } label: {
                        Label("Upgrade This Device to Hop-1 Direct…", systemImage: "arrow.up.shield")
                    }
                }
            }
            ForEach(runtime.knownDevices, id: \.childHashB64) { dev in
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(dev.deviceName)
                                .font(.body)
                            if dev.isCurrentDevice {
                                Text("This Device")
                                    .font(.caption2.weight(.semibold))
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(Color.accentColor.opacity(0.15), in: Capsule())
                            }
                            if dev.isRevoked {
                                Text("Revoked")
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(.red)
                            }
                        }
                        Text("Hop \(dev.hopDepth) · \(dev.deviceSlotHex)")
                            .font(.caption2.monospaced())
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    if !dev.isCurrentDevice && !dev.isRevoked {
                        Button("Revoke…", role: .destructive) {
                            revokingDevice = dev
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    }
                }
            }
        }
    }

    private var linkedIdentitiesSection: some View {
        Section("Linked Identities") {
            ForEach(runtime.linkedIdentities, id: \.targetAddress) { link in
                VStack(alignment: .leading, spacing: 2) {
                    Text(link.sourceAddress)
                        .font(.caption2.monospaced())
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Text("→ \(link.targetAddress)")
                        .font(.caption2.monospaced())
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                .textSelection(.enabled)
            }
        }
    }

    private var appearanceSection: some View {
        Section("Appearance") {
            Picker("Theme", selection: $runtime.appearanceMode) {
                ForEach(AppearanceMode.allCases) { mode in
                    Text(mode.title).tag(mode)
                }
            }
            .pickerStyle(.segmented)
        }
    }
}

/// Sheet for creating a new named persona or editing the active persona's public profile.
public struct PersonaProfileEditorSheet: View {
    @Bindable var runtime: SubverseRuntime
    let mode: ProfileEditorMode
    @Environment(\.dismiss) private var dismiss

    @State private var displayName: String = ""
    @State private var avatarGlyph: String = "🙂"
    @State private var bio: String = ""
    @State private var fields: [ProfileFieldItem] = []
    @State private var shippingAddress: String = ""
    @State private var avatarUpload: AvatarUpload?
    @State private var clearAvatar: Bool = false
    @State private var selectedPhotoItem: PhotosPickerItem?
    @State private var showVcardImporter: Bool = false
    @State private var errorMessage: String?

    public init(runtime: SubverseRuntime, mode: ProfileEditorMode) {
        self.runtime = runtime
        self.mode = mode
    }

    public var body: some View {
        NavigationStack {
            Form {
                Section {
                    Text(mode == .createNew
                         ? "Creates a new cryptographically isolated identity under your root vault. Only fields toggled Public are published."
                         : "Updates and seals this persona's public profile stream. Only fields toggled Public are shared.")
                        .font(.footnote)
                        .foregroundStyle(.secondary)

                    HStack(spacing: 12) {
                        TextField("Icon", text: $avatarGlyph)
                            .frame(width: 48)
                            .multilineTextAlignment(.center)
                            .textFieldStyle(.roundedBorder)
                        TextField("Display Name", text: $displayName)
                            .textFieldStyle(.roundedBorder)
                    }

                    TextField("Bio (Public)", text: $bio, axis: .vertical)
                        .lineLimit(2...4)

                    let photoLabel = avatarUpload == nil ? "Choose Photo" : "Photo Selected"
                    HStack(spacing: 12) {
                        PhotosPicker(selection: $selectedPhotoItem, matching: .images) {
                            Label(photoLabel, systemImage: "photo")
                        }
                        if mode == .editActive && (runtime.publicIdentity?.avatarBytes != nil || avatarUpload != nil) {
                            Button("Clear Photo", role: .destructive) {
                                avatarUpload = nil
                                clearAvatar = true
                            }
                        }
                        Spacer()
                        Button {
                            showVcardImporter = true
                        } label: {
                            Label("Import vCard", systemImage: "person.crop.rectangle")
                        }
                    }
                }

                Section("Profile Fields (Toggle = Public)") {
                    ForEach($fields, id: \.kind) { $field in
                        HStack {
                            TextField(field.label, text: $field.value)
                            Toggle("Public", isOn: $field.publishPublic)
                                .labelsHidden()
                        }
                    }
                }

                Section("Private Shipping Address (Encrypted Vault Only)") {
                    TextField("Shipping Address", text: $shippingAddress, axis: .vertical)
                        .lineLimit(2...3)
                }

                if let errorMessage {
                    Section {
                        Text(errorMessage)
                            .foregroundStyle(.red)
                            .font(.footnote)
                    }
                }
            }
            .navigationTitle(mode == .createNew ? "New Named Persona" : "Edit Public Profile")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                        .disabled(runtime.isBusy)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save") { save() }
                        .disabled(displayName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || runtime.isBusy)
                }
            }
            .fileImporter(
                isPresented: $showVcardImporter,
                allowedContentTypes: [UTType.vCard, .plainText],
                allowsMultipleSelection: false
            ) { result in
                guard case .success(let urls) = result, let url = urls.first else { return }
                let accessed = url.startAccessingSecurityScopedResource()
                defer { if accessed { url.stopAccessingSecurityScopedResource() } }
                if let text = try? String(contentsOf: url, encoding: .utf8),
                   let draft = runtime.parseVcardForProfile(text) {
                    if !draft.displayName.isEmpty { displayName = draft.displayName }
                    if !draft.bio.isEmpty { bio = draft.bio }
                    if !draft.fields.isEmpty { fields = draft.fields }
                    if !draft.privateShippingAddress.isEmpty { shippingAddress = draft.privateShippingAddress }
                }
            }
            .onChange(of: selectedPhotoItem) { _, newItem in
                guard let newItem else { return }
                Task {
                    if let data = try? await newItem.loadTransferable(type: Data.self),
                       let upload = AvatarImageHelper.makeAvatarUpload(from: data) {
                        avatarUpload = upload
                        clearAvatar = false
                    }
                }
            }
            .onAppear { loadInitialDraft() }
        }
        .frame(minWidth: 380, minHeight: 460)
    }

    private func loadInitialDraft() {
        guard fields.isEmpty else { return }
        if mode == .editActive, let draft = runtime.activePersonaProfileDraft() {
            displayName = draft.displayName
            avatarGlyph = runtime.activePersona?.avatarGlyph ?? "🙂"
            bio = draft.bio
            fields = draft.fields
            shippingAddress = draft.privateShippingAddress
        } else {
            fields = [
                ProfileFieldItem(kind: .phone, label: "Phone", value: "", publishPublic: false),
                ProfileFieldItem(kind: .email, label: "Email", value: "", publishPublic: false),
                ProfileFieldItem(kind: .organization, label: "Organization", value: "", publishPublic: false),
                ProfileFieldItem(kind: .address, label: "Address", value: "", publishPublic: false),
            ]
        }
    }

    private func save() {
        errorMessage = nil
        let cleanName = displayName.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanGlyph = avatarGlyph.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanBio = bio.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanShip = shippingAddress.trimmingCharacters(in: .whitespacesAndNewlines)

        let patch = PersonaProfilePatch(
            displayName: cleanName,
            avatarGlyph: cleanGlyph.isEmpty ? nil : cleanGlyph,
            bio: cleanBio,
            checkedFields: fields,
            avatar: avatarUpload,
            clearAvatar: clearAvatar,
            privateShippingAddress: cleanShip.isEmpty ? nil : cleanShip
        )

        Task {
            let outcome: EvalOutcome?
            if mode == .createNew {
                outcome = await runtime.createNamedPersona(
                    displayName: cleanName,
                    avatarGlyph: cleanGlyph.isEmpty ? nil : cleanGlyph,
                    patch: patch
                )
            } else {
                outcome = await runtime.applyProfilePatch(patch)
            }

            if let outcome, outcome.ok {
                dismiss()
            } else {
                errorMessage = outcome?.errorMessage ?? "Could not save profile"
            }
        }
    }
}

/// Cold 12-word recovery phrase authorization sheet for revoking a lost/compromised paired device
/// (rotating Vault epoch keys) or upgrading a multi-hop chained device directly to Hop-1.
public struct DeviceMnemonicAuthSheet: View {
    public enum Mode {
        case revoke(VaultDeviceInfo)
        case upgradeHop1
    }

    @Bindable var runtime: SubverseRuntime
    public let mode: Mode
    @Environment(\.dismiss) private var dismiss

    @State private var phrase: String = ""
    @State private var passphrase: String = ""
    @State private var reason: String = ""
    @State private var errorMessage: String?
    @State private var isSubmitting: Bool = false

    public init(runtime: SubverseRuntime, mode: Mode) {
        self.runtime = runtime
        self.mode = mode
    }

    private var titleText: String {
        switch mode {
        case .revoke(let dev): return "Revoke \(dev.deviceName)"
        case .upgradeHop1: return "Upgrade to Hop-1"
        }
    }

    public var body: some View {
        NavigationStack {
            Form {
                Section {
                    switch mode {
                    case .revoke(let dev):
                        Text("Enter your 12-word recovery phrase to cryptographically revoke **\(dev.deviceName)** (`\(dev.deviceSlotHex)`) and rotate your Vault epoch keys. Your phrase is used once in memory and never stored on disk.")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    case .upgradeHop1:
                        Text("Enter your 12-word recovery phrase to upgrade this device's delegation certificate directly to Hop-1 under your root identity. Your phrase is used once in memory and never stored on disk.")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    }
                }

                Section("12-Word Recovery Phrase") {
                    TextField("word1 word2 … word12", text: $phrase, axis: .vertical)
                        .lineLimit(2...4)
                        .font(.body.monospaced())
                        #if os(iOS)
                        .textInputAutocapitalization(.never)
                        #endif
                        .autocorrectionDisabled()

                    SecureField("Optional BIP-39 Passphrase", text: $passphrase)
                }

                if case .revoke = mode {
                    Section("Optional Revocation Note") {
                        TextField("Reason (e.g. Lost phone)", text: $reason)
                    }
                }

                if let err = errorMessage {
                    Section {
                        Text(err)
                            .font(.caption)
                            .foregroundStyle(.red)
                    }
                }
            }
            .formStyle(.grouped)
            .navigationTitle(titleText)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(actionButtonLabel) {
                        submit()
                    }
                    .disabled(isSubmitting || phrase.trimmingCharacters(in: .whitespacesAndNewlines).split(whereSeparator: \.isWhitespace).count < 12)
                }
            }
        }
        .frame(minWidth: 420, minHeight: 380)
    }

    private var actionButtonLabel: String {
        switch mode {
        case .revoke: return "Revoke"
        case .upgradeHop1: return "Upgrade"
        }
    }

    private func submit() {
        isSubmitting = true
        errorMessage = nil
        let cleanPhrase = phrase.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanPass = passphrase
        let cleanReason = reason.trimmingCharacters(in: .whitespacesAndNewlines)

        Task {
            let err: String?
            switch mode {
            case .revoke(let dev):
                err = await runtime.revokeDevice(
                    phrase: cleanPhrase,
                    passphrase: cleanPass,
                    targetChildHashB64: dev.childHashB64,
                    reason: cleanReason.isEmpty ? nil : cleanReason
                )
            case .upgradeHop1:
                err = await runtime.upgradeDeviceDelegation(
                    phrase: cleanPhrase,
                    passphrase: cleanPass
                )
            }
            isSubmitting = false
            if let err {
                errorMessage = err
            } else {
                phrase = ""
                passphrase = ""
                dismiss()
            }
        }
    }
}
