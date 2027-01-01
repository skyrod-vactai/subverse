import SwiftUI
@preconcurrency import SubverseCoreFFI

/// Callbacks passed down a `UiTree` so any leaf or card can interact with `SubverseRuntime`.
public struct UiRenderCallbacks: Sendable {
    public var activeAudio: ActiveVoicePlayback?
    public var stickyAudioSpeed: Float
    public var onPushHandle: @MainActor @Sendable (String) -> Void
    public var onFocusScope: @MainActor @Sendable (String) -> Void
    public var onRunProgram: @MainActor @Sendable (String) -> Void
    public var onDrillKcats: @MainActor @Sendable (String) -> Void
    public var onPayInvoice: @MainActor @Sendable (String) -> Void
    public var onAcceptIntro: @MainActor @Sendable (String, String) -> Void
    public var onIgnoreIntro: @MainActor @Sendable (String) -> Void
    public var onOpenWeave: @MainActor @Sendable (String) -> Void
    public var onOpenDocument: @MainActor @Sendable (String, String?) -> Void
    public var onOpenCitation: @MainActor @Sendable (String, String?, String?) -> Void
    public var onOpenImageLightbox: @MainActor @Sendable (String, Data) -> Void
    public var onCopyText: @MainActor @Sendable (String, String) -> Void
    public var onToggleAudio: @MainActor @Sendable (String, String?, UInt64) -> Void
    public var onSeekAudio: @MainActor @Sendable (String, String?, UInt64, Double) -> Void
    public var onCycleAudioSpeed: @MainActor @Sendable () -> Void
    public var onOpenFileAttachment: @MainActor @Sendable (String) -> Void
    public var onSaveFileAttachment: @MainActor @Sendable (String) -> Void
    public var onStartRespond: @MainActor @Sendable (String, String) -> Void
    public var activeRespondHandle: String?
    public var inlineRespondBuilder: (@MainActor @Sendable (String, String) -> AnyView)?
    public var onInspectRelations: @MainActor @Sendable (String, String?, String) -> Void
    public var onInspectIdentity: @MainActor @Sendable (String) -> Void
    public var onQueryMapTiles: (@Sendable (MapViewportQuery) -> [MapRenderedTile])?
    public var onCloseMapViewport: (@Sendable (String) -> Void)?
    public var mapRevision: UInt64

    public init(
        activeAudio: ActiveVoicePlayback? = nil,
        stickyAudioSpeed: Float = 1.0,
        onPushHandle: @escaping @MainActor @Sendable (String) -> Void = { _ in },
        onFocusScope: @escaping @MainActor @Sendable (String) -> Void = { _ in },
        onRunProgram: @escaping @MainActor @Sendable (String) -> Void = { _ in },
        onDrillKcats: @escaping @MainActor @Sendable (String) -> Void = { _ in },
        onPayInvoice: @escaping @MainActor @Sendable (String) -> Void = { _ in },
        onAcceptIntro: @escaping @MainActor @Sendable (String, String) -> Void = { _, _ in },
        onIgnoreIntro: @escaping @MainActor @Sendable (String) -> Void = { _ in },
        onOpenWeave: @escaping @MainActor @Sendable (String) -> Void = { _ in },
        onOpenDocument: @escaping @MainActor @Sendable (String, String?) -> Void = { _, _ in },
        onOpenCitation: @escaping @MainActor @Sendable (String, String?, String?) -> Void = { _, _, _ in },
        onOpenImageLightbox: @escaping @MainActor @Sendable (String, Data) -> Void = { _, _ in },
        onCopyText: @escaping @MainActor @Sendable (String, String) -> Void = { _, _ in },
        onToggleAudio: @escaping @MainActor @Sendable (String, String?, UInt64) -> Void = { _, _, _ in },
        onSeekAudio: @escaping @MainActor @Sendable (String, String?, UInt64, Double) -> Void = { _, _, _, _ in },
        onCycleAudioSpeed: @escaping @MainActor @Sendable () -> Void = {},
        onOpenFileAttachment: @escaping @MainActor @Sendable (String) -> Void = { _ in },
        onSaveFileAttachment: @escaping @MainActor @Sendable (String) -> Void = { _ in },
        onStartRespond: @escaping @MainActor @Sendable (String, String) -> Void = { _, _ in },
        activeRespondHandle: String? = nil,
        inlineRespondBuilder: (@MainActor @Sendable (String, String) -> AnyView)? = nil,
        onInspectRelations: @escaping @MainActor @Sendable (String, String?, String) -> Void = { _, _, _ in },
        onInspectIdentity: @escaping @MainActor @Sendable (String) -> Void = { _ in },
        onQueryMapTiles: (@Sendable (MapViewportQuery) -> [MapRenderedTile])? = nil,
        onCloseMapViewport: (@Sendable (String) -> Void)? = nil,
        mapRevision: UInt64 = 0
    ) {
        self.activeAudio = activeAudio
        self.stickyAudioSpeed = stickyAudioSpeed
        self.onPushHandle = onPushHandle
        self.onFocusScope = onFocusScope
        self.onRunProgram = onRunProgram
        self.onDrillKcats = onDrillKcats
        self.onPayInvoice = onPayInvoice
        self.onAcceptIntro = onAcceptIntro
        self.onIgnoreIntro = onIgnoreIntro
        self.onOpenWeave = onOpenWeave
        self.onOpenDocument = onOpenDocument
        self.onOpenCitation = onOpenCitation
        self.onOpenImageLightbox = onOpenImageLightbox
        self.onCopyText = onCopyText
        self.onToggleAudio = onToggleAudio
        self.onSeekAudio = onSeekAudio
        self.onCycleAudioSpeed = onCycleAudioSpeed
        self.onOpenFileAttachment = onOpenFileAttachment
        self.onSaveFileAttachment = onSaveFileAttachment
        self.onStartRespond = onStartRespond
        self.activeRespondHandle = activeRespondHandle
        self.inlineRespondBuilder = inlineRespondBuilder
        self.onInspectRelations = onInspectRelations
        self.onInspectIdentity = onInspectIdentity
        self.onQueryMapTiles = onQueryMapTiles
        self.onCloseMapViewport = onCloseMapViewport
        self.mapRevision = mapRevision
    }
}

/// Entry point for rendering an arena-backed `subverse_core::UiTree`.
public struct UiTreeView: View {
    public let tree: UiTree
    public let inStackContext: Bool
    public let callbacks: UiRenderCallbacks

    public init(tree: UiTree, inStackContext: Bool = false, callbacks: UiRenderCallbacks = .init()) {
        self.tree = tree
        self.inStackContext = inStackContext
        self.callbacks = callbacks
    }

    public var body: some View {
        let map = Dictionary(uniqueKeysWithValues: tree.nodes.map { ($0.id, $0) })
        if let rootNode = map[tree.root] ?? tree.nodes.first {
            UiNodeView(
                node: rootNode,
                nodeMap: map,
                inStackContext: inStackContext,
                callbacks: callbacks,
                depth: 0
            )
        }
    }
}

