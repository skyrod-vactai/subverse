import Foundation
import SwiftUI
@preconcurrency import SubverseCoreFFI

// MARK: - Markdown Link URL Codec (for interactive inline SwiftUI AttributedString links)

public enum MarkdownInlineLinkCodec {
    public static func encode(_ link: MdLink) -> URL? {
        var comps = URLComponents()
        switch link {
        case .subverseCitation(let targetId, let streamId, let itemHandle):
            comps.scheme = "subverse-cite"
            comps.host = "item"
            var items = [URLQueryItem(name: "target", value: targetId)]
            if let streamId, !streamId.isEmpty {
                items.append(URLQueryItem(name: "stream", value: streamId))
            }
            if let itemHandle, !itemHandle.isEmpty {
                items.append(URLQueryItem(name: "handle", value: itemHandle))
            }
            comps.queryItems = items
            return comps.url

        case .internalAnchor(let anchor):
            comps.scheme = "subverse-anchor"
            comps.host = "jump"
            comps.queryItems = [URLQueryItem(name: "id", value: anchor)]
            return comps.url

        case .externalCopyOnly(let url):
            comps.scheme = "subverse-ext"
            comps.host = "copy"
            comps.queryItems = [URLQueryItem(name: "url", value: url)]
            return comps.url
        }
    }

    public static func decode(_ url: URL) -> MdLink? {
        guard let comps = URLComponents(url: url, resolvingAgainstBaseURL: false) else {
            return nil
        }
        let q = Dictionary(
            uniqueKeysWithValues: (comps.queryItems ?? []).compactMap { item -> (String, String)? in
                guard let v = item.value else { return nil }
                return (item.name, v)
            }
        )
        switch comps.scheme {
        case "subverse-cite":
            guard let target = q["target"], !target.isEmpty else { return nil }
            return .subverseCitation(
                targetId: target,
                streamId: q["stream"],
                itemHandle: q["handle"]
            )
        case "subverse-anchor":
            guard let anchor = q["id"] else { return nil }
            return .internalAnchor(anchor: anchor)
        case "subverse-ext":
            guard let extUrl = q["url"] else { return nil }
            return .externalCopyOnly(url: extUrl)
        default:
            return nil
        }
    }

    public static func attributedSpans(_ spans: [MdSpan]) -> AttributedString {
        var result = AttributedString()
        for span in spans {
            var piece = AttributedString(span.text)
            if span.bold && span.italic {
                piece.inlinePresentationIntent = [.stronglyEmphasized, .emphasized]
            } else if span.bold {
                piece.inlinePresentationIntent = .stronglyEmphasized
            } else if span.italic {
                piece.inlinePresentationIntent = .emphasized
            }
            if span.monospace {
                piece.inlinePresentationIntent = (piece.inlinePresentationIntent ?? []).union(.code)
            }
            if span.strikethrough {
                piece.strikethroughStyle = .single
            }
            if let mdLink = span.link, let encoded = encode(mdLink) {
                piece.link = encoded
                piece.underlineStyle = .single
            }
            result.append(piece)
        }
        return result
    }
}

// MARK: - Full Document Reader Sheet (Citations, #anchor jump, ← Back history, Responses & Cited-by)

public struct DocumentReaderEntry: Equatable, Sendable {
    public let targetId: String
    public let itemHandle: String?
    public let tree: UiTree

    public init(targetId: String, itemHandle: String?, tree: UiTree) {
        self.targetId = targetId
        self.itemHandle = itemHandle
        self.tree = tree
    }
}

public struct DocumentReaderSheet: View {
    @Bindable var runtime: SubverseRuntime
    public let initialEntry: DocumentReaderEntry
    public let renderCallbacks: UiRenderCallbacks
    public let onStartRespond: (String, String) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var current: DocumentReaderEntry
    @State private var history: [DocumentReaderEntry] = []
    @State private var relations: ItemRelationsView?
    @State private var isLoadingCitation: Bool = false
    @State private var inlineRespondRequest: RespondRequest?

