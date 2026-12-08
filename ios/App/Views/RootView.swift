import SplitGridKit
import SwiftUI

struct RootView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        switch model.authPhase {
        case .unknown:
            ProgressView()
        case .signedOut:
            LoginView()
        case .signedIn, .dev:
            MainStack()
        }
    }
}

struct MainStack: View {
    @Environment(AppModel.self) private var model
    @State private var showSettings = false

    var body: some View {
        @Bindable var model = model
        NavigationStack(path: $model.path) {
            WindowsView(showSettings: $showSettings)
                .withConnectionBanner()
                .navigationDestination(for: Route.self) { route in
                    Group {
                        switch route {
                        case .window(let pid): WindowView(producerId: pid)
                        case .workspace(let pid, let wid): WorkspaceView(producerId: pid, workspaceId: wid)
                        case .session(let sel): ChatView(sel: sel).id(sel)
                        }
                    }
                    .withConnectionBanner()
                }
        }
        .onChange(of: model.path) { _, _ in model.pathChanged() }
        .sheet(isPresented: $showSettings) { SettingsView() }
        .onChange(of: model.debugPresent) { _, what in
            if what == "settings" {
                showSettings = true
                model.debugPresent = nil
            }
        }
    }
}

extension View {
    /// Shows the connection banner under the navigation bar of each screen (an inset on the whole stack would sit
    /// under the bar's buttons).
    func withConnectionBanner() -> some View {
        safeAreaInset(edge: .top, spacing: 0) { ConnectionBanner() }
    }
}