/// Recursive SwiftUI renderer covering all 24 `UiKind` variants from `subverse_core/src/ui_model.rs`.
public struct UiNodeView: View {
    public let node: UiNode
    public let nodeMap: [UInt32: UiNode]
    public let inStackContext: Bool
    public let callbacks: UiRenderCallbacks
    public let depth: Int

    public init(
        node: UiNode,
        nodeMap: [UInt32: UiNode],
        inStackContext: Bool = false,
        callbacks: UiRenderCallbacks = .init(),
        depth: Int = 0
    ) {
        self.node = node
        self.nodeMap = nodeMap
        self.inStackContext = inStackContext
        self.callbacks = callbacks
        self.depth = depth
    }

    public var body: some View {
        if depth > 14 {
            Text("…")
                .font(.caption)
                .foregroundStyle(.secondary)
        } else {
            VStack(alignment: .leading, spacing: 6) {
                if let ref = node.respondsTo {
                    respondsToChip(ref)
                }

                kindBody

                if let rollup = node.scopeRollup {
                    scopeRollupBanner(rollup)
                }
            }
        }
    }

    @ViewBuilder
    private var kindBody: some View {
        switch node.kind {
        case .text(let value, let monospace):
            HStack(alignment: .top, spacing: 6) {
                Text(value)
                    .font(monospace ? .callout.monospaced() : .body)
                    .textSelection(.enabled)
                if depth == 0, let handle = node.itemHandle {
                    Spacer(minLength: 4)
                    plusStackButton(handle: handle)
                }
            }

        case .markdown(let blocks, let rawMarkdown):
            HStack(alignment: .top, spacing: 6) {
                VStack(alignment: .leading, spacing: 8) {
                    if blocks.isEmpty && !rawMarkdown.isEmpty {
                        Text(rawMarkdown)
                            .font(.body)
                            .textSelection(.enabled)
                    } else {
                        ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in
                            MarkdownBlockView(
                                block: block,
                                nodeMap: nodeMap,
                                depth: depth,
                                callbacks: callbacks
                            )
                        }
                    }
                }
                if depth == 0, let handle = node.itemHandle {
                    Spacer(minLength: 4)
                    plusStackButton(handle: handle)
                }
            }

        case .number(let value):
            HStack(spacing: 6) {
                Text(value)
                    .font(.body.monospacedDigit().weight(.medium))
                    .textSelection(.enabled)
                if depth == 0, let handle = node.itemHandle {
                    Spacer(minLength: 4)
                    plusStackButton(handle: handle)
                }
            }

        case .bool(let value):
            HStack(spacing: 6) {
                Label(value ? "true" : "false", systemImage: value ? "checkmark.circle.fill" : "circle")
                    .font(.callout.monospaced())
                    .foregroundStyle(value ? .green : .secondary)
                if depth == 0, let handle = node.itemHandle {
                    Spacer(minLength: 4)
                    plusStackButton(handle: handle)
                }
            }

        case .money(let amountDisplay, let currency, let sats):
            HStack(spacing: 6) {
                Text(amountDisplay)
                    .font(.headline.monospacedDigit())
                if !currency.isEmpty && !amountDisplay.contains(currency) {
                    Text(currency)
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                }
                if let sats {
                    Text("(\(sats) sats)")
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(.secondary)
                }
            }
            .textSelection(.enabled)

        case .timestamp(_, let display):
            Text(display)
                .font(.caption.monospacedDigit())
                .foregroundStyle(.secondary)
                .textSelection(.enabled)

        case .image(_, let alt, let sizeBytes, let author, let reshareAllowed, let previewBytes):
            imageCard(alt: alt, sizeBytes: sizeBytes, author: author, reshareAllowed: reshareAllowed, previewBytes: previewBytes)

        case .audio(let audioId, _, let title, let durationMs, let waveform, _, let author, _, let blobReady):
            audioPreviewCard(
                audioId: audioId,
                title: title,
                durationMs: durationMs,
                waveform: waveform,
                author: author,
                blobReady: blobReady
            )

        case .video(_, let title, let durationSecs):
            HStack(spacing: 8) {
                Image(systemName: "film")
                    .foregroundStyle(.tint)
                let dur = durationSecs.map { String(format: " · %02d:%02d", $0 / 60, $0 % 60) } ?? ""
                Text("\(title.isEmpty ? "Video" : title)\(dur)")
                    .font(.callout)
                    .textSelection(.enabled)
                Spacer(minLength: 4)
                if let handle = node.itemHandle {
                    plusStackButton(handle: handle)
                }
            }
            .padding(10)
            .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 12))

        case .fileAttachment(_, let filename, let mimeType, _, let byteSize, _, _, _, let blobReady, _, let openBlocked):
            fileAttachmentCard(filename: filename, mimeType: mimeType, byteSize: byteSize, blobReady: blobReady, openBlocked: openBlocked)

        case .location(_, _, let address):
            HStack(spacing: 8) {
                Image(systemName: "mappin.and.ellipse")
                    .foregroundStyle(.tint)
                Text(address)
                    .font(.callout)
                    .textSelection(.enabled)
                Spacer(minLength: 4)
                if let handle = node.itemHandle {
                    plusStackButton(handle: handle)
                }
            }
            .padding(10)
            .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 12))

        case .document(let docId, _, let title, let summary, _, let authorName, _, let publishedAtDisplay, let readingTimeMins, let heroMediaNode, _, _, _, _):
            documentCard(
                docId: docId,
                title: title,
                summary: summary,
                authorName: authorName,
                publishedAtDisplay: publishedAtDisplay,
                readingTimeMins: readingTimeMins,
                heroMediaNode: heroMediaNode
            )

        case .invoice(let invoiceId, _, let fiatDisplay, let sats, let memo, let shippingAddress, let paid):
            invoiceCard(invoiceId: invoiceId, fiatDisplay: fiatDisplay, sats: sats, memo: memo, shippingAddress: shippingAddress, paid: paid)

        case .introInvite(let inviteId, _, let introducerName, let subjectAddress, let subjectDisplayName, let note, let isOwn, let subjectWeaveId, let status):
            introInviteCard(
                inviteId: inviteId,
                introducerName: introducerName,
                subjectAddress: subjectAddress,
                subjectDisplayName: subjectDisplayName,
                note: note,
                isOwn: isOwn,
                subjectWeaveId: subjectWeaveId,
                status: status
            )

        case .streamView(_, let title, let totalBytes, let substreams, let truncatedCount):
            streamCard(title: title, totalBytes: totalBytes, substreams: substreams, truncatedCount: truncatedCount)

        case .pipeView(let label, let direction, let hint):
            HStack(spacing: 8) {
                Image(systemName: direction.lowercased().contains("in") ? "tray.and.arrow.down" : "tray.and.arrow.up")
                    .foregroundStyle(.tint)
                VStack(alignment: .leading, spacing: 2) {
                    Text(label)
                        .font(.callout.weight(.medium))
                    if !hint.isEmpty {
                        Text(hint)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                Spacer(minLength: 4)
                if let handle = node.itemHandle {
                    plusStackButton(handle: handle)
                }
            }
            .padding(10)
            .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 12))

        case .program(let code):
            VStack(alignment: .leading, spacing: 8) {
                HStack {
                    Label("kcats Program", systemImage: "terminal")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                    Spacer()
                    Button {
                        callbacks.onRunProgram(code)
                    } label: {
                        Label("Run", systemImage: "play.fill")
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.mini)
                    if let handle = node.itemHandle {
                        plusStackButton(handle: handle)
                    }
                }
                Text(code)
                    .font(.caption.monospaced())
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(8)
                    .background(.background.opacity(0.65), in: RoundedRectangle(cornerRadius: 8))
            }
            .padding(10)
            .background(.quaternary.opacity(0.4), in: RoundedRectangle(cornerRadius: 12))

        case .message(let authorId, let authorName, let isOwn, _, let sentAtDisplay, let contentNode, let signerId, let signerLabel):
            messageBubble(
                authorId: authorId,
                authorName: authorName,
                isOwn: isOwn,
                sentAtDisplay: sentAtDisplay,
                contentNode: contentNode,
                signerId: signerId,
                signerLabel: signerLabel
            )

        case .associationCard(let typeLabel, let title, let metricNode, let mediaNode, let description, let fields):
            associationCard(
                typeLabel: typeLabel,
                title: title,
                metricNode: metricNode,
                mediaNode: mediaNode,
                description: description,
                fields: fields
            )

        case .collectionView(let defaultMode, let supportsTable, let tableColumns, let items, let isSet, let truncatedCount):
            CollectionUiView(
                defaultMode: defaultMode,
                supportsTable: supportsTable,
                tableColumns: tableColumns,
                itemIds: items,
                isSet: isSet,
                truncatedCount: truncatedCount,
                nodeMap: nodeMap,
                inStackContext: inStackContext,
                callbacks: callbacks,
                depth: depth + 1
            )

        case .drilldownRef(let typeName, let typeHue, let summary, let drillKcats):
            HStack(spacing: 8) {
                Circle()
                    .fill(Color(hue: Double(typeHue) / 360.0, saturation: 0.65, brightness: 0.72))
                    .frame(width: 9, height: 9)
                Text("\(typeName): \(summary)")
                    .font(.caption.monospaced())
                    .lineLimit(2)
                    .textSelection(.enabled)
                Spacer(minLength: 4)
                if let drill = drillKcats, !drill.isEmpty {
                    Button {
                        callbacks.onDrillKcats(drill)
                    } label: {
                        Image(systemName: "arrow.up.right.square")
                    }
                    .buttonStyle(.borderless)
                }
                if let handle = node.itemHandle {
                    plusStackButton(handle: handle)
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 7)
            .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 10))

        case .keyValueCard(let typeLabel, let typeHue, let subtitle, let isError, let rows, let truncatedCount):
            keyValueCard(
                typeLabel: typeLabel,
                typeHue: typeHue,
                subtitle: subtitle,
                isError: isError,
                rows: rows,
                truncatedCount: truncatedCount
            )

        case .bytesView(let byteLen, let preview):
            HStack(spacing: 8) {
                Image(systemName: "shippingbox")
                    .foregroundStyle(.secondary)
                VStack(alignment: .leading, spacing: 2) {
                    Text(ByteCountFormatter.string(fromByteCount: Int64(byteLen), countStyle: .file))
                        .font(.caption.weight(.semibold))
                    if !preview.isEmpty {
                        Text(preview)
                            .font(.caption2.monospaced())
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                            .textSelection(.enabled)
                    }
                }
                Spacer(minLength: 4)
                if let handle = node.itemHandle {
                    plusStackButton(handle: handle)
                }
            }
            .padding(10)
            .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 10))

        case .progressBar(let label, let value, let detail, let tone):
            VStack(alignment: .leading, spacing: 4) {
                HStack {
                    Text(label)
                        .font(.caption.weight(.semibold))
                    Spacer()
                    if !detail.isEmpty {
                        Text(detail)
                            .font(.caption2.monospacedDigit())
                            .foregroundStyle(.secondary)
                    }
                }
                ProgressView(value: min(max(value, 0.0), 1.0))
                    .tint(toneColor(tone))
            }
            .padding(10)
            .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 10))

        case .map(
            let mapId,
            let title,
            let initialCenterLat,
            let initialCenterLon,
            let initialZoom,
            let tilePublisher,
            let tileRootStreamId,
            let markers,
            let tracks
        ):
            MapCardView(
                mapId: mapId,
                title: title,
                initialCenterLat: initialCenterLat,
                initialCenterLon: initialCenterLon,
                initialZoom: initialZoom,
                tilePublisher: tilePublisher,
                tileRootStreamId: tileRootStreamId,
                markers: markers,
                tracks: tracks,
                itemHandle: node.itemHandle,
                onStack: node.onStack,
                isEmbedded: depth > 0,
                nodeMap: nodeMap,
                callbacks: callbacks
            )
        }
    }

    // MARK: - Message Bubble

    private func messageBubble(
        authorId: String,
        authorName: String,
        isOwn: Bool,
        sentAtDisplay: String,
        contentNode: UInt32,
        signerId: String?,
        signerLabel: String?
    ) -> some View {
        let resolvedViaLabel: String? = {
            guard let sig = signerId, !sig.isEmpty else { return nil }
            if let lbl = signerLabel, !lbl.isEmpty { return lbl }
            return String(sig.prefix(10))
        }()

        return HStack(alignment: .top, spacing: 8) {
            if isOwn {
                Spacer(minLength: 14)
            } else if !authorId.isEmpty {
                VisualHashAvatar(rootId: authorId, size: 30)
                    .padding(.top, 2)
            }

            VStack(alignment: isOwn ? .trailing : .leading, spacing: 4) {
                HStack(spacing: 6) {
                    if !isOwn && !authorName.isEmpty {
                        Text(authorName)
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                    }
                    if let sig = signerId, !sig.isEmpty, let via = resolvedViaLabel {
                        Button {
                            callbacks.onInspectIdentity(sig)
                        } label: {
                            Text("🔗 via \(via)")
                                .font(.caption2.weight(.medium))
                                .foregroundStyle(Color.accentColor)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(.quaternary.opacity(0.55), in: Capsule())
                        }
                        .buttonStyle(.plain)
                        .help("Inspect merged identity & verified same_actor_as proof")
                    }
                    if !sentAtDisplay.isEmpty {
                        Text(sentAtDisplay)
                            .font(.caption2)
                            .foregroundStyle(.tertiary)
                    }
                    if let handle = node.itemHandle {
                        plusStackButton(handle: handle)
                    }
                }

                VStack(alignment: .leading, spacing: 6) {
                    if let child = nodeMap[contentNode] {
                        UiNodeView(
                            node: child,
                            nodeMap: nodeMap,
                            inStackContext: inStackContext,
                            callbacks: callbacks,
                            depth: depth + 1
                        )
                    }
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 9)
                .background(
                    isOwn ? Color.accentColor.opacity(0.16) : Color.secondary.opacity(0.12),
                    in: RoundedRectangle(cornerRadius: 14, style: .continuous)
                )

                let childNode = nodeMap[contentNode]
                let effHandle = node.itemHandle ?? childNode?.itemHandle
                let effId = node.itemId ?? childNode?.itemId
                let effResp = max(node.responseCount, childNode?.responseCount ?? 0)
                let effCite = max(node.citedByCount, childNode?.citedByCount ?? 0)
                if let footerSummary = messageSummaryHint(authorName: authorName, contentNode: contentNode) {
                    relationsFooterRow(
                        summaryHint: footerSummary,
                        allowBranch: !inStackContext && depth == 0,
                        overrideHandle: effHandle,
                        overrideId: effId,
                        overrideRespCount: effResp,
                        overrideCiteCount: effCite
                    )
                }
            }

            if !isOwn {
                Spacer(minLength: 14)
            }
        }
    }

    // MARK: - Cards

    private func imageCard(
        alt: String,
        sizeBytes: UInt64?,
        author: String?,
        reshareAllowed: Bool,
        previewBytes: Data?
    ) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            if let bytes = previewBytes, let img = AvatarImageHelper.swiftUIImage(from: bytes) {
                Button {
                    callbacks.onOpenImageLightbox(alt.isEmpty ? "Image" : alt, bytes)
                } label: {
                    img
                        .resizable()
                        .scaledToFit()
                        .frame(maxWidth: 360, maxHeight: 280)
                        .clipShape(RoundedRectangle(cornerRadius: 10))
                }
                .buttonStyle(.plain)
            } else {
                HStack(spacing: 8) {
                    Image(systemName: "photo")
                        .foregroundStyle(.secondary)
                    Text(alt.isEmpty ? "Image (syncing…)" : alt)
                        .font(.callout)
                }
                .padding(10)
                .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 10))
            }
            HStack(spacing: 8) {
                if !alt.isEmpty {
                    Text(alt)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                if let sizeBytes {
                    Text(ByteCountFormatter.string(fromByteCount: Int64(sizeBytes), countStyle: .file))
                        .font(.caption2)
                        .foregroundStyle(.tertiary)
                }
                if let author, !author.isEmpty {
                    Text("by \(author)")
                        .font(.caption2)
                        .foregroundStyle(.tertiary)
                }
                if !reshareAllowed {
                    Image(systemName: "lock.fill")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
                Spacer(minLength: 4)
                if let handle = node.itemHandle {
                    plusStackButton(handle: handle)
                }
            }
            if depth == 0 {
                relationsFooterRow(summaryHint: alt.isEmpty ? "Image" : alt, allowBranch: !inStackContext)
            }
        }
    }

    private func audioPreviewCard(
        audioId: String,
        title: String,
        durationMs: UInt64,
        waveform: Data,
        author: String?,
        blobReady: Bool
    ) -> some View {
        let active = (callbacks.activeAudio?.audioId == audioId) ? callbacks.activeAudio : nil
        let isPlaying = active?.isPlaying == true
        let progress = active?.progress ?? 0.0
        let shownDuration = active?.durationMs ?? durationMs
        let timeLabel: String = {
            if let active {
                return "\(VoicePlayer.formatDurationMs(active.positionMs)) / \(VoicePlayer.formatDurationMs(shownDuration))"
            }
            return VoicePlayer.formatDurationMs(shownDuration)
        }()
        let speedValue = active?.speed ?? callbacks.stickyAudioSpeed
        let bars = VoicePlayer.resampleWaveform(waveform, barCount: VoicePlayer.waveformBarCount)

        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                Button {
                    callbacks.onToggleAudio(audioId, node.itemHandle, durationMs)
                } label: {
                    Image(systemName: isPlaying ? "pause.circle.fill" : "play.circle.fill")
                        .font(.system(size: 30))
                        .foregroundStyle(blobReady ? Color.accentColor : Color.secondary)
                }
                .buttonStyle(.plain)
                .disabled(node.itemHandle == nil)

                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 6) {
                        Text(title.isEmpty ? "Voice Note" : title)
                            .font(.callout.weight(.medium))
                            .lineLimit(1)
                        Spacer(minLength: 4)
                        Text(timeLabel)
                            .font(.caption2.monospacedDigit())
                            .foregroundStyle(.secondary)
                    }

                    // 48-bar drag-to-scrub waveform
                    GeometryReader { geo in
                        HStack(alignment: .center, spacing: 2) {
                            ForEach(Array(bars.enumerated()), id: \.offset) { idx, level in
                                let barFrac = Double(idx) / Double(max(1, bars.count - 1))
                                let played = active != nil && barFrac <= progress
                                Capsule()
                                    .fill(played ? Color.accentColor : Color.secondary.opacity(0.35))
                                    .frame(maxWidth: .infinity)
                                    .frame(height: max(4, CGFloat(level) * 24.0))
                            }
                        }
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .contentShape(Rectangle())
                        .gesture(
                            DragGesture(minimumDistance: 0)
                                .onChanged { drag in
                                    let width = max(1.0, geo.size.width)
                                    let frac = min(max(Double(drag.location.x / width), 0.0), 1.0)
                                    callbacks.onSeekAudio(audioId, node.itemHandle, durationMs, frac)
                                }
                        )
                    }
                    .frame(height: 26)
                }

                Button {
                    callbacks.onCycleAudioSpeed()
                } label: {
                    Text(VoicePlayer.speedLabel(speedValue))
                        .font(.caption2.monospacedDigit().weight(.semibold))
                        .padding(.horizontal, 7)
                        .padding(.vertical, 4)
                        .background(.quaternary, in: Capsule())
                }
                .buttonStyle(.plain)
                .help("Cycle playback speed (1× / 1.5× / 2×)")

                if let handle = node.itemHandle {
                    plusStackButton(handle: handle)
                }
            }

            if let author, !author.isEmpty {
                Text(blobReady ? "by \(author)" : "by \(author) · syncing audio…")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            } else if !blobReady {
                Text("Syncing audio…")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }

            if depth == 0 {
                relationsFooterRow(summaryHint: title.isEmpty ? "Voice Note" : title, allowBranch: !inStackContext)
            }
        }
        .padding(10)
        .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 12))
    }

    private func fileAttachmentCard(
        filename: String,
        mimeType: String,
        byteSize: UInt64,
        blobReady: Bool,
        openBlocked: Bool
    ) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Image(systemName: "doc.fill")
                    .foregroundStyle(.tint)
                VStack(alignment: .leading, spacing: 2) {
                    Text(filename)
                        .font(.callout.weight(.medium))
                        .lineLimit(1)
                        .textSelection(.enabled)
                    Text("\(mimeType.isEmpty ? "application/octet-stream" : mimeType) · \(ByteCountFormatter.string(fromByteCount: Int64(byteSize), countStyle: .file))\(blobReady ? "" : " · syncing…")")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
                Spacer(minLength: 4)
                if let handle = node.itemHandle {
                    plusStackButton(handle: handle)
                }
            }
            if !inStackContext {
                Text("Push to Stack to open or save a copy")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            } else if let handle = node.itemHandle {
                if openBlocked {
                    Label("Direct Open blocked (executable/script file) — Save Copy only", systemImage: "exclamationmark.triangle.fill")
                        .font(.caption2)
                        .foregroundStyle(.orange)
                }
                HStack(spacing: 8) {
                    if !openBlocked {
                        Button {
                            callbacks.onOpenFileAttachment(handle)
                        } label: {
                            Label("Open", systemImage: "eye")
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    }
                    Button {
                        callbacks.onSaveFileAttachment(handle)
                    } label: {
                        Label("Save Copy…", systemImage: "square.and.arrow.down")
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                }
            }
            if depth == 0 {
                relationsFooterRow(summaryHint: filename, allowBranch: !inStackContext)
            }
        }
        .padding(10)
        .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 12))
    }

    private func documentCard(
        docId: String,
        title: String,
        summary: String,
        authorName: String,
        publishedAtDisplay: String,
        readingTimeMins: UInt32,
        heroMediaNode: UInt32?
    ) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if let heroId = heroMediaNode, let hero = nodeMap[heroId] {
                UiNodeView(node: hero, nodeMap: nodeMap, inStackContext: inStackContext, callbacks: callbacks, depth: depth + 1)
            }
            HStack(alignment: .top, spacing: 8) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(title.isEmpty ? "Untitled Document" : title)
                        .font(.headline)
                        .textSelection(.enabled)
                    if !summary.isEmpty {
                        Text(summary)
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                            .lineLimit(3)
                            .textSelection(.enabled)
                    }
                    let metaParts: [String] = [
                        (depth == 0 && !authorName.isEmpty) ? authorName : nil,
                        !publishedAtDisplay.isEmpty ? publishedAtDisplay : nil,
                        (depth == 0 || readingTimeMins > 1) && readingTimeMins > 0 ? "\(readingTimeMins) min read" : nil,
                    ].compactMap { $0 }
                    if !metaParts.isEmpty {
                        Text(metaParts.joined(separator: " · "))
                            .font(.caption2)
                            .foregroundStyle(.tertiary)
                    }
                }
                Spacer(minLength: 4)
                if let handle = node.itemHandle {
                    plusStackButton(handle: handle)
                }
            }
            HStack(spacing: 8) {
                Button {
                    callbacks.onOpenDocument(docId, node.itemHandle)
                } label: {
                    Label("Read Document", systemImage: "book.pages")
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                Spacer(minLength: 4)
            }
            if depth == 0 {
                relationsFooterRow(summaryHint: title.isEmpty ? "Document" : title, allowBranch: !inStackContext)
            }
        }
        .padding(12)
        .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 14))
    }

    private func invoiceCard(
        invoiceId: String,
        fiatDisplay: String,
        sats: UInt64,
        memo: String,
        shippingAddress: String?,
        paid: Bool
    ) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Label("Lightning Invoice", systemImage: "bolt.fill")
                    .font(.subheadline.weight(.semibold))
                Spacer()
                Text(paid ? "Paid" : "Unpaid")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(paid ? .green : .orange)
            }
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(fiatDisplay)
                    .font(.title3.bold().monospacedDigit())
                Text("\(sats) sats")
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(.secondary)
            }
            if !memo.isEmpty {
                Text(memo)
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
            }
            if let ship = shippingAddress, !ship.isEmpty {
                Text("Ship to: \(ship)")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            if !paid {
                Button {
                    callbacks.onPayInvoice(invoiceId)
                } label: {
                    Label("Pay with Lightning Wallet", systemImage: "bolt.circle.fill")
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
            }
        }
        .padding(12)
        .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 14))
        .overlay(
            RoundedRectangle(cornerRadius: 14)
                .strokeBorder(paid ? Color.secondary.opacity(0.25) : Color.accentColor.opacity(0.6), lineWidth: 1)
        )
    }

    private func introInviteCard(
        inviteId: String,
        introducerName: String,
        subjectAddress: String,
        subjectDisplayName: String,
        note: String?,
        isOwn: Bool,
        subjectWeaveId: String?,
        status: String
    ) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                if !subjectAddress.isEmpty {
                    VisualHashAvatar(rootId: subjectAddress, size: 36)
                }
                VStack(alignment: .leading, spacing: 2) {
                    Text(isOwn ? "Introduction Sent" : "\(introducerName) introduced \(subjectDisplayName)")
                        .font(.subheadline.weight(.semibold))
                    Text(subjectDisplayName)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Text(status.capitalized)
                    .font(.caption2.weight(.semibold))
                    .padding(.horizontal, 7)
                    .padding(.vertical, 3)
                    .background(.quaternary, in: Capsule())
            }
            if let note, !note.isEmpty {
                Text("“\(note)”")
                    .font(.footnote)
                    .italic()
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
            }
            if let wid = subjectWeaveId, !wid.isEmpty {
                Button {
                    callbacks.onOpenWeave(wid)
                } label: {
                    Label("Open Chat with \(subjectDisplayName)", systemImage: "bubble.left.and.bubble.right")
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
            } else if !isOwn && status.lowercased() == "pending" {
                HStack(spacing: 8) {
                    Button("Accept") {
                        callbacks.onAcceptIntro(inviteId, subjectDisplayName)
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                    Button("Ignore", role: .destructive) {
                        callbacks.onIgnoreIntro(inviteId)
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                }
            }
        }
        .padding(12)
        .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 14))
    }

    private func streamCard(
        title: String,
        totalBytes: UInt64,
        substreams: [SubstreamEntry],
        truncatedCount: UInt32
    ) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Label(title.isEmpty ? "Stream" : title, systemImage: "tray.full")
                    .font(.subheadline.weight(.semibold))
                Spacer()
                Text(ByteCountFormatter.string(fromByteCount: Int64(totalBytes), countStyle: .file))
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                if let handle = node.itemHandle {
                    plusStackButton(handle: handle)
                }
            }
            ForEach(substreams.prefix(6), id: \.streamId) { sub in
                HStack(spacing: 6) {
                    Image(systemName: sub.includeKey ? "key.fill" : "lock.fill")
                        .font(.caption2)
                        .foregroundStyle(sub.includeKey ? .green : .secondary)
                    Text(sub.title.isEmpty ? sub.streamId : sub.title)
                        .font(.caption)
                        .lineLimit(1)
                    Spacer()
                    Text(ByteCountFormatter.string(fromByteCount: Int64(sub.sizeBytes), countStyle: .file))
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
            }
            if truncatedCount > 0 {
                Text("+ \(truncatedCount) more substreams")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(10)
        .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 12))
    }

    private static let anonymousAdHocFieldKeys: Set<String> = [
        "text", "body", "prompt", "message", "caption", "note", "comment",
        "image", "images", "photo", "photos", "screenshot", "screenshots",
        "media", "attachment", "attachments", "file", "files", "audio", "voice",
    ]

    private func associationCard(
        typeLabel: String?,
        title: String?,
        metricNode: UInt32?,
        mediaNode: UInt32?,
        description: String?,
        fields: [UiField]
    ) -> some View {
        let isHeaderless = (title ?? "").isEmpty && (typeLabel ?? "").isEmpty
        let showHeaderBar = !isHeaderless || metricNode != nil || (depth == 0 && node.itemHandle != nil)
        return VStack(alignment: .leading, spacing: 8) {
            if let mediaId = mediaNode, let media = nodeMap[mediaId] {
                UiNodeView(node: media, nodeMap: nodeMap, inStackContext: inStackContext, callbacks: callbacks, depth: depth + 1)
            }
            if showHeaderBar {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        if (inStackContext || (title ?? "").isEmpty), let typeLabel, !typeLabel.isEmpty {
                            Text(typeLabel)
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(.secondary)
                                .textCase(.uppercase)
                        }
                        if let title, !title.isEmpty {
                            Text(title)
                                .font(.headline)
                                .textSelection(.enabled)
                        }
                    }
                    Spacer(minLength: 4)
                    if let metricId = metricNode, let metric = nodeMap[metricId] {
                        UiNodeView(node: metric, nodeMap: nodeMap, inStackContext: inStackContext, callbacks: callbacks, depth: depth + 1)
                    }
                    if depth == 0, let handle = node.itemHandle {
                        plusStackButton(handle: handle)
                    }
                }
            }
            if let description, !description.isEmpty {
                Text(description)
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
            }
            if !fields.isEmpty {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(fields, id: \.key) { field in
                        if let val = nodeMap[field.valueNode] {
                            let hideLabel: Bool = {
                                if case .progressBar = val.kind { return true }
                                if case .map = val.kind { return true }
                                return isHeaderless && Self.anonymousAdHocFieldKeys.contains(field.key.lowercased())
                            }()
                            if hideLabel {
                                UiNodeView(node: val, nodeMap: nodeMap, inStackContext: inStackContext, callbacks: callbacks, depth: depth + 1)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                            } else if isHeaderless {
                                VStack(alignment: .leading, spacing: 3) {
                                    Text(field.key)
                                        .font(.caption.weight(.medium))
                                        .foregroundStyle(.secondary)
                                    UiNodeView(node: val, nodeMap: nodeMap, inStackContext: inStackContext, callbacks: callbacks, depth: depth + 1)
                                }
                            } else {
                                HStack(alignment: .top, spacing: 8) {
                                    Text(field.key)
                                        .font(.caption.weight(.medium))
                                        .foregroundStyle(.secondary)
                                        .frame(minWidth: 70, alignment: .leading)
                                    UiNodeView(node: val, nodeMap: nodeMap, inStackContext: inStackContext, callbacks: callbacks, depth: depth + 1)
                                }
                            }
                        }
                    }
                }
            }
            if depth == 0 {
                relationsFooterRow(
                    summaryHint: title ?? typeLabel ?? "Card",
                    allowBranch: !inStackContext
                )
            }
        }
        .padding(12)
        .background(.quaternary.opacity(0.32), in: RoundedRectangle(cornerRadius: 14))
    }

    private func keyValueCard(
        typeLabel: String,
        typeHue: UInt16,
        subtitle: String?,
        isError: Bool,
        rows: [UiKeyValueRow],
        truncatedCount: UInt32
    ) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Circle()
                    .fill(isError ? Color.red : Color(hue: Double(typeHue) / 360.0, saturation: 0.65, brightness: 0.72))
                    .frame(width: 8, height: 8)
                Text(typeLabel)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(isError ? .red : .primary)
                if let subtitle, !subtitle.isEmpty {
                    Text("· \(subtitle)")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                Spacer(minLength: 4)
                if let handle = node.itemHandle {
                    plusStackButton(handle: handle)
                }
            }
            ForEach(rows, id: \.key) { row in
                HStack(alignment: .top, spacing: 8) {
                    Text(row.key)
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                        .frame(minWidth: 72, alignment: .leading)
                    if let hint = row.previewHint, !hint.isEmpty {
                        Text(hint)
                            .font(.caption.monospaced())
                            .textSelection(.enabled)
                    } else if let val = nodeMap[row.valueNode] {
                        UiNodeView(node: val, nodeMap: nodeMap, inStackContext: inStackContext, callbacks: callbacks, depth: depth + 1)
                    }
                }
            }
            if truncatedCount > 0 {
                Text("+ \(truncatedCount) more fields")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(10)
        .background(isError ? Color.red.opacity(0.1) : Color.secondary.opacity(0.1), in: RoundedRectangle(cornerRadius: 12))
    }

    // MARK: - Helpers

    private func plusStackButton(handle: String) -> some View {
        Button {
            callbacks.onPushHandle(handle)
        } label: {
            JitteredStackIconView(highlighted: node.onStack)
                .frame(width: 24, height: 24)
                .background(
                    node.onStack ? Color.accentColor.opacity(0.16) : Color.secondary.opacity(0.12),
                    in: Circle()
                )
                .overlay(
                    Circle()
                        .strokeBorder(
                            node.onStack ? Color.accentColor : Color.secondary.opacity(0.3),
                            lineWidth: 1
                        )
                )
        }
        .buttonStyle(.plain)
        .help(node.onStack ? "Already on Stack (tap to push again)" : "Push item onto Stack (ToS)")
    }

    private func respondsToChip(_ ref: UiItemRef) -> some View {
        Button {
            callbacks.onInspectRelations(
                ref.targetId,
                ref.itemHandle,
                ref.title.isEmpty ? ref.authorName : ref.title
            )
        } label: {
            HStack(spacing: 4) {
                Image(systemName: "arrowshape.turn.up.left.fill")
                    .font(.caption2)
                Text("Re: \(ref.authorName)\(ref.title.isEmpty ? "" : " · \(ref.title)")")
                    .font(.caption2)
                    .lineLimit(1)
            }
            .foregroundStyle(.secondary)
            .padding(.horizontal, 8)
            .padding(.vertical, 3)
            .background(.quaternary.opacity(0.4), in: Capsule())
        }
        .buttonStyle(.plain)
    }

    private func messageSummaryHint(authorName: String, contentNode: UInt32) -> String? {
        if let child = nodeMap[contentNode] {
            switch child.kind {
            case .text(let v, _): return String(v.prefix(48))
            case .document(_, _, let t, _, _, _, _, _, _, _, _, _, _, _): return t.isEmpty ? "Document" : t
            case .audio(_, _, let t, _, _, _, _, _, _): return t.isEmpty ? "Voice Note" : t
            case .image(_, let alt, _, _, _, _): return alt.isEmpty ? "Image" : alt
            case .fileAttachment(_, let name, _, _, _, _, _, _, _, _, _): return name
            default: break
            }
        }
        return authorName.isEmpty ? "Message" : "Message from \(authorName)"
    }

    @ViewBuilder
    private func relationsFooterRow(
        summaryHint: String,
        allowBranch: Bool,
        overrideHandle: String? = nil,
        overrideId: String? = nil,
        overrideRespCount: UInt32? = nil,
        overrideCiteCount: UInt32? = nil
    ) -> some View {
        let effHandle = overrideHandle ?? node.itemHandle
        let effId = overrideId ?? node.itemId
        let effResp = overrideRespCount ?? node.responseCount
        let effCite = overrideCiteCount ?? node.citedByCount
        let canRespond = !inStackContext && effHandle != nil && effId != nil
        let canBranch = allowBranch && effId != nil && node.scopeRollup == nil
        let hasRelations = effId != nil && (effResp > 0 || effCite > 0)
        let isRespondingHere = effHandle != nil && callbacks.activeRespondHandle == effHandle

        if canRespond || canBranch || hasRelations || isRespondingHere {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 8) {
                    if canRespond, let handle = effHandle {
                        Button {
                            callbacks.onStartRespond(handle, summaryHint)
                        } label: {
                            Label("Respond", systemImage: "arrowshape.turn.up.left")
                                .font(.caption2)
                        }
                        .buttonStyle(.borderless)
                        .foregroundStyle(isRespondingHere ? Color.accentColor : .secondary)
                    }

                    if canBranch, let tid = effId {
                        Button {
                            callbacks.onFocusScope(tid)
                        } label: {
                            Label("Branch", systemImage: "arrow.triangle.branch")
                                .font(.caption2)
                        }
                        .buttonStyle(.borderless)
                        .foregroundStyle(.secondary)
                    }

                    if let tid = effId, effResp > 0 {
                        Button {
                            callbacks.onInspectRelations(tid, effHandle, summaryHint)
                        } label: {
                            Label("\(effResp)", systemImage: "bubble.right")
                                .font(.caption2.weight(.medium))
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.mini)
                    }

                    if let tid = effId, effCite > 0 {
                        Button {
                            callbacks.onInspectRelations(tid, effHandle, summaryHint)
                        } label: {
                            Label("\(effCite)", systemImage: "link")
                                .font(.caption2.weight(.medium))
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.mini)
                    }
                }
                if isRespondingHere,
                   let handle = effHandle,
                   let builder = callbacks.inlineRespondBuilder {
                    builder(handle, summaryHint)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }
    }

    private func scopeRollupBanner(_ rollup: ScopeRollup) -> some View {
        Button {
            callbacks.onFocusScope(rollup.targetId)
        } label: {
            HStack(spacing: 8) {
                Label(
                    rollup.descendantCount > 0
                        ? "\(rollup.descendantCount) items"
                        : "Open Scope",
                    systemImage: "arrow.triangle.branch"
                )
                .font(.caption.weight(.semibold))
                if !rollup.latestPreview.isEmpty {
                    Text(rollup.latestPreview)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                Spacer(minLength: 4)
                if let status = rollup.activeStatus, !status.isEmpty {
                    Text(status)
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.tint)
                }
                Image(systemName: "chevron.right")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(Color.accentColor.opacity(0.1), in: RoundedRectangle(cornerRadius: 10))
        }
        .buttonStyle(.plain)
    }

    private func toneColor(_ tone: String) -> Color {
        switch tone.lowercased() {
        case "ok", "success", "green": return .green
        case "warn", "warning", "orange": return .orange
        case "err", "error", "red", "danger": return .red
        default: return .accentColor
        }
    }
}