    public init(
        runtime: SubverseRuntime,
        initialEntry: DocumentReaderEntry,
        renderCallbacks: UiRenderCallbacks,
        onStartRespond: @escaping (String, String) -> Void
    ) {
        self.runtime = runtime
        self.initialEntry = initialEntry
        self.renderCallbacks = renderCallbacks
        self.onStartRespond = onStartRespond
        self._current = State(initialValue: initialEntry)
    }

    public var body: some View {
        let map = Dictionary(uniqueKeysWithValues: current.tree.nodes.map { ($0.id, $0) })
        let rootNode = map[current.tree.root] ?? current.tree.nodes.first

        NavigationStack {
            ScrollViewReader { scrollProxy in
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        if let rootNode {
                            if case .document(
                                let docId,
                                _,
                                let title,
                                let summary,
                                _,
                                let authorName,
                                _,
                                let publishedDisplay,
                                let readingMins,
                                let heroMediaNode,
                                let blocks,
                                let anchors,
                                let rawMarkdown,
                                _
                            ) = rootNode.kind {
                                documentArticleView(
                                    docId: docId,
                                    title: title,
                                    summary: summary,
                                    authorName: authorName,
                                    publishedDisplay: publishedDisplay,
                                    readingMins: readingMins,
                                    heroMediaNode: heroMediaNode,
                                    blocks: blocks,
                                    anchors: anchors,
                                    rawMarkdown: rawMarkdown,
                                    nodeMap: map,
                                    scrollProxy: scrollProxy
                                )
                            } else {
                                // Cited non-document item (e.g. AssociationCard, Image, Message, etc.)
                                Text("Cited Item")
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(.secondary)
                                    .textCase(.uppercase)
                                UiTreeView(tree: current.tree, inStackContext: false, callbacks: renderCallbacks)
                            }
                        } else {
                            Text("Unable to load document.")
                                .foregroundStyle(.secondary)
                        }

                        if let rel = relations {
                            relationsSection(rel)
                        }
                    }
                    .frame(maxWidth: 740, alignment: .leading)
                    .padding(20)
                    .frame(maxWidth: .infinity)
                }
            }
            .navigationTitle(currentTitle(rootNode: rootNode))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItemGroup(placement: .cancellationAction) {
                    if !history.isEmpty {
                        Button {
                            if let prev = history.popLast() {
                                current = prev
                                Task { await reloadRelations() }
                            }
                        } label: {
                            Label("Back", systemImage: "chevron.left")
                        }
                    }
                }
                ToolbarItemGroup(placement: .primaryAction) {
                    if isLoadingCitation {
                        ProgressView()
                            .controlSize(.small)
                    }
                    if let handle = effectiveRespondHandle(rootNode: rootNode) {
                        Button {
                            if inlineRespondRequest?.itemHandle == handle {
                                inlineRespondRequest = nil
                            } else {
                                inlineRespondRequest = RespondRequest(
                                    itemHandle: handle,
                                    targetSummary: currentTitle(rootNode: rootNode)
                                )
                            }
                        } label: {
                            Label("Respond", systemImage: "arrowshape.turn.up.left")
                        }
                    }
                    Button("Done") { dismiss() }
                }
            }
            .safeAreaInset(edge: .bottom) {
                if let req = inlineRespondRequest {
                    InlineRespondBoxView(runtime: runtime, request: req) {
                        inlineRespondRequest = nil
                        Task { await reloadRelations() }
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
                    .background(.ultraThinMaterial)
                }
            }
            .task(id: current.targetId) {
                inlineRespondRequest = nil
                await reloadRelations()
            }
        }
        .frame(minWidth: 520, minHeight: 540)
    }

    @ViewBuilder
    private func documentArticleView(
        docId: String,
        title: String,
        summary: String,
        authorName: String,
        publishedDisplay: String,
        readingMins: UInt32,
        heroMediaNode: UInt32?,
        blocks: [MdBlock],
        anchors: [MdAnchor],
        rawMarkdown: String,
        nodeMap: [UInt32: UiNode],
        scrollProxy: ScrollViewProxy
    ) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            if let heroId = heroMediaNode, let hero = nodeMap[heroId] {
                UiNodeView(node: hero, nodeMap: nodeMap, inStackContext: false, callbacks: renderCallbacks, depth: 0)
            }

            Text(title.isEmpty ? "Document" : title)
                .font(.title.bold())
                .textSelection(.enabled)
                .id("doc-top")

            if !summary.isEmpty {
                Text(summary)
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
            }

            HStack(spacing: 8) {
                if !authorName.isEmpty { Text(authorName) }
                if !publishedDisplay.isEmpty { Text("· \(publishedDisplay)") }
                if readingMins > 0 { Text("· \(readingMins) min read") }
            }
            .font(.caption)
            .foregroundStyle(.secondary)

            Divider()

            if blocks.isEmpty && !rawMarkdown.isEmpty {
                Text(rawMarkdown)
                    .font(.body)
                    .textSelection(.enabled)
            } else {
                ForEach(Array(blocks.enumerated()), id: \.offset) { index, block in
                    MarkdownBlockView(
                        block: block,
                        nodeMap: nodeMap,
                        depth: 0,
                        callbacks: renderCallbacks,
                        onActivateLink: { link in
                            handleMarkdownLink(link, anchors: anchors, scrollProxy: scrollProxy)
                        }
                    )
                    .id("doc-block-\(index)")
                }
            }
        }
    }

    @ViewBuilder
    private func relationsSection(_ rel: ItemRelationsView) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            Divider()
                .padding(.top, 6)

            Label("Responses (\(rel.responses.count))", systemImage: "bubble.right")
                .font(.headline)

            if rel.responses.isEmpty {
                Text("No responses yet — tap Respond to reply with text, voice note, or document.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            } else {
                ForEach(rel.responses, id: \.id) { item in
                    UiTreeView(tree: item.content, inStackContext: false, callbacks: renderCallbacks)
                }
            }

            if !rel.citedBy.isEmpty {
                Divider()
                Label("Cited by (\(rel.citedBy.count))", systemImage: "link")
                    .font(.headline)
                ForEach(rel.citedBy, id: \.id) { item in
                    UiTreeView(tree: item.content, inStackContext: false, callbacks: renderCallbacks)
                }
            }
        }
    }

    private func handleMarkdownLink(_ link: MdLink, anchors: [MdAnchor], scrollProxy: ScrollViewProxy) {
        switch link {
        case .internalAnchor(let rawAnchor):
            let clean = rawAnchor.trimmingCharacters(in: CharacterSet(charactersIn: "#")).lowercased()
            if let match = anchors.first(where: { $0.id.lowercased() == clean }) {
                withAnimation(.easeInOut(duration: 0.25)) {
                    scrollProxy.scrollTo("doc-block-\(match.blockIndex)", anchor: .top)
                }
            } else {
                runtime.showToast("Section #\(clean) not found")
            }

        case .externalCopyOnly(let url):
            renderCallbacks.onCopyText("URL", url)

        case .subverseCitation(let targetId, let streamId, let itemHandle):
            isLoadingCitation = true
            Task {
                defer { isLoadingCitation = false }
                let lookupKey = itemHandle ?? streamId ?? targetId
                if let nextTree = await runtime.resolveCitationTree(
                    targetId: targetId,
                    streamId: streamId,
                    itemHandle: itemHandle
                ) {
                    history.append(current)
                    current = DocumentReaderEntry(
                        targetId: targetId.isEmpty ? lookupKey : targetId,
                        itemHandle: itemHandle,
                        tree: nextTree
                    )
                } else {
                    runtime.bannerError = "Cited item '\(targetId)' is not yet synced locally."
                }
            }
        }
    }

    private func reloadRelations() async {
        let tid = current.targetId
        guard !tid.isEmpty else {
            relations = nil
            return
        }
        relations = await runtime.inspectItemRelationsAsync(targetId: tid)
    }

    private func currentTitle(rootNode: UiNode?) -> String {
        if let rootNode,
           case .document(_, _, let title, _, _, _, _, _, _, _, _, _, _, _) = rootNode.kind,
           !title.isEmpty
        {
            return title
        }
        if let relTitle = relations?.targetTitle, !relTitle.isEmpty {
            return relTitle
        }
        return "Document"
    }

    private func effectiveRespondHandle(rootNode: UiNode?) -> String? {
        if let h = current.itemHandle, !h.isEmpty { return h }
        if let h = rootNode?.itemHandle, !h.isEmpty { return h }
        return nil
    }
}

