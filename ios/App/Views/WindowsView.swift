import SplitGridKit
import SwiftUI

/// The home screen: the windows (producers) by Mac.
struct WindowsView: View {
    @Environment(AppModel.self) private var model
    @Binding var showSettings: Bool

    var body: some View {
        let devices = model.devices
        List {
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
        .navigationTitle("SplitGrid")
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button("Settings", systemImage: "gearshape") { showSettings = true }
            }
            if model.authPhase == .dev {
                ToolbarItem(placement: .topBarLeading) { Tag(text: "DEV", color: .purple).dynamicTypeSize(...DynamicTypeSize.large) }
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
        } else if !env.producer.control {
            Tag(text: "view only", color: .orange)
        }
    }

    private var summary: String {
        let ws = env.workspaces.filter(\.real).count
        let s = env.sessionCount
        return "\(ws) \(ws == 1 ? "workspace" : "workspaces") · \(s) \(s == 1 ? "session" : "sessions")"
    }
}