/// Basic Markdown Document Reader sheet rendering all `MdBlock` kinds + `MdSpan` styling
/// (Milestone 4 adds full citation navigation history & `#anchor` jumping).
public struct BasicDocumentReaderSheet: View {
    public let tree: UiTree
    public let onCopyUrl: (String) -> Void
    @Environment(\.dismiss) private var dismiss

    public init(tree: UiTree, onCopyUrl: @escaping (String) -> Void = { _ in }) {
        self.tree = tree
        self.onCopyUrl = onCopyUrl
    }

    public var body: some View {
        let map = Dictionary(uniqueKeysWithValues: tree.nodes.map { ($0.id, $0) })
        let docNode = map[tree.root] ?? tree.nodes.first

        NavigationStack {
            ScrollView {
                if let docNode,
                   case .document(_, _, let title, let summary, _, let authorName, _, let publishedDisplay, let readingMins, _, let blocks, _, let rawMarkdown, _) = docNode.kind {
                    VStack(alignment: .leading, spacing: 14) {
                        Text(title.isEmpty ? "Document" : title)
                            .font(.title.bold())
                            .textSelection(.enabled)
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
                            ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in
                                MarkdownBlockView(block: block, nodeMap: map, onCopyUrl: onCopyUrl)
                            }
                        }
                    }
                    .frame(maxWidth: 720, alignment: .leading)
                    .padding(20)
                    .frame(maxWidth: .infinity)
                } else {
                    Text("Unable to load document.")
                        .foregroundStyle(.secondary)
                        .padding()
                }
            }
            .navigationTitle("Document")
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
        .frame(minWidth: 420, minHeight: 480)
    }
}

