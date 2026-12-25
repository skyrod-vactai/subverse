import SwiftUI
import SubverseCoreFFI

/// Milestone 0 smoke-test root view proving `SubverseNode` boots over UniFFI on iOS/iPadOS/macOS.
public struct SubverseSmokeView: View {
    @Bindable var runtime: SubverseRuntime
    @State private var codeDraft: String = "1 2 +"

    public init(runtime: SubverseRuntime) {
        self.runtime = runtime
    }

    public var body: some View {
        NavigationStack {
            List {
                if let error = runtime.bootError {
                    Section("Boot Error") {
                        Text(error)
                            .foregroundStyle(.red)
                            .textSelection(.enabled)
                    }
                } else if !runtime.isReady {
                    Section {
                        ProgressView("Starting SubverseNode…")
                    }
                } else {
                    Section("Identity & Onboarding") {
                        if let id = runtime.publicIdentity {
                            LabeledContent("Display Name", value: id.displayName.isEmpty ? "(Unset)" : id.displayName)
                            LabeledContent("Root Address") {
                                Text(id.address.isEmpty ? "(Unprovisioned)" : id.address)
                                    .font(.caption.monospaced())
                                    .textSelection(.enabled)
                            }
                        }
                        if let status = runtime.onboardingStatus {
                            LabeledContent("Onboarding Stage", value: "\(status.stage)")
                        }
                    }

                    Section("Mesh Status") {
                        if let mesh = runtime.meshStatus {
                            LabeledContent("Reachability", value: mesh.reachabilityLabel)
                            LabeledContent("NAT", value: mesh.natStatus)
                            LabeledContent("Connected Peers", value: "\(mesh.connectedPeers.count)")
                            LabeledContent("Peer ID") {
                                Text(mesh.peerId)
                                    .font(.caption.monospaced())
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                                    .textSelection(.enabled)
                            }
                        }
                        Button("Refresh Status") {
                            runtime.refreshAll()
                        }
                    }

                    Section("kcats Smoke Eval") {
                        HStack {
                            TextField("kcats expression", text: $codeDraft)
                                .font(.body.monospaced())
                                .onSubmit { runtime.evalSmokeKcats(codeDraft) }
                            Button("Run") {
                                runtime.evalSmokeKcats(codeDraft)
                            }
                            .buttonStyle(.borderedProminent)
                        }
                        if let output = runtime.lastEvalOutput {
                            Text(output)
                                .font(.caption.monospaced())
                                .textSelection(.enabled)
                        }
                        if !runtime.stackPills.isEmpty {
                            ScrollView(.horizontal, showsIndicators: false) {
                                HStack(spacing: 8) {
                                    ForEach(runtime.stackPills, id: \.index) { pill in
                                        Text("\(pill.typeName): \(pill.summary)")
                                            .font(.caption.monospaced())
                                            .padding(.horizontal, 8)
                                            .padding(.vertical, 4)
                                            .background(.thinMaterial, in: Capsule())
                                    }
                                }
                            }
                        }
                    }

                    Section("Weaves (\(runtime.weaves.count))") {
                        ForEach(runtime.weaves, id: \.weaveId) { weave in
                            HStack {
                                Text(weave.avatarGlyph)
                                VStack(alignment: .leading) {
                                    Text(weave.title)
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
            }
            .navigationTitle("Subverse")
        }
    }
}
