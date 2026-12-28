import SwiftUI
@preconcurrency import SubverseCoreFFI

/// Deterministic SF Symbol icon badge color-coded by `hash(type)` (`typeHue`).
public struct TypeIconBadge: View {
    public let typeName: String
    public let hue: UInt16
    public let size: CGFloat

    public init(typeName: String, hue: UInt16, size: CGFloat = 20) {
        self.typeName = typeName
        self.hue = hue
        self.size = size
    }

    public var body: some View {
        let color = Color(hue: Double(hue % 360) / 360.0, saturation: 0.68, brightness: 0.78)
        ZStack {
            RoundedRectangle(cornerRadius: size * 0.28, style: .continuous)
                .fill(color.opacity(0.2))
            Image(systemName: Self.symbolName(for: typeName))
                .font(.system(size: size * 0.56, weight: .semibold))
                .foregroundStyle(color)
        }
        .frame(width: size, height: size)
    }

    private static func symbolName(for raw: String) -> String {
        switch raw.lowercased() {
        case "list", "set", "collection": "square.stack.3d.up"
        case "association", "record", "map": "curlybraces"
        case "stream", "streamin", "streamout": "tray.full.fill"
        case "pipe", "handoff", "task": "arrow.left.arrow.right.square"
        case "program", "word", "dictionary", "module": "terminal.fill"
        case "string", "text": "text.quote"
        case "int", "float", "number", "decimal": "number"
        case "bool", "boolean": "checkmark.seal"
        case "money", "invoice": "bolt.fill"
        case "image", "photo": "photo.fill"
        case "audio", "voicenote": "waveform"
        case "video": "film"
        case "document", "markdown": "doc.richtext.fill"
        case "file", "blob": "paperclip"
        case "person", "contact", "subverseidentity": "person.crop.circle"
        case "bytes": "shippingbox"
        case "error": "exclamationmark.triangle.fill"
        default: "cube.fill"
        }
    }
}

/// Master-Detail Stack Workbench Dock:
/// - Horizontally scrollable ToS-left Stack Strip (`index = 0` on left)
/// - Tactile `✎ Edit` mode (widened reorder gaps, container `📮` put, `⇄` swap, `↑` send, `🗑️` drop, multi-select batch)
/// - SwiftUI drag-and-drop (drag pills into gaps to reorder, onto container pills to `📮`, or onto sidebar weaves to send)
/// - Expandable Object Detail Canvas rendering `runtime.inspectedSlotTree` via `UiTreeView(inStackContext: true)`
public struct StackWorkbenchDock: View {
    @Bindable var runtime: SubverseRuntime
    public let activeWeave: WeaveSummary
    public let renderCallbacks: UiRenderCallbacks

    @State private var multiSelectMode: Bool = false
    @State private var inspectorExpanded: Bool = true
    @State private var hoveredGapIndex: Int?
    @State private var hoveredContainerSlot: UInt32?

    public init(
        runtime: SubverseRuntime,
        activeWeave: WeaveSummary,
        renderCallbacks: UiRenderCallbacks
    ) {
        self.runtime = runtime
        self.activeWeave = activeWeave
        self.renderCallbacks = renderCallbacks
    }

    private var isWorkspace: Bool { activeWeave.category == .workspace }

    public var body: some View {
        VStack(spacing: 0) {
            if let slotIdx = runtime.selectedStackSlot,
               let tree = runtime.inspectedSlotTree,
               inspectorExpanded,
               !isWorkspace {
                objectInspectorCanvas(slotIdx: slotIdx, tree: tree)
                Divider()
            }

            stackHeaderBar

            if !runtime.stackPills.isEmpty {
                stackStripRow
            }
        }
        .background(.bar)
    }

    // MARK: - Header Controls

