import Combine
import SplitGridKit
import SwiftUI
import UIKit

struct RootView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        Group {
            switch model.authPhase {
            case .unknown:
                ProgressView()
            case .signedOut:
                LoginView()
            case .signedIn, .dev:
                MainTabs()
            }
        }
        .background(Color.sgBackground.ignoresSafeArea())
        .onAppear { applyAppearance(model.settings.appearance) }
        .onChange(of: model.settings.appearance) { _, a in applyAppearance(a) }
    }
}

/// Sets the theme on every window, sheets included (`preferredColorScheme(nil)` does not reliably go back to the
/// system's once a scheme was set).
@MainActor func applyAppearance(_ a: Appearance) {
    let style: UIUserInterfaceStyle = switch a {
    case .system: .unspecified
    case .light: .light
    case .dark: .dark
    }
    for case let scene as UIWindowScene in UIApplication.shared.connectedScenes {
        for w in scene.windows { w.overrideUserInterfaceStyle = style }
    }
}

/// Home (recent sessions), Devices (windows by Mac) and Settings. Home and Devices each keep their own stack.
struct MainTabs: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        // Switching to Home or Devices shows that tab's first screen (Recent, the device list), even when it was left
        // inside a workspace or a session; a tap on the tab already shown pops its stack too (the system's own).
        // Only a real switch: the tab bar also calls this with the tab the app just set (a notification opening a
        // session on Home), and that stack must stay.
        let tab = Binding<AppTab>(
            get: { model.tab },
            set: { t in
                guard t != model.tab else { return }
                switch t {
                case .home: model.homePath = []
                case .devices: model.devicesPath = []
                case .settings: break
                }
                model.tab = t
            })
        TabView(selection: tab) {
            Tab("Home", systemImage: "house", value: AppTab.home) {
                NavigationStack(path: $model.homePath) {
                    HomeView().routes()
                }
            }
            .badge(model.totalWaiting)
            Tab("Devices", systemImage: "laptopcomputer", value: AppTab.devices) {
                NavigationStack(path: $model.devicesPath) {
                    WindowsView().routes()
                }
            }
            Tab("Settings", systemImage: "gearshape", value: AppTab.settings) {
                SettingsView(inSheet: false)
            }
        }
        .alert("Couldn't change the mute", isPresented: Binding(get: { model.muteError != nil }, set: { if !$0 { model.muteError = nil } })) {
            Button("OK") { model.muteError = nil }
        } message: {
            Text(model.muteError ?? "")
        }
        .onChange(of: model.homePath) { _, _ in model.pathChanged() }
        .onChange(of: model.devicesPath) { _, _ in model.pathChanged() }
        .onChange(of: model.tab) { _, _ in model.pathChanged() }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in
            withAnimation(.snappy) { model.keyboardShown = true }
        }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in
            withAnimation(.snappy) { model.keyboardShown = false }
        }
    }
}

extension View {
    /// The screens a stack can push, each with the connection banner.
    func routes() -> some View {
        withConnectionBanner()
            .navigationDestination(for: Route.self) { route in
                Group {
                    switch route {
                    case .window(let pid): WindowView(producerId: pid)
                    case .workspace(let pid, let wid): WorkspaceView(producerId: pid, workspaceId: wid)
                    case .session(let sel): ChatView(sel: sel).id(sel)
                    case .ssh(let pid, let paneId): SshTerminalView(producerId: pid, paneId: paneId).id("\(pid)\n\(paneId)")
                    case .browser(let pid, let paneId): BrowserMirrorView(producerId: pid, paneId: paneId).id("\(pid)\n\(paneId)")
                    }
                }
                .withConnectionBanner()
            }
    }

    /// Shows the connection banner under the navigation bar of each screen (an inset on the whole stack would sit
    /// under the bar's buttons).
    func withConnectionBanner() -> some View {
        safeAreaInset(edge: .top, spacing: 0) { ConnectionBanner() }
    }

    /// A screen in SplitGrid's colors: its background (lists and forms too) and its navigation bar.
    func sgScreen() -> some View {
        scrollContentBackground(.hidden)
            .background(Color.sgBackground.ignoresSafeArea())
            .toolbarBackground(Color.sgBackground, for: .navigationBar, .tabBar)
    }

    /// On a screen's scroll view: the tab bar hides while the person scrolls and shows again at the end of the
    /// list (a list that fits keeps it); the keyboard hides it too.
    func tabBarOnScroll() -> some View { modifier(TabBarOnScroll()) }

    /// [`tabBarOnScroll`] only when `on` (a screen also shown outside the tabs).
    @ViewBuilder func tabBarOnScroll(when on: Bool) -> some View {
        if on { tabBarOnScroll() } else { self }
    }
}

extension Color {
    /// SplitGrid's background (#141414) and raised surface (#1e1e1e), as in Lite and on splitgrid.dev.
    static let sgBackground = Color("Background")
    static let sgSurface = Color("Surface")
}

struct TabBarOnScroll: ViewModifier {
    @Environment(AppModel.self) private var model
    @State private var dragging = false
    @State private var dragStart: CGFloat?

    func body(content: Content) -> some View {
        content
            .onScrollPhaseChange { _, phase in
                dragging = phase == .interacting
                if !dragging { dragStart = nil }
            }
            .onScrollGeometryChange(for: ScrollSpot.self) { g in
                ScrollSpot(y: g.contentOffset.y, atEnd: g.visibleRect.maxY >= g.contentSize.height - 40)
            } action: { _, spot in
                if spot.atEnd {
                    if model.scrollHidesTabBar { withAnimation(.snappy) { model.scrollHidesTabBar = false } }
                } else if dragging {
                    // Only the person's own drag hides it (not the bounce after the bar came back), and only once
                    // it moved a little.
                    let start = dragStart ?? spot.y
                    dragStart = start
                    if abs(spot.y - start) > 12 && !model.scrollHidesTabBar { withAnimation(.snappy) { model.scrollHidesTabBar = true } }
                }
            }
            .toolbar(model.tabBarHidden ? .hidden : .visible, for: .tabBar)
    }
}

struct ScrollSpot: Equatable {
    var y: CGFloat
    var atEnd: Bool
}
