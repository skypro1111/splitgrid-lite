import SplitGridKit
import SwiftUI

let pendingWord: [CmdAction: String] = [
    .wsCreate: "Creating…", .wsRename: "Renaming…", .wsFolder: "Setting the folder…", .wsClose: "Closing…",
    .wsActivate: "Switching…", .listDir: "Listing…", .spawnSsh: "Opening SSH…", .sshReconnect: "Reconnecting…",
]
let failWord: [CmdAction: String] = [
    .wsCreate: "Couldn't create the workspace", .wsRename: "Couldn't rename", .wsFolder: "Couldn't set the folder",
    .wsClose: "Couldn't close the workspace", .wsActivate: "Couldn't switch to it", .listDir: "Couldn't list the folder",
    .spawnSsh: "Couldn't open SSH", .sshReconnect: "Couldn't reconnect SSH",
]

/// A workspace command's progress or error. Success shows as the tree changing.
struct WsCmdLine: View {
    @Environment(AppModel.self) private var model
    let tracked: TrackedCmd?
    let onDismiss: () -> Void

    var body: some View {
        if let t = tracked, let phase = model.phase(t) {
            switch phase {
            case .pending: StatusLine(kind: .progress(pendingWord[t.action] ?? "Sending…"))
            case .error: StatusLine(kind: .error("\(failWord[t.action] ?? "Failed"): \(phase.errorText ?? "")"), onDismiss: onDismiss)
            case .ok: EmptyView()
            }
        }
    }
}

/// One window: its workspaces.
struct WindowView: View {
    @Environment(AppModel.self) private var model
    let producerId: String
    @State private var creating = false
    @State private var tracked: [String: TrackedCmd] = [:]
    @State private var renaming: WorkspaceNode?
    @State private var picking: WorkspaceNode?
    @State private var closing: WorkspaceNode?

    var body: some View {
        if let env = model.env(producerId) {
            content(env)
        } else {
            ContentUnavailableView("Window gone", systemImage: "macwindow", description: Text("This window is no longer connected to the relay."))
        }
    }

    private func content(_ env: EnvNode) -> some View {
        let p = env.producer
        let manage = p.online && p.control
        let launchers = manage ? (p.launchers ?? []) : []
        let shown = env.workspaces.filter { w in
            !w.panes.isEmpty || !w.sshPanes.isEmpty || !w.browserPanes.isEmpty || (w.real && (manage || !launchers.isEmpty)) || model.spawnStatus(producerId: producerId, workspaceId: w.id) != nil
        }
        return List {
            if !p.online || !p.control {
                Section {
                    Label(
                        !p.online ? "This window is offline; showing its last known state." : "Control is off in this window: view only.",
                        systemImage: !p.online ? "wifi.slash" : "eye")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                }
            }
            if p.isOutdated {
                Section {
                    Label(
                        "This window runs an older SplitGrid Lite. Update and restart Lite on your Mac for full session sync and attachments.",
                        systemImage: "exclamationmark.triangle.fill")
                    .font(.subheadline)
                    .foregroundStyle(.orange)
                }
            }
            if env.sessionCount == 0 {
                Section { Text("No agent sessions").foregroundStyle(.secondary) }
            }
            Section("Workspaces") {
                ForEach(shown) { w in
                    VStack(alignment: .leading, spacing: 6) {
                        let muted = model.isMuted(workspace: producerId, w.id)
                        NavigationLink(value: Route.workspace(producerId: producerId, workspaceId: w.id)) { WorkspaceRow(w: w, muted: muted || model.mutes.all) }
                            .muteActions(muted: muted) { model.setMuted(workspace: producerId, w.id, !muted) }
                        WsCmdLine(tracked: tracked[w.id]) { tracked[w.id] = nil }
                        if let sp = model.spawnStatus(producerId: producerId, workspaceId: w.id) {
                            SpawnLine(launcher: sp.launcher, status: sp.status) { model.dismissSpawn(spawnKey(producerId, w.id)) }
                        }
                    }
                    .contextMenu {
                        if w.real && manage { workspaceMenu(w) }
                    }
                    .swipeActions(edge: .trailing) {
                        if w.real && manage {
                            Button("Close", systemImage: "xmark") { closing = w }.tint(.red)
                        }
                    }
                }
            }
        }
        .tabBarOnScroll()
        .sgScreen()
        .navigationTitle(p.envName.isEmpty ? "Window" : p.envName)
        .navigationBarTitleDisplayMode(.large)
        .toolbar {
            if manage {
                ToolbarItem(placement: .topBarTrailing) {
                    Button("New workspace", systemImage: "plus") { creating = true }
                }
            }
        }
        .sheet(isPresented: $creating) { NewWorkspaceSheet(producerId: producerId) }
        .sheet(item: $renaming) { w in RenameSheet(producerId: producerId, workspace: w) }
        .sheet(item: $picking) { w in
            FolderPickerSheet(producerId: producerId, start: w.cwd, title: "Folder for \(w.name.isEmpty ? "Workspace" : w.name)") { cwd in
                tracked[w.id] = model.track(.wsFolder(workspaceId: w.id, cwd: cwd), producerId: producerId)
            }
        }
        .confirmationDialog(
            "Close \(closing?.name ?? "the workspace")?", isPresented: Binding(get: { closing != nil }, set: { if !$0 { closing = nil } }),
            titleVisibility: .visible, presenting: closing
        ) { w in
            Button("Close workspace", role: .destructive) {
                tracked[w.id] = model.track(.wsClose(workspaceId: w.id), producerId: producerId)
            }
        } message: { _ in
            Text("Its terminals and the agents in them end. The workspace goes to Open Recent in SplitGrid Lite.")
        }
        .onChange(of: model.debugPresent) { _, what in
            if what == "new" {
                creating = true
                model.debugPresent = nil
            }
        }
        .onChange(of: manage) { _, on in
            if !on {
                creating = false
                renaming = nil
                picking = nil
                closing = nil
            }
        }
    }

