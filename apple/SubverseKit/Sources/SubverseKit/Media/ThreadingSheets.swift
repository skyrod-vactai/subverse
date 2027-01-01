import Foundation
import SwiftUI
@preconcurrency import SubverseCoreFFI

public struct RespondRequest: Identifiable, Equatable, Sendable {
    public let id = UUID()
    public let itemHandle: String
    public let targetSummary: String

    public init(itemHandle: String, targetSummary: String) {
        self.itemHandle = itemHandle
        self.targetSummary = targetSummary
    }
}

public struct RelationsRequest: Identifiable, Equatable, Sendable {
    public let id = UUID()
    public let targetId: String
    public let itemHandle: String?
    public let summaryHint: String

    public init(targetId: String, itemHandle: String? = nil, summaryHint: String = "") {
        self.targetId = targetId
        self.itemHandle = itemHandle
        self.summaryHint = summaryHint
    }
}

/// Compact in-place expandable `↩ Respond` box rendered right beneath an item or pinned at the bottom of a Document Reader.
public struct InlineRespondBoxView: View {
    @Bindable var runtime: SubverseRuntime
    public let request: RespondRequest
    public let onDone: () -> Void

    @State private var targets: [ResponseTargetOption] = []
    @State private var selectedTargetIndex: Int = 0
    @State private var responseText: String = ""
    @State private var errorMessage: String?
    @State private var isSending: Bool = false
    @FocusState private var inputFocused: Bool

    public init(
        runtime: SubverseRuntime,
        request: RespondRequest,
        onDone: @escaping () -> Void
    ) {
        self.runtime = runtime
        self.request = request
        self.onDone = onDone
    }

    private var selectedTarget: ResponseTargetOption? {
        guard targets.indices.contains(selectedTargetIndex) else { return nil }
        return targets[selectedTargetIndex]
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if targets.count > 1 {
                Picker("Destination", selection: $selectedTargetIndex) {
                    ForEach(Array(targets.enumerated()), id: \.offset) { idx, opt in
                        Text(opt.label).tag(idx)
                    }
                }
                .controlSize(.small)
            }

            TextField("Write a response…", text: $responseText, axis: .vertical)
                .lineLimit(1...5)
                .textFieldStyle(.roundedBorder)
                .focused($inputFocused)

            if let err = errorMessage {
                Text(err)
                    .font(.caption2)
                    .foregroundStyle(.red)
            }

            HStack(spacing: 8) {
                Spacer(minLength: 4)
                if let tos = runtime.stackPills.first, tos.canSendToWeave {
                    Button {
                        submitResponse(stackSlot: 0)
                    } label: {
                        Text("Send ToS (\(tos.summary))")
                            .lineLimit(1)
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .disabled(isSending || selectedTarget == nil)
                }
                Button("Cancel") {
                    onDone()
                }
                .buttonStyle(.borderless)
                .controlSize(.small)
                .disabled(isSending)

                Button("Send") {
                    submitResponse(stackSlot: nil)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .disabled(
                    isSending
                        || selectedTarget == nil
                        || responseText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                )
            }
        }
        .padding(10)
        .background(.background.opacity(0.85), in: RoundedRectangle(cornerRadius: 10))
        .overlay(
            RoundedRectangle(cornerRadius: 10)
                .strokeBorder(Color.accentColor.opacity(0.45), lineWidth: 1)
        )
        .task(id: request.itemHandle) {
            targets = await runtime.responseTargetsAsync(
                itemHandle: request.itemHandle,
                activeWeaveId: runtime.selectedWeaveId
            )
            selectedTargetIndex = 0
            inputFocused = true
        }
    }

    private func submitResponse(stackSlot: UInt32?) {
        guard let dest = selectedTarget else { return }
        isSending = true
        errorMessage = nil
        let text = stackSlot == nil ? responseText : ""
        Task {
            let err = await runtime.sendResponseAsync(
                targetHandle: request.itemHandle,
                destKind: dest.kind,
                destId: dest.targetId,
                text: text,
                stackSlot: stackSlot
            )
            isSending = false
            if let err {
                errorMessage = err
            } else {
                onDone()
            }
        }
    }
}

/// Cross-stream `↩ Respond` sheet supporting both text replies and sending Stack `#0`
/// (voice note, document, image, file, or structured item) into any writable weave or Stack `StreamIn` pipe.
public struct RespondSheetView: View {
    @Bindable var runtime: SubverseRuntime
    public let request: RespondRequest

    @Environment(\.dismiss) private var dismiss
    @State private var targets: [ResponseTargetOption] = []
    @State private var selectedTargetIndex: Int = 0
    @State private var responseText: String = ""
    @State private var errorMessage: String?
    @State private var isSending: Bool = false

    public init(runtime: SubverseRuntime, request: RespondRequest) {
        self.runtime = runtime
        self.request = request
    }

    private var selectedTarget: ResponseTargetOption? {
        guard targets.indices.contains(selectedTargetIndex) else { return nil }
        return targets[selectedTargetIndex]
    }

