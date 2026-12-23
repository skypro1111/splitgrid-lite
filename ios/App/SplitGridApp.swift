import SplitGridKit
import SwiftUI

@main
struct SplitGridApp: App {
    @UIApplicationDelegateAdaptor(AppDelegate.self) private var appDelegate
    @State private var model = AppModel()
    @Environment(\.scenePhase) private var scenePhase

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(model)
                .task {
                    #if DEBUG
                        model.debugScript = DebugScript.fromLaunchArguments()
                    #endif
                    model.start()
                }
                .onOpenURL { model.openLink($0) }
                .onChange(of: scenePhase) { _, phase in model.scenePhaseChanged(active: phase == .active) }
                .onChange(of: model.totalWaiting) { _, n in model.notifier.setBadge(n) }
        }
    }
}