    private var stackHeaderBar: some View {
        HStack(spacing: 8) {
            Text(runtime.stackPills.isEmpty ? "Stack · Empty" : "Stack (\(runtime.stackPills.count)) · ToS Left")
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)

            if runtime.stackPills.count >= 2 {
                Button {
                    runtime.swapTopTwo()
                } label: {
                    Label("Swap", systemImage: "arrow.left.arrow.right")
                }
                .buttonStyle(.bordered)
                .controlSize(.mini)
                .help("Swap Top-of-Stack (#0) and #1 (🔀)")
            }

            Button {
                runtime.evalSmokeKcats("🔳", weaveId: activeWeave.weaveId)
            } label: {
                Label("[]", systemImage: "plus.rectangle.on.rectangle")
            }
            .buttonStyle(.bordered)
            .controlSize(.mini)
            .help("Push an empty List (🔳) onto ToS to collect items with 📮")

            Spacer()

            if multiSelectMode && !runtime.selectedStackSlots.isEmpty {
                if !isWorkspace && activeWeave.hasLocalInput {
                    Button {
                        runtime.sendSelectedStackSlotsToWeave(weaveId: activeWeave.weaveId)
                    } label: {
                        Label("Send (\(runtime.selectedStackSlots.count))", systemImage: "arrow.up.circle.fill")
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.mini)
                }
                Button(role: .destructive) {
                    runtime.dropSelectedStackSlots()
                } label: {
                    Label("Drop (\(runtime.selectedStackSlots.count))", systemImage: "trash")
                }
                .buttonStyle(.bordered)
                .controlSize(.mini)
            }

            if !runtime.stackPills.isEmpty {
                Button {
                    multiSelectMode.toggle()
                    if !multiSelectMode {
                        runtime.selectedStackSlots.removeAll()
                    }
                } label: {
                    Image(systemName: multiSelectMode ? "checklist.checked" : "checklist")
                }
                .buttonStyle(.bordered)
                .controlSize(.mini)
                .help("Toggle multi-select stack gestures")

                Button {
                    withAnimation(.easeInOut(duration: 0.15)) {
                        runtime.stackEditMode.toggle()
                    }
                } label: {
                    Label(runtime.stackEditMode ? "Done" : "Edit", systemImage: "slider.horizontal.3")
                }
                .buttonStyle(.bordered)
                .tint(runtime.stackEditMode ? .accentColor : nil)
                .controlSize(.mini)
            }
        }
        .padding(.horizontal, 12)
        .padding(.top, 7)
        .padding(.bottom, 5)
    }

    // MARK: - Horizontally Scrollable ToS-Left Strip

    private var stackStripRow: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: runtime.stackEditMode ? 6 : 7) {
                if runtime.stackEditMode {
                    gapTargetSlot(targetIndex: 0)
                }

                ForEach(runtime.stackPills, id: \.index) { pill in
                    stackPillButton(pill)

                    if runtime.stackEditMode {
                        let target = min(Int(pill.index) + 1, max(runtime.stackPills.count - 1, 0))
                        gapTargetSlot(targetIndex: target)
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 8)
        }
    }

    private func stackPillButton(_ pill: StackPill) -> some View {
        let isInspected = runtime.selectedStackSlot == pill.index
        let isMultiSelected = runtime.selectedStackSlots.contains(pill.index)
        let isDropTarget = hoveredContainerSlot == pill.index
        let summaryText = pill.summary.isEmpty ? pill.typeName : pill.summary

        return HStack(spacing: 6) {
            if multiSelectMode {
                Image(systemName: isMultiSelected ? "checkmark.circle.fill" : "circle")
                    .font(.caption)
                    .foregroundStyle(isMultiSelected ? Color.accentColor : .secondary)
            }

            TypeIconBadge(typeName: pill.typeName, hue: pill.typeHue, size: 20)

            Text(isEmptyList(pill) ? "[]" : "\(pill.typeName): \(summaryText)")
                .font(.caption.monospaced())
                .lineLimit(1)

            if pill.isContainer {
                Text(pill.isAppendOnly ? "📮🔒" : "📮")
                    .font(.caption2)
            }

            if runtime.stackEditMode {
                if pill.isContainer, let src = activeSourceSlotForPut(into: pill.index) {
                    Button {
                        runtime.putIntoContainer(valueIdx: src, containerIdx: pill.index)
                    } label: {
                        Image(systemName: "tray.and.arrow.down.fill")
                            .font(.caption)
                            .foregroundStyle(.tint)
                    }
                    .buttonStyle(.plain)
                    .help("Put slot #\(src) into this container (📮)")
                }

                if !isWorkspace && activeWeave.hasLocalInput && pill.canSendToWeave {
                    Button {
                        runtime.sendStackSlotToWeave(slotIdx: pill.index, weaveId: activeWeave.weaveId)
                    } label: {
                        Image(systemName: "arrow.up.circle.fill")
                            .font(.caption)
                            .foregroundStyle(.green)
                    }
                    .buttonStyle(.plain)
                    .help("Send to \(activeWeave.title)")
                }

                Button {
                    runtime.dropStackSlot(pill.index)
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(.plain)
                .help("Drop from Stack (🗑️)")
            } else if pill.typeName.lowercased() == "error" {
                Button {
                    runtime.dropStackSlot(pill.index)
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.caption)
                        .foregroundStyle(.red)
                }
                .buttonStyle(.plain)
                .help("Dismiss error from Stack")
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background(
            isDropTarget
                ? Color.accentColor.opacity(0.26)
                : (isInspected || isMultiSelected)
                    ? Color.accentColor.opacity(0.16)
                    : Color.secondary.opacity(0.12),
            in: Capsule()
        )
        .overlay(
            Capsule()
                .strokeBorder(
                    (isInspected || isMultiSelected || isDropTarget)
                        ? Color.accentColor
                        : (pill.isContainer ? Color.accentColor.opacity(0.35) : Color.clear),
                    lineWidth: isDropTarget ? 2 : 1.2
                )
        )
        .contentShape(Capsule())
        .onTapGesture {
            if multiSelectMode {
                runtime.toggleMultiSelectStackSlot(pill.index)
            } else if runtime.stackEditMode, pill.isContainer, let src = activeSourceSlotForPut(into: pill.index) {
                runtime.putIntoContainer(valueIdx: src, containerIdx: pill.index)
            } else if runtime.selectedStackSlot == pill.index && inspectorExpanded && !isWorkspace {
                inspectorExpanded = false
            } else {
                inspectorExpanded = true
                runtime.inspectStackSlot(pill.index)
            }
        }
        .contextMenu {
            Button {
                inspectorExpanded = true
                runtime.inspectStackSlot(pill.index)
            } label: {
                Label("Inspect Object (#\(pill.index))", systemImage: "magnifyingglass")
            }

            if pill.index > 0 {
                Button {
                    runtime.reorderStack(from: pill.index, to: 0)
                } label: {
                    Label("Move to Top of Stack (#0)", systemImage: "arrow.left.to.line")
                }
            }

            if pill.isContainer, pill.index != 0, !runtime.stackPills.isEmpty {
                Button {
                    runtime.putIntoContainer(valueIdx: 0, containerIdx: pill.index)
                } label: {
                    Label("Put ToS (#0) Into Container (📮)", systemImage: "tray.and.arrow.down")
                }
            }

            if !isWorkspace && activeWeave.hasLocalInput && pill.canSendToWeave {
                Button {
                    runtime.sendStackSlotToWeave(slotIdx: pill.index, weaveId: activeWeave.weaveId)
                } label: {
                    Label("Send to \(activeWeave.title)", systemImage: "paperplane")
                }
            }

            Divider()

            Button(role: .destructive) {
                runtime.dropStackSlot(pill.index)
            } label: {
                Label("Drop Item (🗑️)", systemImage: "trash")
            }
        }
        .draggable(KcatsDraftScanner.makeDraggedStackSlotPayload(pill.index))
        .dropDestination(for: String.self) { items, _ in
            guard let first = items.first,
                  let draggedIdx = KcatsDraftScanner.parseDraggedStackSlot(first),
                  draggedIdx != pill.index
            else { return false }
            if pill.isContainer {
                runtime.putIntoContainer(valueIdx: draggedIdx, containerIdx: pill.index)
            } else {
                runtime.reorderStack(from: draggedIdx, to: pill.index)
            }
            return true
        } isTargeted: { targeted in
            hoveredContainerSlot = targeted ? pill.index : (hoveredContainerSlot == pill.index ? nil : hoveredContainerSlot)
        }
    }

    private func gapTargetSlot(targetIndex: Int) -> some View {
        let isHovered = hoveredGapIndex == targetIndex
        return Button {
            if let sel = runtime.selectedStackSlot {
                runtime.reorderStack(from: sel, to: UInt32(targetIndex))
            }
        } label: {
            RoundedRectangle(cornerRadius: 4)
                .fill(isHovered ? Color.accentColor : Color.accentColor.opacity(0.22))
                .frame(width: isHovered ? 20 : 14, height: 26)
                .overlay {
                    Image(systemName: "plus")
                        .font(.system(size: 8, weight: .bold))
                        .foregroundStyle(isHovered ? Color.white : Color.accentColor)
                }
        }
        .buttonStyle(.plain)
        .help("Move selected stack item to slot #\(targetIndex)")
        .dropDestination(for: String.self) { items, _ in
            guard let first = items.first,
                  let draggedIdx = KcatsDraftScanner.parseDraggedStackSlot(first)
            else { return false }
            runtime.reorderStack(from: draggedIdx, to: UInt32(targetIndex))
            return true
        } isTargeted: { targeted in
            hoveredGapIndex = targeted ? targetIndex : (hoveredGapIndex == targetIndex ? nil : hoveredGapIndex)
        }
    }

    // MARK: - Expandable Object Detail Canvas

    private func objectInspectorCanvas(slotIdx: UInt32, tree: UiTree) -> some View {
        let pill = runtime.stackPills.first(where: { $0.index == slotIdx })
        return VStack(spacing: 0) {
            HStack(spacing: 8) {
                if let pill {
                    TypeIconBadge(typeName: pill.typeName, hue: pill.typeHue, size: 18)
                    Text("Slot #\(slotIdx) · \(pill.typeName)")
                        .font(.caption.weight(.semibold))
                } else {
                    Text("Slot #\(slotIdx)")
                        .font(.caption.weight(.semibold))
                }

                Spacer()

                if let pill, pill.isContainer, slotIdx > 0 {
                    Button {
                        runtime.putIntoContainer(valueIdx: 0, containerIdx: slotIdx)
                    } label: {
                        Label("Put ToS (📮)", systemImage: "tray.and.arrow.down")
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.mini)
                }

                if let pill, pill.canSendToWeave, !isWorkspace, activeWeave.hasLocalInput {
                    Button {
                        runtime.sendStackSlotToWeave(slotIdx: slotIdx, weaveId: activeWeave.weaveId)
                    } label: {
                        Label("Send", systemImage: "arrow.up.circle.fill")
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.mini)
                }

                Button(role: .destructive) {
                    runtime.dropStackSlot(slotIdx)
                } label: {
                    Image(systemName: "trash")
                }
                .buttonStyle(.bordered)
                .controlSize(.mini)

                Button {
                    inspectorExpanded = false
                } label: {
                    Image(systemName: "chevron.down")
                }
                .buttonStyle(.bordered)
                .controlSize(.mini)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 7)

            Divider()

            ScrollView {
                UiTreeView(tree: tree, inStackContext: true, callbacks: renderCallbacks)
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(maxHeight: 280)
        }
        .background(.background)
    }

    private func activeSourceSlotForPut(into containerIdx: UInt32) -> UInt32? {
        if let sel = runtime.selectedStackSlot, sel != containerIdx {
            return sel
        }
        if containerIdx != 0 && !runtime.stackPills.isEmpty {
            return 0
        }
        return nil
    }

    private func isEmptyList(_ pill: StackPill) -> Bool {
        pill.typeName.lowercased() == "list" && (pill.summary == "[]" || pill.summary == "0 items" || pill.summary.isEmpty)
    }
}
