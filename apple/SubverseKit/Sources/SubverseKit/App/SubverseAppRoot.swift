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
    @State private var showQrIntroSheet = false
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
        .sheet(isPresented: $showQrIntroSheet) {
            QrIntroSheet(runtime: runtime)
        }
        .onOpenURL { url in
            runtime.handleIncomingURL(url)
        }
        #if os(iOS)
        .onChange(of: runtime.selectedWeaveId) { _, newId in
            if horizontalSizeClass == .compact, let newId, compactPath.last != newId {
                compactPath = [newId]
            }
        }
        #endif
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
                    Button {
                        showQrIntroSheet = true
                    } label: {
                        Image(systemName: "qrcode")
                    }
                    .help("Introduce In Person (QR)")
                    PersonaBadgeButton(runtime: runtime) {
                        showPersonaSheet = true
                    }
                }
            }
        } detail: {
            if let weave = runtime.selectedWeave {
                WeaveDetailView(runtime: runtime, weave: weave)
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
                    HStack(spacing: 12) {
                        Button {
                            showQrIntroSheet = true
                        } label: {
                            Image(systemName: "qrcode")
                        }
                        PersonaBadgeButton(runtime: runtime) {
                            showPersonaSheet = true
                        }
                    }
                }
            }
            .navigationDestination(for: String.self) { wid in
                if let weave = runtime.weaves.first(where: { $0.weaveId == wid }) {
                    WeaveDetailView(runtime: runtime, weave: weave)
                } else {
                    ContentUnavailableView("Weave Not Found", systemImage: "questionmark.circle")
                }
            }
        }
    }
    #endif
}
