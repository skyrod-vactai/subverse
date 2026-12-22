import SwiftUI

@main
struct SubverseApp: App {
    @StateObject private var runtime = SubverseRuntime.shared
    @Environment(\.scenePhase) private var scenePhase

    init() {
        SubverseRuntime.registerBackgroundTasks()
    }

    var body: some Scene {
        WindowGroup {
            RootWorkbenchView()
                .environmentObject(runtime)
                .task {
                    await runtime.bootIfNeeded()
                }
                .onChange(of: scenePhase) { _, newPhase in
                    runtime.handleScenePhase(newPhase)
                }
        }
    }
}