    @ViewBuilder private func workspaceMenu(_ w: WorkspaceNode) -> some View {
        Button("Rename", systemImage: "pencil") { renaming = w }
        Button("Set folder…", systemImage: "folder") { picking = w }
        if !w.active {
            Button("Make active", systemImage: "macwindow") {
                tracked[w.id] = model.track(.wsActivate(workspaceId: w.id), producerId: producerId)
            }
        }
        Button("Close workspace", systemImage: "xmark", role: .destructive) { closing = w }
    }
}

struct WorkspaceRow: View {
    let w: WorkspaceNode
    var muted = false

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: w.real ? (w.active ? "rectangle.inset.filled" : "rectangle") : "questionmark.square.dashed")
                .foregroundStyle(w.active ? Color.accentColor : .secondary)
                .frame(width: 24)
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(w.name.isEmpty ? "Workspace" : w.name).font(.body.weight(.medium))
                    if w.active { Tag(text: "active", color: .accentColor) }
                    if muted { MutedMark() }
                }
                if let cwd = w.cwd {
                    Text(cwd).font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.head)
                }
                Text(workspaceSummary(w))
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            WaitingBadge(n: w.waiting)
        }
        .accessibilityElement(children: .combine)
    }

    private func workspaceSummary(_ w: WorkspaceNode) -> String {
        var parts: [String] = []
        if w.sessionCount > 0 { parts.append("\(w.sessionCount) \(w.sessionCount == 1 ? "session" : "sessions")") }
        if !w.sshPanes.isEmpty { parts.append("\(w.sshPanes.count) SSH") }
        if !w.browserPanes.isEmpty { parts.append("\(w.browserPanes.count) \(w.browserPanes.count == 1 ? "browser" : "browsers")") }
        return parts.isEmpty ? "No sessions or SSH" : parts.joined(separator: " · ")
    }
}

struct SpawnLine: View {
    let launcher: String
    let status: SpawnStatus
    let onDismiss: () -> Void

    var body: some View {
        switch status {
        case .sending: StatusLine(kind: .progress("Sending \(launcher)…"))
        case .starting: StatusLine(kind: .progress("Starting \(launcher)…"))
        case .error(let e): StatusLine(kind: .error("Couldn't start \(launcher): \(cmdErrorText(e))"), onDismiss: onDismiss)
        }
    }
}
