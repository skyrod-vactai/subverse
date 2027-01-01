import SwiftUI
@preconcurrency import SubverseCoreFFI

/// Quiet header reception indicator reflecting online/direct/relay/LAN/metered status.
public struct ReceptionBarsButton: View {
    @Bindable var runtime: SubverseRuntime
    let action: () -> Void

    public init(runtime: SubverseRuntime, action: @escaping () -> Void) {
        self.runtime = runtime
        self.action = action
    }

    public var body: some View {
        let online = runtime.networkState.online
        let mesh = runtime.meshStatus
        let connectedCount = mesh?.connectedPeers.count ?? 0
        let relayCount = mesh?.activeRelaysForUs.count ?? 0
        let isDirect = mesh?.isDirectReachable ?? false
        let lanCount = mesh?.lanPeerCount ?? 0
        let hasMeshPeers = connectedCount > 0 || relayCount > 0 || lanCount > 0

        let statusColor: Color = {
            if !online { return .red }
            if !hasMeshPeers { return .orange }
            if isDirect || relayCount > 0 { return .green }
            if lanCount > 0 { return .yellow }
            return .orange
        }()

        let barsIcon: String = {
            if !online { return "wifi.slash" }
            if runtime.networkState.metered { return "antenna.radiowaves.left.and.right" }
            return "dot.radiowaves.left.and.right"
        }()

        Button(action: action) {
            HStack(spacing: 5) {
                Circle()
                    .fill(statusColor)
                    .frame(width: 8, height: 8)
                Image(systemName: barsIcon)
                    .font(.callout)
                #if os(macOS)
                Text(mesh?.reachabilityLabel ?? (online ? "Connecting…" : "Offline"))
                    .font(.caption.weight(.medium))
                #endif
            }
        }
        .help(mesh?.reachabilityLabel ?? "Network Status")
    }
}

/// Minimal Network Status sheet matching Desktop's Network drawer & Android's Network dialog:
/// reachability summary, active relays, bandwidth donation readout, 10s sync feed, and collapsible Bootstrap Relays.
public struct NetworkStatusSheet: View {
    @Bindable var runtime: SubverseRuntime
    @Environment(\.dismiss) private var dismiss

    @State private var showBootstrapRelays: Bool = false
    @State private var newRelayAddr: String = ""
    @State private var relayError: String?

    public init(runtime: SubverseRuntime) {
        self.runtime = runtime
    }

    public var body: some View {
        NavigationStack {
            List {
                if let mesh = runtime.meshStatus {
                    Section("Reachability") {
                        LabeledContent("Status", value: mesh.reachabilityLabel)
                        LabeledContent("Network") {
                            let net = runtime.networkState
                            let kindLabel = net.kind?.capitalized ?? "Offline"
                            Text(net.metered ? "\(kindLabel) (Metered)" : kindLabel)
                        }
                        LabeledContent("NAT", value: mesh.natStatus)
                        LabeledContent("Connected Peers", value: "\(mesh.connectedPeers.count)")
                        if mesh.lanPeerCount > 0 {
                            LabeledContent("LAN Peers", value: "\(mesh.lanPeerCount)")
                        }
                        LabeledContent("Peer ID") {
                            HStack(spacing: 6) {
                                Text(mesh.peerId)
                                    .font(.caption.monospaced())
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                                    .textSelection(.enabled)
                                Button {
                                    PlatformClipboard.copy(mesh.peerId)
                                    runtime.showToast("Copied Peer ID")
                                } label: {
                                    Image(systemName: "doc.on.doc")
                                }
                                .buttonStyle(.borderless)
                            }
                        }
                    }

                    Section("Active Relays (\(mesh.activeRelaysForUs.count)/\(mesh.targetRelaysForUs))") {
                        if mesh.activeRelaysForUs.isEmpty {
                            Text("No active circuit relays reserved yet.")
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                        } else {
                            ForEach(Array(mesh.activeRelaysForUs.enumerated()), id: \.offset) { _, relay in
                                HStack {
                                    Image(systemName: relay.confirmed ? "checkmark.circle.fill" : "clock")
                                        .foregroundStyle(relay.confirmed ? .green : .orange)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(relay.hostLabel)
                                            .font(.callout.monospaced())
                                        Text(relay.transport)
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                    }
                                    Spacer()
                                    if let rtt = relay.rttMs {
                                        Text("\(rtt) ms")
                                            .font(.caption.monospacedDigit())
                                            .foregroundStyle(.secondary)
                                    }
                                }
                            }
                        }
                    }

                    Section("Bandwidth Donation") {
                        LabeledContent("Relay Role", value: mesh.relayRole)
                        LabeledContent("Relaying For Others", value: "\(mesh.relayingForOthersPeers) peers · \(mesh.relayingForOthersCircuits) circuits")
                        if let pause = mesh.relayPauseReason, !pause.isEmpty {
                            LabeledContent("Paused", value: pause)
                        }
                    }

                    Section("Recent Syncs (Last 10s)") {
                        if mesh.recentSyncs.isEmpty {
                            Text("Idle — no transfers in the last 10 seconds.")
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                        } else {
                            ForEach(Array(mesh.recentSyncs.enumerated()), id: \.offset) { _, sync in
                                HStack {
                                    Image(systemName: sync.direction == "out" ? "arrow.up.circle" : "arrow.down.circle")
                                        .foregroundStyle(sync.direction == "out" ? .blue : .green)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(sync.label)
                                            .font(.callout)
                                        Text(sync.detail)
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                    }
                                    Spacer()
                                    Text("\(sync.ageSecs)s ago")
                                        .font(.caption2.monospacedDigit())
                                        .foregroundStyle(.secondary)
                                }
                            }
                        }
                    }
                }

                Section {
                    DisclosureGroup("Bootstrap Relays (\(runtime.savedRelays.count))", isExpanded: $showBootstrapRelays) {
                        ForEach(runtime.savedRelays, id: \.self) { addr in
                            HStack {
                                Text(addr)
                                    .font(.caption.monospaced())
                                    .lineLimit(2)
                                    .textSelection(.enabled)
                                Spacer()
                                Button(role: .destructive) {
                                    Task { await runtime.removeSavedRelay(addr) }
                                } label: {
                                    Image(systemName: "trash")
                                }
                                .buttonStyle(.borderless)
                            }
                        }

                        HStack {
                            TextField("/dns6/.../tcp/41017", text: $newRelayAddr)
                                .font(.caption.monospaced())
                                .textFieldStyle(.roundedBorder)
                            Button("Add") {
                                relayError = nil
                                let addr = newRelayAddr
                                Task {
                                    let out = await runtime.connectRelay(addr)
                                    if let out, out.ok {
                                        newRelayAddr = ""
                                    } else {
                                        relayError = out?.errorMessage ?? "Failed connecting relay"
                                    }
                                }
                            }
                            .buttonStyle(.borderedProminent)
                            .controlSize(.small)
                            .disabled(newRelayAddr.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        }

                        if let relayError {
                            Text(relayError)
                                .font(.caption)
                                .foregroundStyle(.red)
                        }
                    }
                }
            }
            .navigationTitle("Network Status")
            .toolbar {
                ToolbarItem(placement: .automatic) {
                    Button {
                        runtime.refreshMesh()
                    } label: {
                        Label("Refresh", systemImage: "arrow.clockwise")
                    }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                }
            }
        }
        .frame(minWidth: 380, minHeight: 460)
        .onAppear { runtime.refreshMesh() }
    }
}