private struct JitteredStackIconView: View {
    let highlighted: Bool

    var body: some View {
        Canvas { context, size in
            let w = size.width
            let h = size.height
            let barW = w * 0.56
            let barH = max(h * 0.095, 1.5)
            let xStarts: [CGFloat] = [0.14, 0.30, 0.19, 0.33, 0.22]
            let yTops: [CGFloat] = [0.18, 0.32, 0.46, 0.60, 0.74]
            let shading: GraphicsContext.Shading = highlighted
                ? .color(.accentColor)
                : .color(.primary.opacity(0.78))

            for idx in 0..<5 {
                let rect = CGRect(
                    x: w * xStarts[idx],
                    y: h * yTops[idx],
                    width: barW,
                    height: barH
                )
                let path = Path(roundedRect: rect, cornerRadius: barH * 0.5)
                context.fill(path, with: shading)
            }
        }
    }
}

struct MarkdownBlockView: View {
    let block: MdBlock
    let nodeMap: [UInt32: UiNode]
    var depth: Int = 0
    var callbacks: UiRenderCallbacks = .init()
    var onCopyUrl: ((String) -> Void)? = nil
    var onActivateLink: ((MdLink) -> Void)? = nil

    var body: some View {
        blockContent
            .environment(\.openURL, OpenURLAction { url in
                guard let decoded = MarkdownInlineLinkCodec.decode(url) else {
                    copyUrl(url.absoluteString)
                    return .handled
                }
                if let onActivateLink {
                    onActivateLink(decoded)
                } else {
                    switch decoded {
                    case .subverseCitation(let targetId, let streamId, let itemHandle):
                        callbacks.onOpenCitation(targetId, streamId, itemHandle)
                    case .internalAnchor(let anchor):
                        callbacks.onCopyText("Anchor", "#\(anchor)")
                    case .externalCopyOnly(let extUrl):
                        copyUrl(extUrl)
                    }
                }
                return .handled
            })
    }

