import SplitGridKit
import SwiftUI

/// Home: the sessions that had a prompt or a reply lately, across every window, for switching between them.
struct HomeView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let recent = recentSessions(model.view.producers)
        List {
            if model.mutes.all {
                Section {
                    MutedAllBanner { model.setMutedAll(false) }
                }
            }
            if !recent.isEmpty && !model.outdatedDevices.isEmpty && !model.outdatedBannerDismissed {
                Section {
                    OutdatedLiteBanner(devices: model.outdatedDevices) {
                        model.outdatedBannerDismissed = true
                    }
                }
            }
            ForEach(recent) { r in
                NavigationLink(value: Route.session(Selection(producerId: r.producerId, sessionId: r.session.id))) {
                    RecentRow(r: r, now: model.now.timeIntervalSince1970 * 1000, muted: model.isMuted(r.producerId, r.session))
                }
                .muteActions(muted: model.isMuted(session: r.producerId, r.session.id)) {
                    model.setMuted(session: r.producerId, r.session.id, !model.isMuted(session: r.producerId, r.session.id))
                }
            }
        }
        .overlay {
            if recent.isEmpty && model.connected {
                ContentUnavailableView {
                    Label("No recent sessions", systemImage: "bubble.left.and.bubble.right")
                } description: {
                    Text(model.view.producers.isEmpty
                        ? "Turn on Remote in a SplitGrid Lite window and sign in with the same account."
                        : "Sessions show here once they get a prompt. Start one from Devices.")
                }
            } else if recent.isEmpty {
                ProgressView("Connecting to the relay…")
            }
        }
        .tabBarOnScroll()
        .sgScreen()
        .navigationTitle("Recent")
        .toolbar {
            if model.authPhase == .dev {
                ToolbarItem(placement: .topBarLeading) { Tag(text: "DEV", color: .purple).dynamicTypeSize(...DynamicTypeSize.large) }
            }
            ToolbarItem(placement: .topBarTrailing) {
                MuteButton(muted: model.mutes.all, what: "all notifications") {
                    model.setMutedAll(!model.mutes.all)
                }
            }
        }
    }
}
