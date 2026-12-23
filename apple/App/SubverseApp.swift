import SwiftUI
import SubverseKit

@main
struct SubverseApp: App {
    @Environment(\.scenePhase) private var scenePhase
    @State private var runtime = SubverseRuntime()

    var body: some Scene {
        WindowGroup {
            SubverseSmokeView(runtime: runtime)
                .task {
                    runtime.bootIfNeeded()
                }
        }
        .onChange(of: scenePhase) { _, newPhase in
            runtime.setAppForeground(newPhase == .active)
        }
    }
}
