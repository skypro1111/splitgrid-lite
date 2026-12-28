import SplitGridKit
import SwiftUI

/// Devices: the windows (producers) by Mac.
struct WindowsView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let devices = model.devices
        List {
            if model.mutes.all {
                Section {
                    MutedAllBanner { model.setMutedAll(false) }
                }
            }
            if !model.outdatedDevices.isEmpty {
                Section {
                    OutdatedLiteBanner(devices: model.outdatedDevices)
                }
            }
            ForEach(devices) { d in
                Section {
                    ForEach(d.envs) { env in
                        NavigationLink(value: Route.window(env.producer.producerId)) { WindowRow(env: env) }
                    }
                } header: {
                    HStack(spacing: 6) {
                        Image(systemName: "laptopcomputer")
                        Text(d.deviceName.isEmpty ? "Mac" : d.deviceName)
                        Spacer()
                        WaitingBadge(n: d.waiting)
                    }
                }
            }
        }
        .overlay {
            if devices.isEmpty && model.connected {
                ContentUnavailableView {
                    Label("No windows connected", systemImage: "macwindow.badge.plus")
                } description: {
                    Text("Turn on Remote in a SplitGrid Lite window and sign in with the same account.")
                }
            } else if devices.isEmpty {
                ProgressView("Connecting to the relay…")
            }
        }
        .tabBarOnScroll()
        .sgScreen()
        .navigationTitle("Devices")
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                MuteButton(muted: model.mutes.all, what: "all notifications") {
                    model.setMutedAll(!model.mutes.all)
                }
            }
        }
    }
}

struct WindowRow: View {
    @Environment(AppModel.self) private var model
    let env: EnvNode

    var body: some View {
        let p = env.producer
        HStack(spacing: 12) {
            Image(systemName: p.online ? "macwindow" : "macwindow.badge.plus")
                .symbolRenderingMode(.hierarchical)
                .font(.title2)
                .foregroundStyle(p.online ? Color.accentColor : .secondary)
                .frame(width: 32)
            VStack(alignment: .leading, spacing: 3) {
                Text(p.envName.isEmpty ? "Window" : p.envName).font(.headline)
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 6) { stateTag; Text(summary).font(.subheadline).foregroundStyle(.secondary) }
                    VStack(alignment: .leading, spacing: 3) { stateTag; Text(summary).font(.subheadline).foregroundStyle(.secondary) }
                }
            }
            Spacer()
            WaitingBadge(n: env.waiting)
        }
        .opacity(p.online ? 1 : 0.6)
        .padding(.vertical, 2)
    }

    @ViewBuilder private var stateTag: some View {
        if !env.producer.online {
            Tag(text: "offline")
        } else {
            if env.producer.isOutdated { Tag(text: "update Lite", color: .orange) }
            if !env.producer.control { Tag(text: "view only", color: .orange) }
        }
    }

    private var summary: String {
        let ws = env.workspaces.filter(\.real).count
        let s = env.sessionCount
        return "\(ws) \(ws == 1 ? "workspace" : "workspaces") · \(s) \(s == 1 ? "session" : "sessions")"
    }
}

/// A session of the "Recent" list: its title, where it lives, its state and how long ago it last changed.
struct RecentRow: View {
    let r: RecentSession
    let now: Double
    var muted = false

    var body: some View {
        let s = r.session
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            StateDot(state: s.state).alignmentGuide(.firstTextBaseline) { $0[VerticalAlignment.center] + 4 }
            AgentIcon(agent: s.agent).alignmentGuide(.firstTextBaseline) { $0[VerticalAlignment.center] + 5 }
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 5) {
                    Text(s.title?.isEmpty == false ? s.title! : "\(agentLabel(s.agent)) session").lineLimit(2)
                    if muted { MutedMark() }
                }
                Text(subtitle).font(.caption).foregroundStyle(.secondary).lineLimit(2)
            }
            Spacer(minLength: 4)
            Text(shortAge(s.updatedAt, now: now)).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
        }
        .opacity(s.state == "ended" || !r.online ? 0.55 : 1)
        .accessibilityElement(children: .combine)
        .accessibilityValue(agentLabel(s.agent))
    }

    /// "Window · Workspace · state", one text so it wraps as a whole.
    private var subtitle: String {
        var parts = [r.envName.isEmpty ? "Window" : r.envName]
        if let w = r.workspaceName { parts.append(w.isEmpty ? "Workspace" : w) }
        parts.append(r.online ? r.session.state : "offline")
        return parts.joined(separator: " · ")
    }
}
