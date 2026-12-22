import SwiftUI

/// Adaptive iPhone & iPad SwiftUI bootstrap workbench wired directly to `SubverseRuntime`.
/// Serves as the runnable entry scaffold while porting the remaining rich Compose views
/// (`UiNodeRenderer`, `WorkbenchComponents`, `RichViewerComponents`, `OnboardingAndIntroSheets`).
struct RootWorkbenchView: View {
    @EnvironmentObject private var runtime: SubverseRuntime
    @State private var draftInput: String = ""
    @State private var lastEvalError: String?

    var body: some View {
        Group {
            if !runtime.isReady {
                ProgressView("Starting Subverse Node…")
                    .padding()
            } else {
                NavigationSplitView {
                    sidebarList
                } detail: {
                    activeWeaveDetail
                }
            }
        }
    }

    private var sidebarList: some View {
        List(selection: Binding(
            get: { runtime.selectedWeaveId },
            set: { runtime.selectWeave($0) }
        )) {
            Section("Mesh Status") {
                HStack {
                    Circle()
                        .fill(runtime.peerCount > 0 ? Color.green : Color.orange)
                        .frame(width: 9, height: 9)
                    Text(runtime.peerCount == 1 ? "1 peer connected" : "\(runtime.peerCount) peers connected")
                        .font(.subheadline)
                    Spacer()
                    if let nat = runtime.meshStatus?.natStatus {
                        Text(nat)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
            }

            Section("Weaves") {
                ForEach(runtime.weaves.filter { !$0.isHidden }, id: \.weaveId) { weave in
                    NavigationLink(value: weave.weaveId) {
                        VStack(alignment: .leading, spacing: 3) {
                            HStack(spacing: 6) {
                                Text(weave.avatarGlyph)
                                Text(weave.title)
                                    .font(.headline)
                                    .lineLimit(1)
                            }
                            if !weave.preview.isEmpty {
                                Text(weave.preview)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                            }
                        }
                    }
                }
            }
        }
        .navigationTitle("Subverse")
    }

    private var activeWeaveDetail: some View {
        let activeWeave = runtime.weaves.first { $0.weaveId == runtime.selectedWeaveId }
        return VStack(spacing: 0) {
            if let notice = runtime.lastShareNotice {
                Text(notice)
                    .font(.caption)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 6)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color.accentColor.opacity(0.12))
            }

            if !runtime.stackPills.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(runtime.stackPills, id: \.index) { pill in
                            HStack(spacing: 4) {
                                Text("#\(pill.index)")
                                    .font(.caption2.monospaced())
                                    .foregroundStyle(.secondary)
                                Text(pill.typeName)
                                    .font(.caption.bold())
                                Text(pill.summary)
                                    .font(.caption)
                                    .lineLimit(1)
                            }
                            .padding(.horizontal, 10)
                            .padding(.vertical, 6)
                            .background(
                                Capsule()
                                    .fill(Color(
                                        hue: Double(pill.typeHue % 360) / 360.0,
                                        saturation: 0.22,
                                        brightness: 0.92
                                    ))
                            )
                        }
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                }
                Divider()
            }

            Spacer()
            VStack(spacing: 8) {
                Text(activeWeave.map { "\($0.avatarGlyph) \($0.title)" } ?? "Workspace")
                    .font(.title3.bold())
                Text("Core node online · Stack depth \(runtime.stackPills.count)")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                if let err = lastEvalError {
                    Text(err)
                        .font(.caption.monospaced())
                        .foregroundStyle(.red)
                        .multilineTextAlignment(.center)
                        .padding(.horizontal)
                }
            }
            Spacer()

            Divider()
            HStack(spacing: 8) {
                TextField(
                    activeWeave?.weaveId == "workspace" ? "Evaluate kcats…" : "Message or kcats…",
                    text: $draftInput
                )
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .textFieldStyle(.roundedBorder)
                .onSubmit {
                    submitDraft()
                }

                Button("Eval") {
                    submitDraft(forceKcats: true)
                }
                .buttonStyle(.bordered)

                if activeWeave?.hasLocalInput == true && activeWeave?.weaveId != "workspace" {
                    Button("Send") {
                        submitDraft(forceKcats: false)
                    }
                    .buttonStyle(.borderedProminent)
                }
            }
            .padding(12)
        }
        .navigationTitle(activeWeave?.title ?? "Workspace")
        .navigationBarTitleDisplayMode(.inline)
    }

    private func submitDraft(forceKcats: Bool = false) {
        let trimmed = draftInput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        draftInput = ""
        lastEvalError = nil

        let isWorkspace = (runtime.selectedWeaveId ?? "workspace") == "workspace"
        Task {
            if forceKcats || isWorkspace {
                if let outcome = await runtime.evaluateKcats(code: trimmed), !outcome.ok {
                    lastEvalError = outcome.errorMessage ?? "Evaluation failed"
                }
            } else {
                await runtime.sendMessageToActiveWeave(trimmed)
            }
        }
    }
}
