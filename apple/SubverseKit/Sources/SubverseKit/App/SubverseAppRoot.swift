import SwiftUI
@preconcurrency import SubverseCoreFFI

/// Adaptive root shell for Subverse on iOS, iPadOS, and macOS:
/// - Full-screen `OnboardingFlowView` while `onboardingStatus.stage != .ready`
/// - `NavigationSplitView` on wide screens (iPad / macOS)
/// - `NavigationStack` on compact screens (iPhone)
public struct SubverseAppRoot: View {
    @Bindable var runtime: SubverseRuntime
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass

    @State private var showNetworkSheet = false
    @State private var showPersonaSheet = false
    @State private var showStarterWeaves = false
    @State private var compactPath: [String] = []

    public init(runtime: SubverseRuntime) {
        self.runtime = runtime
    }

    private var isOnboardingComplete: Bool {
        if case .ready = runtime.onboardingStatus?.stage {
            return true
        }
        return false
    }

    public var body: some View {
        Group {
            if let error = runtime.bootError {
                ContentUnavailableView(
                    "Unable to Start Subverse",
                    systemImage: "exclamationmark.triangle",
                    description: Text(error)
                )
            } else if !runtime.isReady {
                ProgressView("Starting SubverseNode…")
            } else if !isOnboardingComplete {
                OnboardingFlowView(runtime: runtime)
            } else {
                mainShell
            }
        }
        .preferredColorScheme(runtime.appearanceMode.colorScheme)
        .sheet(isPresented: $showNetworkSheet) {
            NetworkStatusSheet(runtime: runtime)
        }
        .sheet(isPresented: $showPersonaSheet) {
            PersonaIdentitySheet(runtime: runtime)
        }
        .sheet(isPresented: $showStarterWeaves) {
            StarterWeavesSheet(runtime: runtime)
        }
        .overlay(alignment: .bottom) {
            if let toast = runtime.bannerToast {
                Text(toast)
                    .font(.footnote.weight(.medium))
                    .padding(.horizontal, 14)
                    .padding(.vertical, 8)
                    .background(.ultraThinMaterial, in: Capsule())
                    .shadow(radius: 4)
                    .padding(.bottom, 16)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }
        }
        .animation(.easeInOut(duration: 0.2), value: runtime.bannerToast)
    }

    @ViewBuilder
    private var mainShell: some View {
        #if os(macOS)
        wideSplitShell
        #else
        if horizontalSizeClass == .compact {
            compactStackShell
        } else {
            wideSplitShell
        }
        #endif
    }

    private var wideSplitShell: some View {
        NavigationSplitView {
            WeavesSidebarView(
                runtime: runtime,
                onSelectWeave: { wid in
                    runtime.selectWeave(wid)
                },
                onOpenStarterWeaves: { showStarterWeaves = true }
            )
            .toolbar {
                ToolbarItemGroup(placement: .automatic) {
                    ReceptionBarsButton(runtime: runtime) {
                        showNetworkSheet = true
                    }
                    PersonaBadgeButton(runtime: runtime) {
                        showPersonaSheet = true
                    }
                }
            }
        } detail: {
            if let weave = runtime.selectedWeave {
                WeaveShellDetailView(runtime: runtime, weave: weave)
            } else {
                ContentUnavailableView(
                    "Select a Weave",
                    systemImage: "bubble.left.and.bubble.right",
                    description: Text("Choose your Personal Workspace or a conversation from the sidebar.")
                )
            }
        }
    }

    #if os(iOS)
    private var compactStackShell: some View {
        NavigationStack(path: $compactPath) {
            WeavesSidebarView(
                runtime: runtime,
                onSelectWeave: { wid in
                    runtime.selectWeave(wid)
                    compactPath = [wid]
                },
                onOpenStarterWeaves: { showStarterWeaves = true }
            )
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    ReceptionBarsButton(runtime: runtime) {
                        showNetworkSheet = true
                    }
                }
                ToolbarItem(placement: .topBarTrailing) {
                    PersonaBadgeButton(runtime: runtime) {
                        showPersonaSheet = true
                    }
                }
            }
            .navigationDestination(for: String.self) { wid in
                if let weave = runtime.weaves.first(where: { $0.weaveId == wid }) {
                    WeaveShellDetailView(runtime: runtime, weave: weave)
                } else {
                    ContentUnavailableView("Weave Not Found", systemImage: "questionmark.circle")
                }
            }
        }
    }
    #endif
}