    @ViewBuilder
    private var blockContent: some View {
        switch block {
        case .heading(let level, let spans):
            Text(MarkdownInlineLinkCodec.attributedSpans(spans))
                .font(level <= 1 ? .title2.bold() : level == 2 ? .title3.bold() : .headline)
                .padding(.top, 6)
                .textSelection(.enabled)
        case .paragraph(let spans):
            Text(MarkdownInlineLinkCodec.attributedSpans(spans))
                .font(.body)
                .textSelection(.enabled)
        case .codeBlock(let lang, let code):
            VStack(alignment: .leading, spacing: 4) {
                if let lang, !lang.isEmpty {
                    Text(lang)
                        .font(.caption2.monospaced())
                        .foregroundStyle(.secondary)
                }
                ScrollView(.horizontal, showsIndicators: true) {
                    Text(code)
                        .font(.footnote.monospaced())
                        .textSelection(.enabled)
                }
            }
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(.quaternary.opacity(0.45), in: RoundedRectangle(cornerRadius: 8))
        case .quote(let lines):
            HStack(spacing: 10) {
                Rectangle()
                    .fill(Color.accentColor.opacity(0.6))
                    .frame(width: 3)
                Text(MarkdownInlineLinkCodec.attributedSpans(lines))
                    .font(.body)
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
            }
            .padding(.vertical, 2)
        case .listItem(let bullet, let spans):
            HStack(alignment: .top, spacing: 8) {
                Text(bullet.isEmpty ? "•" : bullet)
                    .font(.body.monospaced())
                    .foregroundStyle(.secondary)
                Text(MarkdownInlineLinkCodec.attributedSpans(spans))
                    .font(.body)
                    .textSelection(.enabled)
            }
        case .embeddedMedia(_, let caption, let mediaNode):
            if let mid = mediaNode, let node = nodeMap[mid] {
                VStack(alignment: .leading, spacing: 4) {
                    UiNodeView(
                        node: node,
                        nodeMap: nodeMap,
                        callbacks: callbacks,
                        depth: depth + 1
                    )
                    if !caption.isEmpty {
                        Text(caption).font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
        case .externalImageBlocked(let alt, let url):
            HStack {
                Image(systemName: "shield.lefthalf.filled")
                    .foregroundStyle(.secondary)
                Text("External image blocked: \(alt.isEmpty ? url : alt)")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Spacer()
                Button("Copy URL") { copyUrl(url) }
                    .controlSize(.mini)
                    .buttonStyle(.bordered)
            }
            .padding(8)
            .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 8))
        case .table(let alignments, let headers, let rows):
            MarkdownTableBlockView(
                alignments: alignments,
                headers: headers,
                rows: rows
            )
        case .rule:
            Divider()
        }
    }

    private func copyUrl(_ url: String) {
        if let onCopyUrl {
            onCopyUrl(url)
        } else {
            callbacks.onCopyText("URL", url)
        }
    }
}

private struct MarkdownTableBlockView: View {
    let alignments: [MdTableAlign]
    let headers: [MdTableCell]
    let rows: [MdTableRow]

