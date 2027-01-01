import SwiftUI
import UniformTypeIdentifiers
@preconcurrency import SubverseCoreFFI

/// Active weave view featuring:
/// - Expandable Contact Provenance header (for peer DMs: provenance, rename, IntroPolicy, Fresh Anon Chat, Unmask)
/// - `WeaveScopeView` breadcrumb bar & `List | Grid | Table` switcher
/// - Personal Workspace full-height Object Browser (`inspectedSlotTree`) OR auto-scrolling Chat Timeline (`UiTreeView`)
/// - Drag-to-conversation drop target (drop any Stack Pill onto the timeline to send it!)
/// - Full `StackWorkbenchDock` (ToS-left strip, Tactile `✎ Edit` mode, drag-and-drop, expandable Object Inspector)
/// - Full `KcatsComposerBar` (`💬 Chat` / `>_ kcats`, `[spec]` Word Palette, live completions, `Tab`/`↑↓`/brackets, History & `?` Help)
public struct WeaveDetailView: View {
    @Bindable var runtime: SubverseRuntime
    let weave: WeaveSummary

    @State private var composerText: String = ""
    @State private var replMode: Bool = false
    @State private var showContactDetails: Bool = false
    @State private var editedLocalName: String = ""
    @State private var editedIntroPolicy: IntroPolicy = .ask

    @State private var inspectedProgram: String?
    @State private var activeDocumentEntry: DocumentReaderEntry?
    @State private var showDocComposerSheet: Bool = false
    @State private var showFileImporter: Bool = false
    @State private var pendingFileSave: PendingFileSave?
    @State private var quickLookItem: QuickLookFileItem?
    @State private var activeRespondRequest: RespondRequest?
    @State private var activeRelationsRequest: RelationsRequest?
    @State private var activeIdentityResolution: IdentityResolutionView?
    @State private var lightboxImage: (title: String, bytes: Data)?
    @State private var pendingAcceptIntro: (inviteId: String, name: String)?
    @State private var showHistorySheet: Bool = false
    @State private var showHelpSheet: Bool = false
    @State private var showNotifyPolicySheet: Bool = false
    @State private var showQrIntroFromHelp: Bool = false
    @State private var isDropTargetedOnTimeline: Bool = false
    @State private var feedPinnedToBottom: Bool = true
    @State private var feedUnreadBelowCount: Int = 0
    @State private var prevFeedContextKey: String?
    @State private var prevItemCount: Int = 0
    @State private var prevLastItemId: String?

    public init(runtime: SubverseRuntime, weave: WeaveSummary) {
        self.runtime = runtime
        self.weave = weave
    }

    private var isWorkspace: Bool { weave.category == .workspace || weave.weaveId == "workspace" }
    private var scope: WeaveScopeView? { runtime.activeWeaveScope }
    private var items: [WeaveItem] { scope?.items ?? runtime.activeWeaveItems }
    private var shouldShowStackDock: Bool {
        isWorkspace || replMode || !runtime.stackPills.isEmpty || runtime.stackEditMode
    }

