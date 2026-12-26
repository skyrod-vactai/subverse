import SwiftUI
@preconcurrency import SubverseCoreFFI

/// Searchable Command History sheet allowing one-tap reload into composer or immediate re-run.
public struct HistorySheetView: View {
    @Bindable var runtime: SubverseRuntime
    public let onLoadSource: (String) -> Void
    public let onRunSource: (String) -> Void
    @Environment(\.dismiss) private var dismiss

    @State private var filterText: String = ""

    public init(
        runtime: SubverseRuntime,
        onLoadSource: @escaping (String) -> Void,
        onRunSource: @escaping (String) -> Void
    ) {
        self.runtime = runtime
        self.onLoadSource = onLoadSource
        self.onRunSource = onRunSource
    }

    private var filteredHistory: [HistoryEntry] {
        let reversed = Array(runtime.commandHistory.reversed())
        let q = filterText.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return reversed }
        return reversed.filter {
            $0.kcatsSource.lowercased().contains(q) || $0.actionLabel.lowercased().contains(q)
        }
    }

    public var body: some View {
        NavigationStack {
            Group {
                if filteredHistory.isEmpty {
                    ContentUnavailableView(
                        "No Command History Yet",
                        systemImage: "clock.arrow.circlepath",
                        description: Text("Every UI tap and kcats evaluation records its real kcats expression here.")
                    )
                } else {
                    List(Array(filteredHistory.enumerated()), id: \.offset) { _, entry in
                        HStack(alignment: .top, spacing: 10) {
                            VStack(alignment: .leading, spacing: 4) {
                                if !entry.actionLabel.isEmpty {
                                    Text(entry.actionLabel)
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(.secondary)
                                }
                                Text(entry.kcatsSource)
                                    .font(.callout.monospaced())
                                    .textSelection(.enabled)
                            }
                            Spacer()
                            Button("Edit") {
                                onLoadSource(entry.kcatsSource)
                                dismiss()
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)

                            Button {
                                onRunSource(entry.kcatsSource)
                                dismiss()
                            } label: {
                                Image(systemName: "play.fill")
                            }
                            .buttonStyle(.borderedProminent)
                            .controlSize(.small)
                        }
                        .padding(.vertical, 3)
                    }
                }
            }
            .searchable(text: $filterText, prompt: "Filter history")
            .navigationTitle("Command History")
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
        .frame(minWidth: 420, minHeight: 420)
        .onAppear { runtime.refreshHistory() }
    }
}

private struct StarterExpression: Identifiable {
    var id: String { code }
    let code: String
    let summary: String
}

private let workspaceStarterExpressions: [StarterExpression] = [
    StarterExpression(code: "node", summary: "Inspect node action pipes (streams, weaves, personas, follow, notify)"),
    StarterExpression(code: "schemas graph-query", summary: "Browse all loaded graph_node schemas"),
    StarterExpression(code: "photos trusted graph-query", summary: "Query trusted photos in subverse.db"),
    StarterExpression(code: "contacts trusted graph-query", summary: "Query trusted contacts"),
    StarterExpression(code: "identity graph-query", summary: "Inspect local identity records"),
    StarterExpression(code: "peers", summary: "Show connected P2P mesh peers"),
]

/// `?` REPL Help sheet matching Android's `WorkspaceHelpDialog` + iPad/macOS keyboard & drag-drop reference.
public struct WorkspaceHelpSheet: View {
    @Bindable var runtime: SubverseRuntime
    public let onRunExpression: (String) -> Void
    public let onLoadExpression: (String) -> Void
    public let onOpenQrIntro: () -> Void
    @Environment(\.dismiss) private var dismiss

    public init(
        runtime: SubverseRuntime,
        onRunExpression: @escaping (String) -> Void,
        onLoadExpression: @escaping (String) -> Void,
        onOpenQrIntro: @escaping () -> Void
    ) {
        self.runtime = runtime
        self.onRunExpression = onRunExpression
        self.onLoadExpression = onLoadExpression
        self.onOpenQrIntro = onOpenQrIntro
    }

    public var body: some View {
        NavigationStack {
            List {
                Section("Personal Workspace · kcats REPL") {
                    Text("Private kcats REPL over local subverse.db (\(runtime.schemaCount) schemas loaded). Evaluated values push onto your Global Stack (ToS = #0 on the left).")
                        .font(.footnote)
                        .foregroundStyle(.secondary)

                    Label("Tap a word chip to run it (when draft is empty) or insert it into your draft.", systemImage: "hand.tap")
                        .font(.caption)
                    Label("Long-press (or hover/right-click on iPad & Mac) any word chip to inspect its [spec], stack checks, and examples.", systemImage: "info.circle")
                        .font(.caption)
                    Label("Type prefixes or English aliases (e.g. map, get, len) for live emoji completions.", systemImage: "sparkles")
                        .font(.caption)
                    Label("Drag stack pills onto container pills (📮) or onto weaves in the sidebar—or toggle Edit Mode for tap-to-reorder gaps.", systemImage: "hand.draw")
                        .font(.caption)
                    Label("Hardware keyboard: Return runs/sends, Shift+Return inserts newline, Tab cycles completions, ↑/↓ browses history, [ and \" auto-pair.", systemImage: "keyboard")
                        .font(.caption)
                }

                Section("Starter Expressions") {
                    ForEach(workspaceStarterExpressions) { expr in
                        HStack {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(expr.code)
                                    .font(.callout.monospaced().weight(.semibold))
                                    .foregroundStyle(.tint)
                                Text(expr.summary)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            Spacer()
                            Button("Edit") {
                                onLoadExpression(expr.code)
                                dismiss()
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)

                            Button("Run") {
                                onRunExpression(expr.code)
                                dismiss()
                            }
                            .buttonStyle(.borderedProminent)
                            .controlSize(.small)
                        }
                    }
                }

                Section {
                    Button {
                        dismiss()
                        onOpenQrIntro()
                    } label: {
                        Label("Introduce Contact via QR", systemImage: "qrcode")
                    }
                }
            }
            .navigationTitle("kcats Workbench Help")
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Close") { dismiss() }
                }
            }
        }
        .frame(minWidth: 440, minHeight: 480)
    }
}
