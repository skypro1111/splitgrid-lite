import SplitGridKit
import SwiftUI

private enum RecentMode: String, CaseIterable {
    case sessions
    case workspaces
}

/// Home: recently active sessions or workspaces across every window, for jumping straight in.
struct HomeView: View {
    @Environment(AppModel.self) private var model
    @AppStorage("sg.recent.mode") private var modeRaw: String = RecentMode.sessions.rawValue

    private var mode: RecentMode {
        RecentMode(rawValue: modeRaw) ?? .sessions
    }

    var body: some View {
        let recent = recentSessions(model.view.producers)
        let workspaces = recentWorkspaces(model.view.producers)
        let isEmpty = mode == .sessions ? recent.isEmpty : workspaces.isEmpty

        VStack(spacing: 0) {
            Picker("Recent view", selection: Binding(
                get: { mode },
                set: { modeRaw = $0.rawValue }
            )) {
                Text("Sessions").tag(RecentMode.sessions)
                Text("Workspaces").tag(RecentMode.workspaces)
            }
            .pickerStyle(.segmented)
            .padding(.horizontal, 16)
            .padding(.top, 6)
            .padding(.bottom, 8)
            .background(Color.sgBackground)

            List {
                if model.mutes.all {
                    Section {
                        MutedAllBanner { model.setMutedAll(false) }
                    }
                }
                if !isEmpty && !model.outdatedDevices.isEmpty && !model.outdatedBannerDismissed {
                    Section {
                        OutdatedLiteBanner(devices: model.outdatedDevices) {
                            model.outdatedBannerDismissed = true
                        }
                    }
                }
                switch mode {
                case .sessions:
                    ForEach(recent) { r in
                        NavigationLink(value: Route.session(Selection(producerId: r.producerId, sessionId: r.session.id))) {
                            RecentRow(r: r, now: model.now.timeIntervalSince1970 * 1000, muted: model.isMuted(r.producerId, r.session))
                        }
                        .muteActions(muted: model.isMuted(session: r.producerId, r.session.id)) {
                            model.setMuted(session: r.producerId, r.session.id, !model.isMuted(session: r.producerId, r.session.id))
                        }
                    }
                case .workspaces:
                    ForEach(workspaces) { w in
                        NavigationLink(value: Route.workspace(producerId: w.producerId, workspaceId: w.workspaceId)) {
                            RecentWorkspaceRow(
                                w: w,
                                now: model.now.timeIntervalSince1970 * 1000,
                                muted: model.isMuted(workspace: w.producerId, w.workspaceId)
                            )
                        }
                        .muteActions(muted: model.isMuted(workspace: w.producerId, w.workspaceId)) {
                            model.setMuted(workspace: w.producerId, w.workspaceId, !model.isMuted(workspace: w.producerId, w.workspaceId))
                        }
                    }
                }
            }
            .overlay {
                if isEmpty && model.connected {
                    if mode == .sessions {
                        ContentUnavailableView {
                            Label("No recent sessions", systemImage: "bubble.left.and.bubble.right")
                        } description: {
                            Text(model.view.producers.isEmpty
                                ? "Turn on Remote in a SplitGrid Lite window and sign in with the same account."
                                : "Sessions show here once they get a prompt. Start one from Devices.")
                        }
                    } else {
                        ContentUnavailableView {
                            Label("No active workspaces", systemImage: "rectangle.stack")
                        } description: {
                            Text(model.view.producers.isEmpty
                                ? "Turn on Remote in a SplitGrid Lite window and sign in with the same account."
                                : "Workspaces with recent sessions, browsers, or SSH appear here.")
                        }
                    }
                } else if isEmpty {
                    ProgressView("Connecting to the relay…")
                }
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

struct RecentWorkspaceRow: View {
    let w: RecentWorkspace
    let now: Double
    var muted = false

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Image(systemName: w.active ? "rectangle.inset.filled" : "rectangle")
                .foregroundStyle(w.active && w.online ? Color.accentColor : .secondary)
                .frame(width: 18)
                .alignmentGuide(.firstTextBaseline) { $0[VerticalAlignment.center] + 4 }
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 5) {
                    Text(w.name.isEmpty ? "Workspace" : w.name)
                        .font(.body.weight(.medium))
                        .lineLimit(1)
                    if w.active && w.online { Tag(text: "active", color: .accentColor) }
                    if muted { MutedMark() }
                }
                Text(subtitle)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
            }
            Spacer(minLength: 4)
            HStack(spacing: 6) {
                WaitingBadge(n: w.waiting)
                if let ts = w.updatedAt {
                    Text(shortAge(ts, now: now))
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(.secondary)
                }
            }
        }
        .opacity(w.online ? 1 : 0.55)
        .accessibilityElement(children: .combine)
    }

    private var subtitle: String {
        var parts: [String] = []
        parts.append(w.envName.isEmpty ? "Window" : w.envName)
        if w.sessionCount > 0 { parts.append("\(w.sessionCount) \(w.sessionCount == 1 ? "session" : "sessions")") }
        if w.browserCount > 0 { parts.append("\(w.browserCount) \(w.browserCount == 1 ? "browser" : "browsers")") }
        if w.sshCount > 0 { parts.append("\(w.sshCount) SSH") }
        if !w.online { parts.append("offline") }
        return parts.joined(separator: " · ")
    }
}