    public var body: some View {
        VStack(spacing: 0) {
            if let prov = runtime.activeContactProvenance {
                contactHeader(prov)
                Divider()
            }

            if !isWorkspace && weave.isPaused {
                pausedBanner
            }

            if let scope, !scope.breadcrumbs.isEmpty || scope.supportsTable {
                scopeControlBar(scope)
                Divider()
            }

            if let err = runtime.bannerError {
                errorBanner(err)
            }

            if isWorkspace {
                personalWorkspaceCanvas
            } else {
                timelineArea
                    .overlay {
                        if isDropTargetedOnTimeline && weave.hasLocalInput {
                            RoundedRectangle(cornerRadius: 14)
                                .strokeBorder(Color.accentColor, style: StrokeStyle(lineWidth: 2.5, dash: [8, 5]))
                                .background(Color.accentColor.opacity(0.08), in: RoundedRectangle(cornerRadius: 14))
                                .overlay {
                                    Label("Drop Stack Item to Send into \(weave.title)", systemImage: "paperplane.fill")
                                        .font(.callout.weight(.semibold))
                                        .padding(.horizontal, 14)
                                        .padding(.vertical, 8)
                                        .background(.regularMaterial, in: Capsule())
                                }
                                .padding(10)
                        }
                    }
                    .dropDestination(for: String.self) { payloads, _ in
                        guard weave.hasLocalInput,
                              let first = payloads.first,
                              let slotIdx = KcatsDraftScanner.parseDraggedStackSlot(first)
                        else { return false }
                        runtime.sendStackSlotToWeave(slotIdx: slotIdx, weaveId: weave.weaveId)
                        return true
                    } isTargeted: { targeted in
                        isDropTargetedOnTimeline = targeted
                    }
            }

            if shouldShowStackDock {
                Divider()
                StackWorkbenchDock(
                    runtime: runtime,
                    activeWeave: weave,
                    renderCallbacks: renderCallbacks
                )
            }

            Divider()
            KcatsComposerBar(
                runtime: runtime,
                weave: weave,
                replMode: $replMode,
                draft: $composerText,
                onOpenHistory: { showHistorySheet = true },
                onOpenHelp: { showHelpSheet = true },
                onOpenDocComposer: { showDocComposerSheet = true },
                onOpenFileImporter: { showFileImporter = true }
            )
        }
        .navigationTitle(weave.title)
        .toolbar {
            ToolbarItemGroup(placement: .automatic) {
                if KcatsDraftScanner.shouldShowKcatsWordHints(
                    isWorkspace: isWorkspace,
                    hasLocalInput: weave.hasLocalInput,
                    isReplMode: replMode
                ) {
                    Button {
                        showHelpSheet = true
                    } label: {
                        Image(systemName: "questionmark.circle")
                    }
                    .help("kcats REPL Help")
                }

                Menu {
                    Button {
                        showDocComposerSheet = true
                    } label: {
                        Label("New Markdown Document…", systemImage: "doc.richtext")
                    }
                    Button {
                        showFileImporter = true
                    } label: {
                        Label("Attach File…", systemImage: "paperclip")
                    }
                    Divider()
                    Button {
                        showHistorySheet = true
                    } label: {
                        Label("Command History", systemImage: "clock.arrow.circlepath")
                    }
                    Button {
                        showHelpSheet = true
                    } label: {
                        Label("kcats Workbench Help", systemImage: "questionmark.circle")
                    }
                    if let prog = runtime.inspectWeaveProgram(weave.weaveId), !prog.isEmpty {
                        Divider()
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
                            showNotifyPolicySheet = true
                        } label: {
                            Label("Notification Policy…", systemImage: "bell.badge")
                        }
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
        .sheet(isPresented: $showHistorySheet) {
            HistorySheetView(
                runtime: runtime,
                onLoadSource: { src in
                    if !isWorkspace { replMode = true }
                    composerText = src
                    runtime.updateDraftIntelligence(draft: src, weaveId: weave.weaveId)
                },
                onRunSource: { src in
                    runtime.evalSmokeKcats(src, weaveId: weave.weaveId)
                }
            )
        }
        .sheet(isPresented: $showHelpSheet) {
            WorkspaceHelpSheet(
                runtime: runtime,
                onRunExpression: { code in
                    runtime.evalSmokeKcats(code, weaveId: weave.weaveId)
                },
                onLoadExpression: { code in
                    if !isWorkspace { replMode = true }
                    composerText = code
                    runtime.updateDraftIntelligence(draft: code, weaveId: weave.weaveId)
                },
                onOpenQrIntro: { showQrIntroFromHelp = true }
            )
        }
        .sheet(isPresented: $showQrIntroFromHelp) {
            QrIntroSheet(runtime: runtime)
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
            get: { activeDocumentEntry != nil },
            set: { if !$0 { activeDocumentEntry = nil } }
        )) {
            if let entry = activeDocumentEntry {
                DocumentReaderSheet(
                    runtime: runtime,
                    initialEntry: entry,
                    renderCallbacks: renderCallbacks,
                    onStartRespond: { handle, summary in
                        if activeRespondRequest?.itemHandle == handle {
                            activeRespondRequest = nil
                        } else {
                            activeRespondRequest = RespondRequest(itemHandle: handle, targetSummary: summary)
                        }
                    }
                )
            }
        }
        .sheet(isPresented: $showDocComposerSheet) {
            MarkdownDocComposerSheet(runtime: runtime, targetWeave: weave)
        }
        .sheet(isPresented: $showNotifyPolicySheet) {
            WeaveNotifyPolicySheet(runtime: runtime, weave: weave)
        }
        .sheet(item: $activeRelationsRequest) { req in
            ItemRelationsSheetView(
                runtime: runtime,
                request: req,
                renderCallbacks: renderCallbacks,
                onStartRespond: { handle, summary in
                    activeRespondRequest = RespondRequest(itemHandle: handle, targetSummary: summary)
                }
            )
        }
        #if os(iOS)
        .sheet(item: $quickLookItem) { item in
            QuickLookPreviewSheet(item: item)
        }
        #endif
        .fileImporter(
            isPresented: $showFileImporter,
            allowedContentTypes: [.item, .data],
            allowsMultipleSelection: true
        ) { result in
            handleImportedFileResult(result)
        }
        .fileExporter(
            isPresented: Binding(
                get: { pendingFileSave != nil },
                set: { if !$0 { pendingFileSave = nil } }
            ),
            document: pendingFileSave?.document,
            contentType: pendingFileSave?.contentType ?? .data,
            defaultFilename: pendingFileSave?.filename ?? "attachment.bin"
        ) { result in
            pendingFileSave = nil
            switch result {
            case .success(let savedUrl):
                runtime.showToast("Saved '\(savedUrl.lastPathComponent)'")
            case .failure(let err):
                runtime.bannerError = "Failed saving file: \(err.localizedDescription)"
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
        .sheet(isPresented: Binding(
            get: { activeIdentityResolution != nil },
            set: { if !$0 { activeIdentityResolution = nil } }
        )) {
            if let res = activeIdentityResolution {
                IdentityResolutionSheet(view: res)
            }
        }
        .onChange(of: weave.weaveId) { _, _ in
            showContactDetails = false
            replMode = false
            runtime.updateDraftIntelligence(draft: composerText, weaveId: weave.weaveId)
        }
    }

    // MARK: - Personal Workspace Full-Height Object Browser

    private var personalWorkspaceCanvas: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                if let slotIdx = runtime.selectedStackSlot,
                   let tree = runtime.inspectedSlotTree {
                    let pill = runtime.stackPills.first(where: { $0.index == slotIdx })
                    HStack(spacing: 8) {
                        if let pill {
                            TypeIconBadge(typeName: pill.typeName, hue: pill.typeHue, size: 22)
                            Text("Object Browser · Slot #\(slotIdx) (\(pill.typeName))")
                                .font(.subheadline.weight(.semibold))
                        } else {
                            Text("Object Browser · Slot #\(slotIdx)")
                                .font(.subheadline.weight(.semibold))
                        }
                        Spacer()
                        if let pill, pill.isContainer, slotIdx > 0 {
                            Button {
                                runtime.putIntoContainer(valueIdx: 0, containerIdx: slotIdx)
                            } label: {
                                Label("Put ToS (📮)", systemImage: "tray.and.arrow.down")
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                        }
                        Button(role: .destructive) {
                            runtime.dropStackSlot(slotIdx)
                        } label: {
                            Label("Drop", systemImage: "trash")
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    }
                    Divider()
                    UiTreeView(tree: tree, inStackContext: true, callbacks: renderCallbacks)
                } else if !runtime.stackPills.isEmpty {
                    ContentUnavailableView(
                        "Select a Stack Item Below",
                        systemImage: "square.stack.3d.up",
                        description: Text("Tap any pill in the Stack Strip to inspect its full object graph.")
                    )
                    .padding(.top, 36)
                } else {
                    VStack(alignment: .leading, spacing: 12) {
                        Label("Personal Workspace · kcats Object Browser", systemImage: "terminal")
                            .font(.headline)
                        Text("Evaluate any kcats expression or tap a suggested word chip below. Results push onto your Global Stack (ToS = #0 on the left) and render here—carrying across all your conversations.")
                            .font(.subheadline)
                            .foregroundStyle(.secondary)

                        HStack(spacing: 8) {
                            Button("Schemas") {
                                runtime.evalSmokeKcats("schemas graph-query", weaveId: "workspace")
                            }
                            .buttonStyle(.bordered)
                            Button("Contacts") {
                                runtime.evalSmokeKcats("contacts trusted graph-query", weaveId: "workspace")
                            }
                            .buttonStyle(.bordered)
                            Button("Identity") {
                                runtime.evalSmokeKcats("identity graph-query", weaveId: "workspace")
                            }
                            .buttonStyle(.bordered)
                            Button("? Help") {
                                showHelpSheet = true
                            }
                            .buttonStyle(.borderedProminent)
                        }
                    }
                    .padding(18)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(.quaternary.opacity(0.3), in: RoundedRectangle(cornerRadius: 16))
                    .padding(.top, 12)
                }
            }
            .padding(16)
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

            if scope.items.count >= 2 || scope.supportsTable || scope.collectionTree != nil {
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
            activeAudio: runtime.voicePlayer.activePlayback,
            stickyAudioSpeed: runtime.voicePlayer.stickySpeed,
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
                        activeDocumentEntry = DocumentReaderEntry(
                            targetId: docId.isEmpty ? key : docId,
                            itemHandle: handle,
                            tree: tree
                        )
                    } else {
                        runtime.bannerError = "Could not load document"
                    }
                }
            },
            onOpenCitation: { targetId, streamId, itemHandle in
                Task {
                    if let tree = await runtime.resolveCitationTree(
                        targetId: targetId,
                        streamId: streamId,
                        itemHandle: itemHandle
                    ) {
                        activeDocumentEntry = DocumentReaderEntry(
                            targetId: targetId,
                            itemHandle: itemHandle,
                            tree: tree
                        )
                    } else {
                        runtime.bannerError = "Cited item '\(targetId)' is not yet synced locally."
                    }
                }
            },
            onOpenImageLightbox: { title, bytes in
                lightboxImage = (title, bytes)
            },
            onCopyText: { label, text in
                PlatformClipboard.copy(text)
                runtime.showToast("Copied \(label)")
            },
            onToggleAudio: { audioId, handle, durationMs in
                runtime.toggleAudioPlayback(audioId: audioId, itemHandle: handle, durationMs: durationMs)
            },
            onSeekAudio: { audioId, handle, durationMs, fraction in
                runtime.seekAudioPlayback(audioId: audioId, itemHandle: handle, durationMs: durationMs, fraction: fraction)
            },
            onCycleAudioSpeed: {
                runtime.cycleAudioSpeed()
            },
            onOpenFileAttachment: { handle in
                Task {
                    switch await runtime.exportFileForOpen(itemHandle: handle) {
                    case .success(let url):
                        #if os(macOS)
                        if !FileOpenBridge.openOnMac(url) {
                            runtime.bannerError = "Unable to open '\(url.lastPathComponent)'"
                        }
                        #else
                        quickLookItem = QuickLookFileItem(url: url, filename: url.lastPathComponent)
                        #endif
                    case .failure(let err):
                        runtime.bannerError = err.localizedDescription
                    }
                }
            },
            onSaveFileAttachment: { handle in
                Task {
                    switch await runtime.exportFileForSave(itemHandle: handle) {
                    case .success(let saveReq):
                        pendingFileSave = saveReq
                    case .failure(let err):
                        runtime.bannerError = err.localizedDescription
                    }
                }
            },
            onStartRespond: { handle, summary in
                if activeRespondRequest?.itemHandle == handle {
                    activeRespondRequest = nil
                } else {
                    activeRespondRequest = RespondRequest(itemHandle: handle, targetSummary: summary)
                }
            },
            activeRespondHandle: activeRespondRequest?.itemHandle,
            inlineRespondBuilder: { handle, summary in
                AnyView(
                    InlineRespondBoxView(
                        runtime: runtime,
                        request: RespondRequest(itemHandle: handle, targetSummary: summary),
                        onDone: { activeRespondRequest = nil }
                    )
                )
            },
            onInspectRelations: { targetId, handle, summary in
                activeRelationsRequest = RelationsRequest(
                    targetId: targetId,
                    itemHandle: handle,
                    summaryHint: summary
                )
            },
            onInspectIdentity: { signerId in
                Task {
                    if let res = await runtime.explainIdentityResolutionAsync(
                        signerAddress: signerId,
                        weaveId: weave.weaveId
                    ) {
                        activeIdentityResolution = res
                    }
                }
            },
            onQueryMapTiles: { [node = runtime.node] query in
                node?.mapViewportTiles(query: query) ?? []
            },
            onCloseMapViewport: { [node = runtime.node] mapId in
                node?.closeMapViewport(mapId: mapId)
            },
            mapRevision: runtime.mapTileRevision
        )
    }

    private func handleImportedFileResult(_ result: Result<[URL], any Error>) {
        switch result {
        case .failure(let err):
            runtime.bannerError = "File picker failed: \(err.localizedDescription)"
        case .success(let urls):
            let sendTarget: String? = (!isWorkspace && weave.hasLocalInput && !replMode) ? weave.weaveId : nil
            for url in urls {
                let accessed = url.startAccessingSecurityScopedResource()
                defer {
                    if accessed { url.stopAccessingSecurityScopedResource() }
                }
                do {
                    let data = try Data(contentsOf: url)
                    runtime.ingestExternalData(
                        filename: url.lastPathComponent,
                        mimeHint: nil,
                        data: data,
                        sendToWeaveId: sendTarget
                    )
                } catch {
                    runtime.bannerError = "Could not read '\(url.lastPathComponent)': \(error.localizedDescription)"
                }
            }
        }
    }

    private var feedContextKey: String {
        let modeKey = scope.map { String(describing: $0.activeMode) } ?? "none"
        return "\(weave.weaveId)|\(scope?.focusId ?? "")|\(modeKey)"
    }

    private var timelineArea: some View {
        ScrollViewReader { proxy in
            ZStack(alignment: .bottomTrailing) {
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
                                "No Messages Yet",
                                systemImage: "bubble.left.and.bubble.right",
                                description: Text("Send a message below—or drag any item from your Stack into this conversation.")
                            )
                            .padding(.top, 48)
                        } else {
                            ForEach(items, id: \.id) { item in
                                UiTreeView(tree: item.content, callbacks: renderCallbacks)
                                    .id(item.id)
                            }
                        }
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 10)
                }
                .defaultScrollAnchor(.bottom)
                .onScrollGeometryChange(for: Bool.self) { geo in
                    let remaining = max(
                        0,
                        geo.contentSize.height - geo.containerSize.height - geo.contentOffset.y + geo.contentInsets.bottom
                    )
                    return geo.contentSize.height <= geo.containerSize.height + 4 || remaining <= 80
                } action: { _, nearBottom in
                    if nearBottom {
                        feedPinnedToBottom = true
                        feedUnreadBelowCount = 0
                    } else if Date().timeIntervalSince(runtime.lastWeaveSubmitAt) > 2.5 {
                        feedPinnedToBottom = false
                    }
                }
                .onChange(of: feedContextKey) { _, newKey in
                    prevFeedContextKey = newKey
                    prevItemCount = items.count
                    prevLastItemId = items.last?.id
                    feedPinnedToBottom = true
                    feedUnreadBelowCount = 0
                    if let lastId = items.last?.id {
                        proxy.scrollTo(lastId, anchor: .bottom)
                    }
                }
                .onChange(of: items.count) { _, _ in
                    handleFeedItemsUpdate(proxy: proxy)
                }
                .onChange(of: items.last?.id) { _, _ in
                    handleFeedItemsUpdate(proxy: proxy)
                }
                .onChange(of: runtime.weaveSubmitSeq) { _, _ in
                    feedPinnedToBottom = true
                    feedUnreadBelowCount = 0
                    if let lastId = items.last?.id {
                        withAnimation(.easeOut(duration: 0.2)) {
                            proxy.scrollTo(lastId, anchor: .bottom)
                        }
                    }
                }
                .onAppear {
                    prevFeedContextKey = feedContextKey
                    prevItemCount = items.count
                    prevLastItemId = items.last?.id
                    feedPinnedToBottom = true
                    feedUnreadBelowCount = 0
                    if let lastId = items.last?.id {
                        proxy.scrollTo(lastId, anchor: .bottom)
                    }
                }

