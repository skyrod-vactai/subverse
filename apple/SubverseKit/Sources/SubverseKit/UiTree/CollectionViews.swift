import SwiftUI
@preconcurrency import SubverseCoreFFI

/// Renders `UiKind.collectionView` with native `List | Grid | Table` mode switching,
/// including side-by-side comparison `Table` across shared association keys.
public struct CollectionUiView: View {
    public let defaultMode: CollectionMode
    public let supportsTable: Bool
    public let tableColumns: [String]
    public let itemIds: [UInt32]
    public let isSet: Bool
    public let truncatedCount: UInt32
    public let nodeMap: [UInt32: UiNode]
    public let inStackContext: Bool
    public let callbacks: UiRenderCallbacks
    public let depth: Int

    @State private var selectedMode: CollectionMode

    public init(
        defaultMode: CollectionMode,
        supportsTable: Bool,
        tableColumns: [String],
        itemIds: [UInt32],
        isSet: Bool,
        truncatedCount: UInt32,
        nodeMap: [UInt32: UiNode],
        inStackContext: Bool,
        callbacks: UiRenderCallbacks,
        depth: Int
    ) {
        self.defaultMode = defaultMode
        self.supportsTable = supportsTable
        self.tableColumns = tableColumns
        self.itemIds = itemIds
        self.isSet = isSet
        self.truncatedCount = truncatedCount
        self.nodeMap = nodeMap
        self.inStackContext = inStackContext
        self.callbacks = callbacks
        self.depth = depth
        self._selectedMode = State(initialValue: defaultMode)
    }

    private var hasInlineProse: Bool {
        guard !inStackContext, !isSet, truncatedCount == 0, !supportsTable, defaultMode == .list else {
            return false
        }
        return itemIds.contains { cid in
            guard let kind = nodeMap[cid]?.kind else { return false }
            if case .text = kind { return true }
            if case .markdown = kind { return true }
            return false
        }
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if !hasInlineProse && (itemIds.count >= 2 || isSet || truncatedCount > 0) {
                HStack {
                    Text("\(isSet ? "Set" : "List") · \(itemIds.count)\(truncatedCount > 0 ? " (+\(truncatedCount))" : "")")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                    Spacer()
                    Picker("View Mode", selection: $selectedMode) {
                        Image(systemName: "list.bullet").tag(CollectionMode.list)
                        Image(systemName: "square.grid.2x2").tag(CollectionMode.grid)
                        if supportsTable {
                            Image(systemName: "tablecells").tag(CollectionMode.table)
                        }
                    }
                    .pickerStyle(.segmented)
                    .frame(maxWidth: supportsTable ? 150 : 100)
                }
            }

            switch selectedMode {
            case .list:
                LazyVStack(alignment: .leading, spacing: 8) {
                    ForEach(itemIds, id: \.self) { id in
                        if let child = nodeMap[id] {
                            UiNodeView(
                                node: child,
                                nodeMap: nodeMap,
                                inStackContext: inStackContext,
                                callbacks: callbacks,
                                depth: depth
                            )
                        }
                    }
                }

            case .grid:
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 150), spacing: 10)], spacing: 10) {
                    ForEach(itemIds, id: \.self) { id in
                        if let child = nodeMap[id] {
                            UiNodeView(
                                node: child,
                                nodeMap: nodeMap,
                                inStackContext: inStackContext,
                                callbacks: callbacks,
                                depth: depth
                            )
                            .frame(maxWidth: .infinity, alignment: .topLeading)
                        }
                    }
                }

            case .table:
                comparisonTable
            }

            if truncatedCount > 0 {
                Text("+ \(truncatedCount) more items")
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
        }
    }

    private var comparisonTable: some View {
        let cols = tableColumns.isEmpty ? ["Item"] : tableColumns
        return ScrollView(.horizontal, showsIndicators: true) {
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 0) {
                    ForEach(cols, id: \.self) { col in
                        Text(col)
                            .font(.caption.weight(.semibold))
                            .frame(width: 140, alignment: .leading)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 6)
                    }
                }
                .background(.quaternary.opacity(0.6))

                Divider()

                ForEach(itemIds, id: \.self) { id in
                    if let child = nodeMap[id] {
                        HStack(alignment: .top, spacing: 0) {
                            ForEach(cols, id: \.self) { col in
                                Text(cellText(for: child, column: col))
                                    .font(.caption)
                                    .frame(width: 140, alignment: .leading)
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 6)
                                    .textSelection(.enabled)
                            }
                        }
                        Divider()
                    }
                }
            }
            .background(.background)
            .clipShape(RoundedRectangle(cornerRadius: 10))
            .overlay(
                RoundedRectangle(cornerRadius: 10)
                    .strokeBorder(Color.secondary.opacity(0.2), lineWidth: 1)
            )
        }
    }

    private func cellText(for node: UiNode, column: String) -> String {
        switch node.kind {
        case .associationCard(_, let title, let metricNode, _, let description, let fields):
            if column.lowercased() == "name" || column.lowercased() == "title", let title {
                return title
            }
            if column.lowercased() == "description", let description {
                return description
            }
            if let f = fields.first(where: { $0.key.caseInsensitiveCompare(column) == .orderedSame }),
               let v = nodeMap[f.valueNode] {
                return scalarPreview(v)
            }
            if let metricId = metricNode, column.lowercased() == "price", let m = nodeMap[metricId] {
                return scalarPreview(m)
            }
            return "—"
        case .keyValueCard(_, _, _, _, let rows, _):
            if let r = rows.first(where: { $0.key.caseInsensitiveCompare(column) == .orderedSame }) {
                if let hint = r.previewHint, !hint.isEmpty { return hint }
                if let v = nodeMap[r.valueNode] { return scalarPreview(v) }
            }
            return "—"
        default:
            return scalarPreview(node)
        }
    }

    private func scalarPreview(_ node: UiNode) -> String {
        switch node.kind {
        case .text(let value, _): return value
        case .markdown(_, let rawMarkdown): return rawMarkdown
        case .number(let value): return value
        case .bool(let value): return value ? "true" : "false"
        case .money(let amount, let currency, _): return "\(amount) \(currency)".trimmingCharacters(in: .whitespaces)
        case .timestamp(_, let display): return display
        case .location(_, _, let address): return address
        case .associationCard(_, let title, _, _, _, _): return title ?? "Record"
        case .fileAttachment(_, let filename, _, _, _, _, _, _, _, _, _): return filename
        case .document(_, _, let title, _, _, _, _, _, _, _, _, _, _, _): return title
        default: return "…"
        }
    }
}