    private var colCount: Int {
        max(headers.count, max(alignments.count, rows.map(\.cells.count).max() ?? 0))
    }

    private func horizontalAlignment(for index: Int) -> HorizontalAlignment {
        guard index < alignments.count else { return .leading }
        switch alignments[index] {
        case .center: return .center
        case .right: return .trailing
        case .left, .none: return .leading
        }
    }

    private func textAlignment(for index: Int) -> TextAlignment {
        guard index < alignments.count else { return .leading }
        switch alignments[index] {
        case .center: return .center
        case .right: return .trailing
        case .left, .none: return .leading
        }
    }

    private func frameAlignment(for index: Int) -> Alignment {
        guard index < alignments.count else { return .leading }
        switch alignments[index] {
        case .center: return .center
        case .right: return .trailing
        case .left, .none: return .leading
        }
    }

    var body: some View {
        if colCount > 0 {
            ScrollView(.horizontal, showsIndicators: true) {
                Grid(alignment: .leading, horizontalSpacing: 0, verticalSpacing: 0) {
                    if !headers.isEmpty {
                        GridRow {
                            ForEach(0..<colCount, id: \.self) { ci in
                                let spans = ci < headers.count ? headers[ci].spans : []
                                Text(MarkdownInlineLinkCodec.attributedSpans(spans))
                                    .font(.subheadline.weight(.semibold))
                                    .multilineTextAlignment(textAlignment(for: ci))
                                    .frame(maxWidth: .infinity, alignment: frameAlignment(for: ci))
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 6)
                                    .gridColumnAlignment(horizontalAlignment(for: ci))
                                    .textSelection(.enabled)
                            }
                        }
                        .background(.quaternary.opacity(0.55))
                    }
                    ForEach(Array(rows.enumerated()), id: \.offset) { ri, row in
                        if !headers.isEmpty || ri > 0 {
                            Divider()
                        }
                        GridRow {
                            ForEach(0..<colCount, id: \.self) { ci in
                                let spans = ci < row.cells.count ? row.cells[ci].spans : []
                                Text(MarkdownInlineLinkCodec.attributedSpans(spans))
                                    .font(.subheadline)
                                    .multilineTextAlignment(textAlignment(for: ci))
                                    .frame(maxWidth: .infinity, alignment: frameAlignment(for: ci))
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 6)
                                    .gridColumnAlignment(horizontalAlignment(for: ci))
                                    .textSelection(.enabled)
                            }
                        }
                        .background(ri % 2 == 1 ? Color.primary.opacity(0.03) : Color.clear)
                    }
                }
                .frame(minWidth: 280)
            }
            .clipShape(RoundedRectangle(cornerRadius: 8))
            .overlay(
                RoundedRectangle(cornerRadius: 8)
                    .stroke(.separator, lineWidth: 1)
            )
        }
    }
}

