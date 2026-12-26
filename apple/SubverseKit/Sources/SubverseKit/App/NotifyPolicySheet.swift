import SwiftUI
@preconcurrency import SubverseCoreFFI

/// Per-weave `notify.kcats` notification predicate editor & live dry-run tester
/// (`setWeaveNotifyPolicy` + `testWeaveNotifyPolicy`).
public struct WeaveNotifyPolicySheet: View {
    @Bindable var runtime: SubverseRuntime
    public let weave: WeaveSummary

    @Environment(\.dismiss) private var dismiss
    @State private var predicateText: String
    @State private var testReport: NotifyTestReport?
    @State private var errorMessage: String?
    @State private var isSaving: Bool = false

    private static let presets: [(label: String, predicate: String)] = [
        ("All Inbound (✅)", "✅"),
        ("Muted (🔳)", "🔳"),
        ("Urgent Only", "[urgent] 🔍 [✅] ="),
        ("Documents Only", "[type] 🔍 [\"Document\"] =")
    ]

    public init(runtime: SubverseRuntime, weave: WeaveSummary) {
        self.runtime = runtime
        self.weave = weave
        self._predicateText = State(initialValue: weave.notifyPredicate)
    }

    public var body: some View {
        NavigationStack {
            Form {
                Section {
                    HStack {
                        Text("Current Policy")
                        Spacer()
                        Text(weave.notifyInherited ? "Default (Inherited)" : "Custom Override")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(weave.notifyInherited ? Color.secondary : Color.accentColor)
                    }
                    Text("Sandboxed `kcats` predicate evaluated on each inbound item in **\(weave.title)**. Push `✅` to notify or `🔳` to stay silent.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }

                Section("Quick Presets") {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(Self.presets, id: \.label) { preset in
                                Button(preset.label) {
                                    predicateText = preset.predicate
                                    runDryTest()
                                }
                                .buttonStyle(.bordered)
                                .controlSize(.small)
                            }
                        }
                        .padding(.vertical, 2)
                    }
                }

                Section("kcats Notify Predicate") {
                    TextField("e.g. ✅ or 🔳", text: $predicateText, axis: .vertical)
                        .font(.body.monospaced())
                        .lineLimit(2...5)
                        #if os(iOS)
                        .textInputAutocapitalization(.never)
                        #endif
                        .autocorrectionDisabled()

                    Button {
                        runDryTest()
                    } label: {
                        Label("Test Against Recent Items", systemImage: "checkmark.shield")
                    }
                }

                if let report = testReport {
                    Section("Dry-Run Test Result") {
                        if report.valid {
                            Label(
                                "Valid — matched \(report.matchedCount) of \(report.totalTested) recent items",
                                systemImage: "checkmark.circle.fill"
                            )
                            .foregroundStyle(.green)
                            .font(.subheadline)
                            if !report.canonicalPredicate.isEmpty {
                                Text("Canonical: \(report.canonicalPredicate)")
                                    .font(.caption.monospaced())
                                    .foregroundStyle(.secondary)
                            }
                        } else {
                            Label(
                                report.errorMessage ?? "Invalid predicate",
                                systemImage: "xmark.octagon.fill"
                            )
                            .foregroundStyle(.red)
                            .font(.caption)
                        }
                    }
                }

                if !weave.notifyInherited {
                    Section {
                        Button("Reset to Default Inherited Policy", role: .destructive) {
                            savePolicy(predicate: nil)
                        }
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
            .navigationTitle("Notifications · \(weave.title)")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save") {
                        let clean = predicateText.trimmingCharacters(in: .whitespacesAndNewlines)
                        savePolicy(predicate: clean.isEmpty ? nil : clean)
                    }
                    .disabled(isSaving)
                }
            }
        }
        .frame(minWidth: 440, minHeight: 420)
    }

    private func runDryTest() {
        let pred = predicateText.trimmingCharacters(in: .whitespacesAndNewlines)
        Task {
            testReport = await runtime.testWeaveNotifyPolicyAsync(weaveId: weave.weaveId, predicate: pred)
        }
    }

    private func savePolicy(predicate: String?) {
        isSaving = true
        errorMessage = nil
        Task {
            let err = await runtime.setWeaveNotifyPolicyAsync(weaveId: weave.weaveId, predicate: predicate)
            isSaving = false
            if let err {
                errorMessage = err
            } else {
                dismiss()
            }
        }
    }
}