/// Milestone 1 active weave view (Milestone 2 adds full 23-variant `UiTree` & scoped drill-down;
/// Milestone 3 adds the full Stack Workbench & `kcats` IDE ergonomics).
public struct WeaveShellDetailView: View {
    @Bindable var runtime: SubverseRuntime
    let weave: WeaveSummary

    @State private var composerText: String = ""
    @State private var replMode: Bool = false
    @State private var inspectedProgram: String?

    public init(runtime: SubverseRuntime, weave: WeaveSummary) {
        self.runtime = runtime
        self.weave = weave
    }

    private var isWorkspace: Bool { weave.category == .workspace }

    public var body: some View {
        VStack(spacing: 0) {
            if weave.isPaused {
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

            if let err = runtime.bannerError {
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

            List {
                if !runtime.stackPills.isEmpty && (isWorkspace || replMode) {
                    Section("Global Stack (ToS Left)") {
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
                                    .padding(.vertical, 6)
                                    .background(.quaternary.opacity(0.5), in: Capsule())
                                }
                            }
                            .padding(.vertical, 2)
                        }
                    }
                }

                Section(isWorkspace ? "Workspace Output" : "Timeline (\(runtime.activeWeaveItems.count))") {
                    if runtime.activeWeaveItems.isEmpty {
                        Text(isWorkspace
                             ? "Evaluate kcats expressions below to inspect your local graph and build workflows."
                             : "No items in this weave yet.")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                    } else {
                        ForEach(runtime.activeWeaveItems, id: \.id) { item in
                            Text(summarizeUiTree(item.content))
                                .font(.body)
                                .textSelection(.enabled)
                        }
                    }
                }
            }

            Divider()

            HStack(spacing: 8) {
                if !isWorkspace && weave.hasLocalInput {
                    Button {
                        replMode.toggle()
                    } label: {
                        Image(systemName: replMode ? "terminal.fill" : "bubble.left.fill")
                            .help(replMode ? "Switch to Chat" : "Switch to kcats REPL")
                    }
                    .buttonStyle(.bordered)
                }

                TextField(
                    (isWorkspace || replMode) ? "kcats expression…" : "Message \(weave.title)…",
                    text: $composerText
                )
                .font((isWorkspace || replMode) ? .body.monospaced() : .body)
                .textFieldStyle(.roundedBorder)
                .onSubmit { submitComposer() }

                Button((isWorkspace || replMode) ? "Eval" : "Send") {
                    submitComposer()
                }
                .buttonStyle(.borderedProminent)
                .disabled(composerText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
            .padding(12)
            .background(.bar)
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
                    if !isWorkspace {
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
            .frame(minWidth: 400, minHeight: 320)
        }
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

    private func summarizeUiTree(_ tree: UiTree) -> String {
        guard let root = tree.nodes.first(where: { $0.id == tree.root }) ?? tree.nodes.first else {
            return "(empty)"
        }
        return summarizeKind(root.kind, nodes: tree.nodes)
    }

    private func summarizeKind(_ kind: UiKind, nodes: [UiNode]) -> String {
        switch kind {
        case .text(let value, _): return value
        case .number(let value): return value
        case .bool(let value): return value ? "✅ true" : "🔳 false"
        case .money(let amountDisplay, let currency, _): return "\(amountDisplay) \(currency)"
        case .timestamp(_, let display): return display
        case .message(_, let authorName, _, _, _, let contentNode):
            if let child = nodes.first(where: { $0.id == contentNode }) {
                return "\(authorName): \(summarizeKind(child.kind, nodes: nodes))"
            }
            return authorName
        case .document(_, _, let title, let summary, _, _, _, _, _, _, _, _, _, _):
            return summary.isEmpty ? "📄 \(title)" : "📄 \(title) — \(summary)"
        case .associationCard(let typeLabel, let title, _, _, let description, _):
            return [typeLabel, title, description].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
        case .keyValueCard(let typeLabel, _, let subtitle, _, _, _):
            return [typeLabel, subtitle].compactMap { $0 }.joined(separator: " · ")
        case .fileAttachment(_, let filename, _, _, _, _, _, _, _, _, _):
            return "📎 \(filename)"
        case .image(_, let alt, _, _, _, _):
            return "🖼️ \(alt.isEmpty ? "Image" : alt)"
        case .audio(_, _, let title, _, _, _, _, _, _):
            return "🎙️ \(title.isEmpty ? "Voice Note" : title)"
        case .program(let code):
            return code
        default:
            return "\(kind)"
        }
    }
}
