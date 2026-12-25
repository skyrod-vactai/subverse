import SwiftUI
@preconcurrency import SubverseCoreFFI

/// Active weave view featuring:
/// - Expandable Contact Provenance header (for peer DMs: provenance, rename, IntroPolicy, Fresh Anon Chat, Unmask)
/// - `WeaveScopeView` breadcrumb bar & `List | Grid | Table` switcher
/// - Auto-scrolling Chat Timeline rendering every `WeaveItem` via the 23-variant `UiTreeView`
/// - Composer bar (`💬 Chat` / `>_ kcats`) + ToS-left Stack Strip
public struct WeaveDetailView: View {
    @Bindable var runtime: SubverseRuntime
    let weave: WeaveSummary

    @State private var composerText: String = ""
    @State private var replMode: Bool = false
    @State private var showContactDetails: Bool = false
    @State private var editedLocalName: String = ""
    @State private var editedIntroPolicy: IntroPolicy = .ask

    @State private var inspectedProgram: String?
    @State private var activeDocumentTree: UiTree?
    @State private var lightboxImage: (title: String, bytes: Data)?
    @State private var pendingAcceptIntro: (inviteId: String, name: String)?

    public init(runtime: SubverseRuntime, weave: WeaveSummary) {
        self.runtime = runtime
        self.weave = weave
    }

    private var isWorkspace: Bool { weave.category == .workspace }
    private var scope: WeaveScopeView? { runtime.activeWeaveScope }
    private var items: [WeaveItem] { scope?.items ?? runtime.activeWeaveItems }