    public var body: some View {
        NavigationStack {
            Form {
                Section("Responding To") {
                    Label(
                        request.targetSummary.isEmpty ? "Selected Item" : request.targetSummary,
                        systemImage: "arrowshape.turn.up.left.fill"
                    )
                    .font(.subheadline.weight(.medium))
                }

                Section("Publish Destination") {
                    if targets.isEmpty {
                        Text("No writable weaves or Stack StreamIn pipes available.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    } else {
                        Picker("Destination", selection: $selectedTargetIndex) {
                            ForEach(Array(targets.enumerated()), id: \.offset) { idx, opt in
                                Text(opt.label).tag(idx)
                            }
                        }
                        #if os(macOS)
                        .pickerStyle(.radioGroup)
                        #endif
                    }
                }

                Section("Text Response") {
                    TextField("Write a response…", text: $responseText, axis: .vertical)
                        .lineLimit(2...7)

                    Button {
                        submitResponse(stackSlot: nil)
                    } label: {
                        Label("Send Text Response", systemImage: "paperplane.fill")
                            .frame(maxWidth: .infinity)
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(
                        isSending
                            || selectedTarget == nil
                            || responseText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    )
                }

                if let tos = runtime.stackPills.first, tos.canSendToWeave {
                    Section("Or Respond with Top of Stack (#0)") {
                        Button {
                            submitResponse(stackSlot: 0)
                        } label: {
                            Label(
                                "Attach & Send Stack #0 (\(tos.typeName): \(tos.summary))",
                                systemImage: "square.stack.3d.up.fill"
                            )
                            .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .buttonStyle(.bordered)
                        .disabled(isSending || selectedTarget == nil)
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
            .navigationTitle("Respond")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
            }
            .task {
                targets = await runtime.responseTargetsAsync(
                    itemHandle: request.itemHandle,
                    activeWeaveId: runtime.selectedWeaveId
                )
                selectedTargetIndex = 0
            }
        }
        .frame(minWidth: 460, minHeight: 380)
    }

    private func submitResponse(stackSlot: UInt32?) {
        guard let dest = selectedTarget else { return }
        isSending = true
        errorMessage = nil
        let text = stackSlot == nil ? responseText : ""
        Task {
            let err = await runtime.sendResponseAsync(
                targetHandle: request.itemHandle,
                destKind: dest.kind,
                destId: dest.targetId,
                text: text,
                stackSlot: stackSlot
            )
            isSending = false
            if let err {
                errorMessage = err
            } else {
                dismiss()
            }
        }
    }
}

/// Cross-stream `💬 Responses` & `🔗 Cited by` Threading Inspector sheet.
public struct ItemRelationsSheetView: View {
    @Bindable var runtime: SubverseRuntime
    public let request: RelationsRequest
    public let renderCallbacks: UiRenderCallbacks
    public let onStartRespond: (String, String) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var targetTree: UiTree?
    @State private var relations: ItemRelationsView?
    @State private var isLoading: Bool = true

    public init(
        runtime: SubverseRuntime,
        request: RelationsRequest,
        renderCallbacks: UiRenderCallbacks,
        onStartRespond: @escaping (String, String) -> Void
    ) {
        self.runtime = runtime
        self.request = request
        self.renderCallbacks = renderCallbacks
        self.onStartRespond = onStartRespond
    }

    private var effectiveTitle: String {
        if let t = relations?.targetTitle, !t.isEmpty { return t }
        if !request.summaryHint.isEmpty { return request.summaryHint }
        return "Thread & Citations"
    }

    private var effectiveHandle: String? {
        if let h = request.itemHandle, !h.isEmpty { return h }
        if let tree = targetTree {
            let root = tree.nodes.first(where: { $0.id == tree.root }) ?? tree.nodes.first
            if let h = root?.itemHandle, !h.isEmpty { return h }
        }
        return nil
    }

    public var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if let tree = targetTree {
                        Text("Item")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .textCase(.uppercase)
                        UiTreeView(tree: tree, inStackContext: false, callbacks: renderCallbacks)
                        Divider()
                    }

                    if isLoading {
                        ProgressView("Loading relations…")
                            .frame(maxWidth: .infinity, alignment: .center)
                            .padding()
                    } else if let rel = relations {
                        Label("Responses (\(rel.responses.count))", systemImage: "bubble.right")
                            .font(.headline)

                        if rel.responses.isEmpty {
                            Text("No responses recorded yet.")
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
                .padding(16)
                .frame(maxWidth: 740, alignment: .leading)
                .frame(maxWidth: .infinity)
            }
            .navigationTitle(effectiveTitle)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItemGroup(placement: .primaryAction) {
                    if let handle = effectiveHandle {
                        Button {
                            dismiss()
                            onStartRespond(handle, effectiveTitle)
                        } label: {
                            Label("Respond", systemImage: "arrowshape.turn.up.left")
                        }
                    }
                    Button("Done") { dismiss() }
                }
            }
            .task(id: request.targetId) {
                isLoading = true
                let loaded = await runtime.inspectItemRelationsBundle(
                    targetId: request.targetId,
                    itemHandle: request.itemHandle
                )
                targetTree = loaded.tree
                relations = loaded.relations
                isLoading = false
            }
        }
        .frame(minWidth: 480, minHeight: 460)
    }
}
