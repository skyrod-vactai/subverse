import SwiftUI
@preconcurrency import SubverseCoreFFI

/// Weaves list used as the sidebar on iPad/macOS and as the root list on iPhone.
public struct WeavesSidebarView: View {
    @Bindable var runtime: SubverseRuntime
    let onSelectWeave: (String) -> Void
    let onOpenStarterWeaves: () -> Void

    @State private var searchText: String = ""
    @State private var pendingDeleteWeave: WeaveSummary?

    public init(
        runtime: SubverseRuntime,
        onSelectWeave: @escaping (String) -> Void,
        onOpenStarterWeaves: @escaping () -> Void
    ) {
        self.runtime = runtime
        self.onSelectWeave = onSelectWeave
        self.onOpenStarterWeaves = onOpenStarterWeaves
    }

    private var filteredWeaves: [WeaveSummary] {
        let base = runtime.visibleWeaves
        let q = searchText.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return base }
        return base.filter {
            $0.title.lowercased().contains(q) || $0.preview.lowercased().contains(q)
        }
    }

    private var workspaceWeaves: [WeaveSummary] {
        filteredWeaves.filter { $0.category == .workspace }
    }

    private var conversationWeaves: [WeaveSummary] {
        filteredWeaves.filter { $0.category == .dm || $0.category == .group }
    }

    private var serviceWeaves: [WeaveSummary] {
        filteredWeaves.filter { $0.category == .agent || $0.category == .merchant }
    }

    private var customWeaves: [WeaveSummary] {
        filteredWeaves.filter { $0.category == .custom }
    }

    private var hiddenCount: Int {
        runtime.weaves.filter(\.isHidden).count
    }

    public var body: some View {
        List(selection: Binding(
            get: { runtime.selectedWeaveId },
            set: { newId in
                if let newId {
                    onSelectWeave(newId)
                }
            }
        )) {
            if !workspaceWeaves.isEmpty {
                Section("Workspace") {
                    ForEach(workspaceWeaves, id: \.weaveId) { weave in
                        weaveRow(weave)
                    }
                }
            }

            if !conversationWeaves.isEmpty {
                Section("Conversations") {
                    ForEach(conversationWeaves, id: \.weaveId) { weave in
                        weaveRow(weave)
                    }
                }
            }

            if !serviceWeaves.isEmpty {
                Section("Agents & Services") {
                    ForEach(serviceWeaves, id: \.weaveId) { weave in
                        weaveRow(weave)
                    }
                }
            }

            if !customWeaves.isEmpty {
                Section("Weaves") {
                    ForEach(customWeaves, id: \.weaveId) { weave in
                        weaveRow(weave)
                    }
                }
            }

            Section {
                Button {
                    onOpenStarterWeaves()
                } label: {
                    Label("Starter Weaves", systemImage: "square.grid.2x2.fill")
                }

                if hiddenCount > 0 || runtime.showHiddenWeaves {
                    Toggle("Show Hidden (\(hiddenCount))", isOn: $runtime.showHiddenWeaves)
                }
            }
        }
        .searchable(text: $searchText, prompt: "Filter weaves")
        .navigationTitle("Subverse")
        .confirmationDialog(
            "Delete Weave?",
            isPresented: Binding(
                get: { pendingDeleteWeave != nil },
                set: { if !$0 { pendingDeleteWeave = nil } }
            ),
            presenting: pendingDeleteWeave
        ) { weave in
            Button("Delete \"\(weave.title)\"", role: .destructive) {
                Task { await runtime.deleteWeave(weave.weaveId) }
            }
            Button("Cancel", role: .cancel) {}
        } message: { weave in
            Text("This stops and removes \"\(weave.title)\" from your weaves list.")
        }
    }

    @ViewBuilder
    private func weaveRow(_ weave: WeaveSummary) -> some View {
        Button {
            onSelectWeave(weave.weaveId)
        } label: {
            HStack(spacing: 10) {
                if let peerRoot = weave.peerRootAddress, !peerRoot.isEmpty {
                    VisualHashAvatar(rootId: peerRoot, size: 32)
                } else {
                    ZStack {
                        Circle()
                            .fill(.quaternary.opacity(0.6))
                        Text(weave.avatarGlyph.isEmpty ? "🧶" : weave.avatarGlyph)
                            .font(.body)
                    }
                    .frame(width: 32, height: 32)
                }

                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 5) {
                        Text(weave.title)
                            .font(.body.weight(.medium))
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                        if weave.isAnonymous {
                            Image(systemName: "eye.slash")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                        }
                        if weave.isPaused {
                            Text("Paused")
                                .font(.caption2)
                                .foregroundStyle(.orange)
                        }
                        if weave.isHidden {
                            Text("Hidden")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                        }
                        if weave.isMuted {
                            Image(systemName: "bell.slash")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                        }
                    }

                    if !weave.preview.isEmpty {
                        Text(weave.preview)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    } else if !weave.provenance.isEmpty {
                        Text(weave.provenance)
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                }
                Spacer(minLength: 0)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .tag(weave.weaveId)
        .dropDestination(for: String.self) { payloads, _ in
            guard weave.hasLocalInput,
                  weave.category != .workspace,
                  let first = payloads.first,
                  let slotIdx = KcatsDraftScanner.parseDraggedStackSlot(first)
            else { return false }
            runtime.sendStackSlotToWeave(slotIdx: slotIdx, weaveId: weave.weaveId)
            return true
        }
        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
            if weave.isDeletable {
                Button(role: .destructive) {
                    pendingDeleteWeave = weave
                } label: {
                    Label("Delete", systemImage: "trash")
                }
            }
            if weave.category != .workspace {
                Button {
                    Task { await runtime.setWeaveHidden(weave.weaveId, hidden: !weave.isHidden) }
                } label: {
                    Label(weave.isHidden ? "Unhide" : "Hide", systemImage: weave.isHidden ? "eye" : "eye.slash")
                }
                .tint(.indigo)
            }
        }
        .swipeActions(edge: .leading, allowsFullSwipe: false) {
            if weave.category != .workspace {
                Button {
                    Task { await runtime.setWeavePaused(weave.weaveId, paused: !weave.isPaused) }
                } label: {
                    Label(weave.isPaused ? "Resume" : "Pause", systemImage: weave.isPaused ? "play.fill" : "pause.fill")
                }
                .tint(weave.isPaused ? .green : .orange)
            }
        }
        .contextMenu {
            if weave.category != .workspace {
                Button {
                    Task { await runtime.setWeavePaused(weave.weaveId, paused: !weave.isPaused) }
                } label: {
                    Label(weave.isPaused ? "Resume Weave" : "Pause Weave", systemImage: weave.isPaused ? "play" : "pause")
                }
                Button {
                    Task { await runtime.setWeaveHidden(weave.weaveId, hidden: !weave.isHidden) }
                } label: {
                    Label(weave.isHidden ? "Unhide Weave" : "Hide Weave", systemImage: weave.isHidden ? "eye" : "eye.slash")
                }
            }
            if weave.isDeletable {
                Divider()
                Button(role: .destructive) {
                    pendingDeleteWeave = weave
                } label: {
                    Label("Delete Weave", systemImage: "trash")
                }
            }
        }
    }
}

/// Starter Weaves gallery (`batteries.kcats`) allowing one-tap installation.
public struct StarterWeavesSheet: View {
    @Bindable var runtime: SubverseRuntime
    @Environment(\.dismiss) private var dismiss

    public init(runtime: SubverseRuntime) {
        self.runtime = runtime
    }

    public var body: some View {
        NavigationStack {
            List(runtime.starterWeaves, id: \.batteryId) { starter in
                HStack(alignment: .top, spacing: 12) {
                    Text(starter.icon.isEmpty ? "🧶" : starter.icon)
                        .font(.title2)
                    VStack(alignment: .leading, spacing: 4) {
                        Text(starter.title)
                            .font(.headline)
                        if !starter.description.isEmpty {
                            Text(starter.description)
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                        }
                    }
                    Spacer()
                    if starter.installed {
                        Label("Installed", systemImage: "checkmark.circle.fill")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.green)
                    } else {
                        Button("Enable") {
                            Task { await runtime.enableBatteryWeave(starter.batteryId) }
                        }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.small)
                    }
                }
                .padding(.vertical, 4)
            }
            .navigationTitle("Starter Weaves")
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
        .frame(minWidth: 380, minHeight: 400)
        .onAppear { runtime.refreshWeaves() }
    }
}