// MARK: - Markdown Document Composer Sheet

public struct MarkdownDocComposerSheet: View {
    @Bindable var runtime: SubverseRuntime
    public let targetWeave: WeaveSummary?

    @Environment(\.dismiss) private var dismiss
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass

    @State private var title: String = ""
    @State private var summary: String = ""
    @State private var markdownBody: String = ""
    @State private var showPreview: Bool = false
    @State private var previewTree: UiTree?
    @State private var stackSnippets: [(pill: StackPill, snippet: String)] = []
    @State private var errorMessage: String?
    @State private var isSaving: Bool = false

    private static let toolbarSnippets: [(label: String, snippet: String)] = [
        ("# H1", "# "),
        ("## H2", "## "),
        ("**B**", "**bold**"),
        ("*I*", "*italic*"),
        ("`Code`", "`code`"),
        ("> Quote", "> "),
        ("- List", "- "),
        ("--- Rule", "\n---\n")
    ]

    public init(runtime: SubverseRuntime, targetWeave: WeaveSummary?) {
        self.runtime = runtime
        self.targetWeave = targetWeave
    }

    private var canPublishDirectlyToWeave: Bool {
        guard let w = targetWeave else { return false }
        return w.category != .workspace && w.hasLocalInput
    }

    public var body: some View {
        NavigationStack {
            VStack(spacing: 10) {
                if let err = errorMessage {
                    Text(err)
                        .font(.caption)
                        .foregroundStyle(.red)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 14)
                }

                VStack(spacing: 8) {
                    TextField("Document title…", text: $title)
                        .font(.headline)
                        .textFieldStyle(.roundedBorder)
                    TextField("Optional summary / excerpt…", text: $summary)
                        .font(.subheadline)
                        .textFieldStyle(.roundedBorder)
                }
                .padding(.horizontal, 14)
                .padding(.top, 8)

                // Formatting toolbar
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        Text("Format:")
                            .font(.caption2.monospaced())
                            .foregroundStyle(.secondary)
                        ForEach(Self.toolbarSnippets, id: \.label) { item in
                            Button(item.label) {
                                insertSnippet(item.snippet)
                            }
                            .font(.caption.monospaced())
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                        }
                    }
                    .padding(.horizontal, 14)
                }

