import SwiftUI
import SubverseKit

@main
struct SubverseApp: App {
    @Environment(\.scenePhase) private var scenePhase
    @State private var runtime = SubverseRuntime()

    var body: some Scene {
        WindowGroup {
            SubverseAppRoot(runtime: runtime)
                .task {
                    runtime.bootIfNeeded()
                }
        }
        #if os(macOS)
        .defaultSize(width: 1080, height: 740)
        .commands {
            CommandGroup(after: .appSettings) {
                Button("Refresh Mesh & Weaves") {
                    runtime.refreshAll()
                }
                .keyboardShortcut("r", modifiers: [.command, .shift])
            }
        }
        #endif
        .onChange(of: scenePhase) { _, newPhase in
            runtime.setAppForeground(newPhase == .active)
        }
    }
}