/// Interactive pinch-to-zoom & pan Image Lightbox sheet.
public struct ImageLightboxSheet: View {
    public let title: String
    public let imageBytes: Data
    @Environment(\.dismiss) private var dismiss
    @State private var scale: CGFloat = 1.0
    @State private var lastScale: CGFloat = 1.0
    @State private var offset: CGSize = .zero
    @State private var lastOffset: CGSize = .zero

    public init(title: String, imageBytes: Data) {
        self.title = title
        self.imageBytes = imageBytes
    }

    public var body: some View {
        NavigationStack {
            GeometryReader { geo in
                ZStack {
                    Color.black.opacity(0.92).ignoresSafeArea()
                    if let img = AvatarImageHelper.swiftUIImage(from: imageBytes) {
                        img
                            .resizable()
                            .scaledToFit()
                            .frame(maxWidth: geo.size.width, maxHeight: geo.size.height)
                            .scaleEffect(scale)
                            .offset(offset)
                            .gesture(
                                MagnifyGesture()
                                    .onChanged { value in
                                        scale = max(1.0, min(lastScale * value.magnification, 6.0))
                                    }
                                    .onEnded { _ in
                                        lastScale = scale
                                        if scale <= 1.02 {
                                            withAnimation(.spring(duration: 0.2)) {
                                                scale = 1.0
                                                lastScale = 1.0
                                                offset = .zero
                                                lastOffset = .zero
                                            }
                                        }
                                    }
                            )
                            .simultaneousGesture(
                                DragGesture()
                                    .onChanged { drag in
                                        guard scale > 1.01 else { return }
                                        offset = CGSize(
                                            width: lastOffset.width + drag.translation.width,
                                            height: lastOffset.height + drag.translation.height
                                        )
                                    }
                                    .onEnded { _ in
                                        lastOffset = offset
                                    }
                            )
                            .onTapGesture(count: 2) {
                                withAnimation(.spring(duration: 0.25)) {
                                    if scale > 1.2 {
                                        scale = 1.0
                                        lastScale = 1.0
                                        offset = .zero
                                        lastOffset = .zero
                                    } else {
                                        scale = 2.5
                                        lastScale = 2.5
                                    }
                                }
                            }
                    }
                }
            }
            .navigationTitle(title)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItemGroup(placement: .primaryAction) {
                    if scale > 1.01 {
                        Button("1×") {
                            withAnimation(.spring(duration: 0.2)) {
                                scale = 1.0
                                lastScale = 1.0
                                offset = .zero
                                lastOffset = .zero
                            }
                        }
                    }
                    Button("Done") { dismiss() }
                }
            }
        }
        .frame(minWidth: 460, minHeight: 460)
    }
}