    public var body: some View {
        VStack(spacing: 0) {
            if let prov = runtime.activeContactProvenance {
                contactHeader(prov)
                Divider()
            }

            if weave.isPaused {
                pausedBanner
            }

            if let scope, !scope.breadcrumbs.isEmpty || scope.supportsTable {
                scopeControlBar(scope)
                Divider()
            }

            if let err = runtime.bannerError {
                errorBanner(err)
            }

            timelineArea

            if !runtime.stackPills.isEmpty && (isWorkspace || replMode || !weave.hasLocalInput) {
                Divider()
                stackStripBar
            }

            if isWorkspace || weave.hasLocalInput || replMode {
                Divider()
                composerBar
            }
        }
        .navigationTitle(weave.title)
        .toolbar {
            ToolbarItem(placement: .automatic) {
                Menu {
                    if let prog = runtime.inspectWeaveProgram(weave.weaveId), !prog.isEmpty {
                        Button {
                            inspectedProgram = prog
                        } label: {
                            Label("Inspect Weave Code", systemImage: "chevron.left.forwardslash.chevron.right")
                        }
                    }
                    if let node = runtime.node {
                        Button {
                            node.pushWeavePipe(weaveId: weave.weaveId)
                            runtime.refreshAll()
                            runtime.showToast("Pushed weave pipe to Stack")
                        } label: {
                            Label("Push Pipe to Stack", systemImage: "tray.and.arrow.down")
                        }
                    }
                    if !isWorkspace {
                        Divider()
                        Button {
                            Task { await runtime.setWeavePaused(weave.weaveId, paused: !weave.isPaused) }
                        } label: {
                            Label(weave.isPaused ? "Resume Weave" : "Pause Weave", systemImage: weave.isPaused ? "play" : "pause")
                        }
                    }
                } label: {
                    Image(systemName: "ellipsis.circle")
                }
            }
        }
        .sheet(isPresented: Binding(
            get: { inspectedProgram != nil },
            set: { if !$0 { inspectedProgram = nil } }
        )) {
            NavigationStack {
                ScrollView {
                    Text(inspectedProgram ?? "")
                        .font(.footnote.monospaced())
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding()
                        .textSelection(.enabled)
                }
                .navigationTitle("\(weave.title) · Code")
                .toolbar {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Done") { inspectedProgram = nil }
                    }
                }
            }
            .frame(minWidth: 420, minHeight: 340)
        }
        .sheet(isPresented: Binding(
            get: { activeDocumentTree != nil },
            set: { if !$0 { activeDocumentTree = nil } }
        )) {
            if let tree = activeDocumentTree {
                BasicDocumentReaderSheet(tree: tree) { url in
                    PlatformClipboard.copy(url)
                    runtime.showToast("Copied URL")
                }
            }
        }
        .sheet(isPresented: Binding(
            get: { lightboxImage != nil },
            set: { if !$0 { lightboxImage = nil } }
        )) {
            if let img = lightboxImage {
                ImageLightboxSheet(title: img.title, imageBytes: img.bytes)
            }
        }
        .sheet(isPresented: Binding(
            get: { pendingAcceptIntro != nil },
            set: { if !$0 { pendingAcceptIntro = nil } }
        )) {
            if let intro = pendingAcceptIntro {
                AcceptIntroSheet(runtime: runtime, inviteId: intro.inviteId, suggestedName: intro.name)
            }
        }
        .onChange(of: weave.weaveId) { _, _ in
            showContactDetails = false
            replMode = false
        }
    }

    // MARK: - Expandable Contact Provenance Header

    private func contactHeader(_ prov: ContactProvenance) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Button {
                withAnimation(.easeInOut(duration: 0.2)) {
                    showContactDetails.toggle()
                    if showContactDetails {
                        editedLocalName = prov.localName.isEmpty ? prov.displayName : prov.localName
                        editedIntroPolicy = prov.introPolicy
                    }
                }
            } label: {
                HStack(spacing: 10) {
                    VisualHashAvatar(rootId: prov.address, size: 30)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(prov.localName.isEmpty ? prov.displayName : prov.localName)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(.primary)
                        Text(provenanceSubtitle(prov))
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    if let pStatus = runtime.activeWeavePersonaStatus, let owner = pStatus.owner {
                        Text(owner.isAnonymous ? "🕶️ Anon" : owner.displayName)
                            .font(.caption2.weight(.medium))
                            .padding(.horizontal, 7)
                            .padding(.vertical, 3)
                            .background(.quaternary.opacity(0.6), in: Capsule())
                    }
                    Image(systemName: showContactDetails ? "chevron.up" : "chevron.down")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if showContactDetails {
                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 8) {
                        TextField("Local Contact Name", text: $editedLocalName)
                            .textFieldStyle(.roundedBorder)
                        Button("Save") {
                            Task {
                                await runtime.updateContactTrust(
                                    peerAddress: prov.address,
                                    localName: editedLocalName,
                                    introPolicy: editedIntroPolicy
                                )
                            }
                        }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                    }

                    VStack(alignment: .leading, spacing: 4) {
                        Text("Allow \(prov.displayName) to introduce others:")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                        IntroPolicyPicker(policy: $editedIntroPolicy)
                            .onChange(of: editedIntroPolicy) { _, newPolicy in
                                let nameToKeep = editedLocalName.isEmpty ? (prov.localName.isEmpty ? prov.displayName : prov.localName) : editedLocalName
                                Task {
                                    await runtime.updateContactTrust(
                                        peerAddress: prov.address,
                                        localName: nameToKeep,
                                        introPolicy: newPolicy
                                    )
                                }
                            }
                    }

                    HStack(spacing: 10) {
                        Button {
                            Task { await runtime.startFreshAnonChat(existingPeerWeaveId: weave.weaveId) }
                        } label: {
                            Label("Fresh Anon Chat", systemImage: "eye.slash")
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)

                        if let namedPersona = runtime.personas.first(where: { !$0.isAnonymous }),
                           runtime.activeWeavePersonaStatus?.owner?.isAnonymous == true {
                            Button {
                                Task {
                                    await runtime.linkPersonaInWeave(
                                        weaveId: weave.weaveId,
                                        targetRootAddress: namedPersona.rootAddress
                                    )
                                }
                            } label: {
                                Label("Unmask as \(namedPersona.displayName)", systemImage: "person.badge.shield.checkmark")
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                        }
                    }
                }
                .padding(.top, 4)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .background(.bar)
    }

    private func provenanceSubtitle(_ prov: ContactProvenance) -> String {
        if let byName = prov.introducedByName, !byName.isEmpty {
            return "Introduced by \(byName) · Hop \(prov.hopDepth)"
        }
        if prov.isSelfIntroduced {
            return "Connected directly (\(prov.method))"
        }
        return "Trust hop \(prov.hopDepth) · \(prov.method)"
    }

    // MARK: - Scope Breadcrumbs & Mode Bar

    private func scopeControlBar(_ scope: WeaveScopeView) -> some View {
        HStack(spacing: 8) {
            if !scope.breadcrumbs.isEmpty {
                Button {
                    _ = runtime.popWeaveFocus(weaveId: weave.weaveId)
                } label: {
                    Image(systemName: "chevron.left")
                }
                .buttonStyle(.bordered)
                .controlSize(.small)

                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 4) {
                        Button("Root") {
                            runtime.setWeaveFocus(weaveId: weave.weaveId, focusId: nil)
                        }
                        .buttonStyle(.plain)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(.tint)

                        ForEach(scope.breadcrumbs, id: \.itemId) { crumb in
                            Image(systemName: "chevron.right")
                                .font(.caption2)
                                .foregroundStyle(.tertiary)
                            Button(crumb.title) {
                                runtime.setWeaveFocus(weaveId: weave.weaveId, focusId: crumb.itemId)
                            }
                            .buttonStyle(.plain)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(crumb.itemId == scope.focusId ? Color.primary : Color.accentColor)
                        }
                    }
                }
            }

            Spacer(minLength: 4)

            if scope.supportsTable || scope.collectionTree != nil {
                Picker("Mode", selection: Binding(
                    get: { scope.activeMode },
                    set: { runtime.setWeaveScopeMode(weaveId: weave.weaveId, mode: $0) }
                )) {
                    Image(systemName: "list.bullet").tag(CollectionMode.list)
                    Image(systemName: "square.grid.2x2").tag(CollectionMode.grid)
                    if scope.supportsTable {
                        Image(systemName: "tablecells").tag(CollectionMode.table)
                    }
                }
                .pickerStyle(.segmented)
                .frame(maxWidth: scope.supportsTable ? 140 : 96)
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 6)
        .background(.bar)
    }

    // MARK: - Timeline

    private var renderCallbacks: UiRenderCallbacks {
        UiRenderCallbacks(
            onPushHandle: { handle in
                runtime.tapItemHandle(handle)
            },
            onFocusScope: { targetId in
                runtime.setWeaveFocus(weaveId: weave.weaveId, focusId: targetId)
            },
            onRunProgram: { code in
                runtime.evalSmokeKcats(code, weaveId: weave.weaveId)
            },
            onDrillKcats: { code in
                runtime.evalSmokeKcats(code, weaveId: weave.weaveId)
            },
            onPayInvoice: { invoiceId in
                runtime.payInvoice(weaveId: weave.weaveId, invoiceId: invoiceId)
            },
            onAcceptIntro: { inviteId, name in
                pendingAcceptIntro = (inviteId, name)
            },
            onIgnoreIntro: { inviteId in
                Task { _ = await runtime.ignoreIntroduction(inviteId: inviteId) }
            },
            onOpenWeave: { wid in
                runtime.selectWeave(wid)
            },
            onOpenDocument: { docId, handle in
                let key = handle ?? docId
                Task {
                    if let tree = await runtime.ensureDocumentSynced(key) {
                        activeDocumentTree = tree
                    } else {
                        runtime.bannerError = "Could not load document"
                    }
                }
            },
            onOpenImageLightbox: { title, bytes in
                lightboxImage = (title, bytes)
            },
            onCopyText: { text, label in
                PlatformClipboard.copy(text)
                runtime.showToast("Copied \(label)")
            }
        )
    }

    private var timelineArea: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 10) {
                    if let headerItem = scope?.focusedHeader {
                        UiTreeView(tree: headerItem.content, callbacks: renderCallbacks)
                            .padding(.bottom, 4)
                        Divider()
                    }

                    if let colTree = scope?.collectionTree, scope?.activeMode != .list {
                        UiTreeView(tree: colTree, callbacks: renderCallbacks)
                    } else if items.isEmpty {
                        ContentUnavailableView(
                            isWorkspace ? "Personal Workspace" : "No Messages Yet",
                            systemImage: isWorkspace ? "terminal" : "bubble.left.and.bubble.right",
                            description: Text(isWorkspace
                                ? "Evaluate kcats expressions below to query your local graph and inspect objects."
                                : "Send a message below to start the conversation.")
                        )
                        .padding(.top, 48)
                    } else {
                        ForEach(items, id: \.id) { item in
                            UiTreeView(tree: item.content, callbacks: renderCallbacks)
                                .id(item.id)
                        }
                    }
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 12)
            }
            .onChange(of: items.last?.id) { _, lastId in
                if let lastId, !isWorkspace {
                    withAnimation(.easeOut(duration: 0.2)) {
                        proxy.scrollTo(lastId, anchor: .bottom)
                    }
                }
            }
            .onAppear {
                if let lastId = items.last?.id, !isWorkspace {
                    proxy.scrollTo(lastId, anchor: .bottom)
                }
            }
        }
    }

    // MARK: - Stack Strip & Composer

    private var stackStripBar: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(runtime.stackPills, id: \.index) { pill in
                    HStack(spacing: 5) {
                        Circle()
                            .fill(Color(hue: Double(pill.typeHue) / 360.0, saturation: 0.65, brightness: 0.72))
                            .frame(width: 8, height: 8)
                        Text("\(pill.typeName): \(pill.summary)")
                            .font(.caption.monospaced())
                            .lineLimit(1)
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 5)
                    .background(.quaternary.opacity(0.55), in: Capsule())
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
        }
        .background(.bar)
    }

    private var composerBar: some View {
        HStack(spacing: 8) {
            if !isWorkspace && weave.hasLocalInput {
                Button {
                    replMode.toggle()
                } label: {
                    Image(systemName: replMode ? "terminal.fill" : "bubble.left.fill")
                }
                .buttonStyle(.bordered)
                .help(replMode ? "Switch to Chat" : "Switch to kcats REPL")
            }

            TextField(
                (isWorkspace || replMode) ? "kcats expression…" : "Message \(weave.title)…",
                text: $composerText,
                axis: .vertical
            )
            .font((isWorkspace || replMode) ? .body.monospaced() : .body)
            .textFieldStyle(.roundedBorder)
            .lineLimit(1...5)
            .onSubmit { submitComposer() }

            Button {
                submitComposer()
            } label: {
                Image(systemName: (isWorkspace || replMode) ? "play.fill" : "arrow.up.circle.fill")
                    .font(.title3)
            }
            .buttonStyle(.borderless)
            .disabled(composerText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .background(.bar)
    }

    private var pausedBanner: some View {
        HStack {
            Label("This weave is paused.", systemImage: "pause.circle.fill")
                .font(.footnote.weight(.medium))
            Spacer()
            Button("Resume") {
                Task { await runtime.setWeavePaused(weave.weaveId, paused: false) }
            }
            .buttonStyle(.borderedProminent)
            .controlSize(.small)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .background(Color.orange.opacity(0.14))
    }

    private func errorBanner(_ err: String) -> some View {
        HStack {
            Text(err)
                .font(.caption)
                .foregroundStyle(.red)
                .textSelection(.enabled)
            Spacer()
            Button {
                runtime.bannerError = nil
            } label: {
                Image(systemName: "xmark.circle.fill")
            }
            .buttonStyle(.plain)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 6)
        .background(Color.red.opacity(0.1))
    }

    private func submitComposer() {
        let text = composerText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        composerText = ""
        if isWorkspace || replMode {
            runtime.evalSmokeKcats(text, weaveId: weave.weaveId)
        } else {
            runtime.sendTextToSelectedWeave(text)
        }
    }
}