                if !items.isEmpty && (feedUnreadBelowCount > 0 || !feedPinnedToBottom) {
                    let hasUnread = feedUnreadBelowCount > 0
                    let label = hasUnread
                        ? (feedUnreadBelowCount == 1 ? "↓ 1 new message" : "↓ \(feedUnreadBelowCount) new messages")
                        : "↓ Latest"
                    Button {
                        feedPinnedToBottom = true
                        feedUnreadBelowCount = 0
                        if let lastId = items.last?.id {
                            withAnimation(.easeOut(duration: 0.2)) {
                                proxy.scrollTo(lastId, anchor: .bottom)
                            }
                        }
                    } label: {
                        Text(label)
                            .font(.caption.weight(hasUnread ? .semibold : .medium))
                            .padding(.horizontal, 12)
                            .padding(.vertical, 7)
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(hasUnread ? Color.accentColor : Color.secondary.opacity(0.28))
                    .clipShape(Capsule())
                    .shadow(radius: 3, y: 1)
                    .padding(.trailing, 14)
                    .padding(.bottom, 12)
                }
            }
        }
    }

    private func handleFeedItemsUpdate(proxy: ScrollViewProxy) {
        let curKey = feedContextKey
        let prevCount = prevItemCount
        let prevLast = prevLastItemId
        let switched = prevFeedContextKey != curKey
        prevFeedContextKey = curKey
        prevItemCount = items.count
        prevLastItemId = items.last?.id

        guard let lastId = items.last?.id else {
            feedUnreadBelowCount = 0
            return
        }
        if switched {
            feedPinnedToBottom = true
            feedUnreadBelowCount = 0
            proxy.scrollTo(lastId, anchor: .bottom)
            return
        }
        let hasNew = items.count > prevCount || (lastId != prevLast && items.count >= prevCount)
        guard hasNew else { return }
        let inForce = Date().timeIntervalSince(runtime.lastWeaveSubmitAt) <= 2.5
        if feedPinnedToBottom || inForce {
            feedPinnedToBottom = true
            feedUnreadBelowCount = 0
            if inForce && items.count > prevCount + 1 && prevCount > 0 {
                let firstNewId = items[prevCount].id
                withAnimation(.easeOut(duration: 0.2)) {
                    proxy.scrollTo(firstNewId, anchor: .top)
                }
            } else {
                withAnimation(.easeOut(duration: 0.2)) {
                    proxy.scrollTo(lastId, anchor: .bottom)
                }
            }
        } else {
            feedUnreadBelowCount += max(1, items.count - prevCount)
        }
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
                if runtime.stackPills.first?.typeName.lowercased() == "error" {
                    runtime.dropStackSlot(0)
                }
            } label: {
                Image(systemName: "xmark.circle.fill")
            }
            .buttonStyle(.plain)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 6)
        .background(Color.red.opacity(0.1))
    }
}