                // Stack snippet insertion bar (`![Caption](subverse:...)` / `[Title](subverse:...)`)
                if !stackSnippets.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 6) {
                            Text("Insert from Stack:")
                                .font(.caption2.monospaced())
                                .foregroundStyle(.secondary)
                            ForEach(stackSnippets, id: \.pill.index) { entry in
                                Button {
                                    insertSnippet("\n\(entry.snippet)\n")
                                } label: {
                                    Text("+ #\(entry.pill.index) \(entry.pill.typeName): \(entry.pill.summary)")
                                        .font(.caption)
                                        .lineLimit(1)
                                }
                                .buttonStyle(.bordered)
                                .controlSize(.small)
                            }
                        }
                        .padding(.horizontal, 14)
                    }
                }

                Divider()

                editorAndPreviewArea
                    .padding(.horizontal, 14)
                    .padding(.bottom, 10)
            }
            .navigationTitle("New Document")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItemGroup(placement: .primaryAction) {
                    Button {
                        showPreview.toggle()
                        if showPreview {
                            refreshPreview()
                        }
                    } label: {
                        Label(
                            showPreview ? "Hide Preview" : "Preview",
                            systemImage: showPreview ? "rectangle.split.2x1.fill" : "rectangle.split.2x1"
                        )
                    }

                    Button {
                        saveDocument(sendToWeaveId: nil)
                    } label: {
                        Text("Save → Stack")
                    }
                    .disabled(isSaving || markdownBody.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)

                    if canPublishDirectlyToWeave, let weave = targetWeave {
                        Button {
                            saveDocument(sendToWeaveId: weave.weaveId)
                        } label: {
                            Text("Publish")
                                .fontWeight(.semibold)
                        }
                        .buttonStyle(.borderedProminent)
                        .disabled(isSaving || markdownBody.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }
                }
            }
            .task {
                await loadStackSnippets()
                #if os(macOS)
                showPreview = true
                refreshPreview()
                #endif
            }
            .onChange(of: title) { _, _ in
                if showPreview { refreshPreview() }
            }
            .onChange(of: summary) { _, _ in
                if showPreview { refreshPreview() }
            }
            .onChange(of: markdownBody) { _, _ in
                if showPreview { refreshPreview() }
            }
        }
        .frame(minWidth: 680, minHeight: 520)
    }

    @ViewBuilder
    private var editorAndPreviewArea: some View {
        let isCompact = horizontalSizeClass == .compact
        if showPreview && isCompact {
            ScrollView {
                previewContent
                    .padding(10)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(.quaternary.opacity(0.25), in: RoundedRectangle(cornerRadius: 10))
        } else if showPreview {
            HStack(spacing: 12) {
                editorPane
                ScrollView {
                    previewContent
                        .padding(10)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .background(.quaternary.opacity(0.25), in: RoundedRectangle(cornerRadius: 10))
            }
        } else {
            editorPane
        }
    }

    private var editorPane: some View {
        ZStack(alignment: .topLeading) {
            TextEditor(text: $markdownBody)
                .font(.body.monospaced())
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .padding(6)
                .background(.quaternary.opacity(0.2), in: RoundedRectangle(cornerRadius: 10))

            if markdownBody.isEmpty {
                Text("Write Markdown here… Use ![Caption](subverse:<id>) for embeds and [Title](subverse:<id>) for citations.")
                    .font(.callout)
                    .foregroundStyle(.tertiary)
                    .padding(14)
                    .allowsHitTesting(false)
            }
        }
    }

    @ViewBuilder
    private var previewContent: some View {
        if let tree = previewTree {
            let map = Dictionary(uniqueKeysWithValues: tree.nodes.map { ($0.id, $0) })
            if let root = map[tree.root],
               case .document(_, _, let docTitle, let docSummary, _, _, _, _, let mins, _, let blocks, _, let raw, _) = root.kind
            {
                VStack(alignment: .leading, spacing: 10) {
                    if !docTitle.isEmpty {
                        Text(docTitle).font(.title2.bold())
                    }
                    if !docSummary.isEmpty {
                        Text(docSummary).font(.subheadline).foregroundStyle(.secondary)
                    }
                    if mins > 0 {
                        Text("\(mins) min read").font(.caption2).foregroundStyle(.tertiary)
                    }
                    Divider()
                    if blocks.isEmpty && !raw.isEmpty {
                        Text(raw).font(.body)
                    } else {
                        ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in
                            MarkdownBlockView(block: block, nodeMap: map)
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                UiTreeView(tree: tree)
            }
        } else {
            Text("Start typing Markdown to see live preview…")
                .font(.caption)
                .foregroundStyle(.secondary)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private func insertSnippet(_ snippet: String) {
        markdownBody += snippet
    }

    private func loadStackSnippets() async {
        stackSnippets = await runtime.loadStackMarkdownSnippets()
    }

    private func refreshPreview() {
        let t = title
        let s = summary
        let b = markdownBody
        Task {
            previewTree = await runtime.previewMarkdownDraftAsync(title: t, summary: s, markdownBody: b)
        }
    }

    private func saveDocument(sendToWeaveId: String?) {
        isSaving = true
        errorMessage = nil
        let cleanTitle = title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? "Untitled Document"
            : title.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanSummary = summary.trimmingCharacters(in: .whitespacesAndNewlines)
        let bodyText = markdownBody

        Task {
            let err = await runtime.createDocument(
                title: cleanTitle,
                summary: cleanSummary,
                markdownBody: bodyText,
                sendToWeaveId: sendToWeaveId
            )
            isSaving = false
            if let err {
                errorMessage = err
            } else {
                dismiss()
            }
        }
    }
}
