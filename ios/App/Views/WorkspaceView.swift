import SplitGridKit
import SwiftUI

/// One workspace: its panes and their sessions, subagents nested under their parents.
struct WorkspaceView: View {
    @Environment(AppModel.self) private var model
    let producerId: String
    let workspaceId: String
    @State private var tracked: TrackedCmd?
    @State private var renaming = false
    @State private var picking = false
    @State private var closing = false

    var body: some View {
        if let env = model.env(producerId), let w = env.workspaces.first(where: { $0.id == workspaceId }) {
            content(env, w)
        } else {
            ContentUnavailableView(
                "Workspace closed", systemImage: "rectangle.dashed", description: Text("This workspace is no longer open in the window."))
        }
    }

    private func content(_ env: EnvNode, _ w: WorkspaceNode) -> some View {
        let p = env.producer
        let manage = w.real && p.online && p.control
        let launchers = (p.online && p.control && w.real) ? agentLaunchers(p.launchers ?? [], chosen: model.settings.agentCommands) : []
        let sshConns = (p.online && p.control && p.ssh && w.real) ? (p.sshConnections ?? []) : []
        let label = w.name.isEmpty ? "Workspace" : w.name
        return List {
            if w.cwd != nil || w.active || tracked != nil || model.spawnStatus(producerId: producerId, workspaceId: w.id) != nil {
                Section {
                    if let cwd = w.cwd {
                        Label { Text(cwd).font(.callout.monospaced()).textSelection(.enabled) } icon: { Image(systemName: "folder") }
                    }
                    if w.active { Label("Active in the window", systemImage: "macwindow").foregroundStyle(.secondary) }
                    WsCmdLine(tracked: tracked) { tracked = nil }
                    if let sp = model.spawnStatus(producerId: producerId, workspaceId: w.id) {
                        SpawnLine(launcher: sp.launcher, status: sp.status) { model.dismissSpawn(spawnKey(producerId, w.id)) }
                    }
                }
            }
            if w.panes.isEmpty && w.sshPanes.isEmpty && w.browserPanes.isEmpty {
                Section {
                    Text(launchers.isEmpty && sshConns.isEmpty ? "No agent sessions, browsers, or SSH" : "No sessions yet. Start an agent or SSH with +.")
                        .foregroundStyle(.secondary)
                }
            }
            ForEach(w.panes) { pane in
                PaneSection(producerId: producerId, pane: pane, now: model.now.timeIntervalSince1970 * 1000)
            }
            if !w.browserPanes.isEmpty {
                Section {
                    ForEach(w.browserPanes) { browser in
                        NavigationLink(value: Route.browser(producerId: producerId, paneId: browser.id)) {
                            BrowserPaneRow(pane: browser)
                        }
                    }
                } header: {
                    Label("Browsers", systemImage: "globe")
                }
            }
            if !w.sshPanes.isEmpty {
                Section {
                    ForEach(w.sshPanes) { ssh in
                        NavigationLink(value: Route.ssh(producerId: producerId, paneId: ssh.id)) {
                            SshPaneRow(pane: ssh)
                        }
                    }
                } header: {
                    Label("SSH", systemImage: "server.rack")
                }
            }
        }
        .tabBarOnScroll()
        .sgScreen()
        .navigationTitle(label)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                let muted = model.isMuted(workspace: producerId, w.id)
                MuteButton(muted: muted, what: "workspace") { model.setMuted(workspace: producerId, w.id, !muted) }
            }
            if !launchers.isEmpty || !sshConns.isEmpty {
                ToolbarItem(placement: .topBarTrailing) {
                    Menu {
                        if !launchers.isEmpty {
                            Section("New agent in \(label)") {
                                ForEach(launchers) { l in
                                    Button {
                                        model.spawn(producerId: producerId, workspaceId: w.id, launcher: l.cmd)
                                    } label: {
                                        let name = l.agent.map(agentLabel) ?? l.cmd
                                        if let a = l.agent, agentMarks.contains(a) { Label(name, image: "agent-\(a)") } else { Label(name, systemImage: "terminal") }
                                        if l.agent != nil { Text(l.cmd) }
                                    }
                                }
                            }
                        }
                        if !sshConns.isEmpty {
                            Section("New SSH in \(label)") {
                                ForEach(sshConns) { c in
                                    Button {
                                        tracked = model.track(.spawnSsh(workspaceId: w.id, connectionId: c.id), producerId: producerId)
                                    } label: {
                                        Label(c.label.isEmpty ? c.address : c.label, systemImage: "server.rack")
                                        Text(c.group.map { "\($0) · \(c.address)" } ?? c.address)
                                    }
                                }
                            }
                        }
                    } label: {
                        Label("New", systemImage: "plus")
                    }
                }
            }
            if manage {
                ToolbarItem(placement: .topBarTrailing) {
                    Menu {
                        Button("Rename", systemImage: "pencil") { renaming = true }
                        Button("Set folder…", systemImage: "folder") { picking = true }
                        if !w.active {
                            Button("Make active", systemImage: "macwindow") {
                                tracked = model.track(.wsActivate(workspaceId: w.id), producerId: producerId)
                            }
                        }
                        Button("Close workspace", systemImage: "xmark", role: .destructive) { closing = true }
                    } label: {
                        Label("Workspace actions", systemImage: "ellipsis.circle")
                    }
                }
            }
        }
        .sheet(isPresented: $renaming) { RenameSheet(producerId: producerId, workspace: w) }
        .sheet(isPresented: $picking) {
            FolderPickerSheet(producerId: producerId, start: w.cwd, title: "Folder for \(label)") { cwd in
                tracked = model.track(.wsFolder(workspaceId: w.id, cwd: cwd), producerId: producerId)
            }
        }
        .confirmationDialog("Close \(label)?", isPresented: $closing, titleVisibility: .visible) {
            Button("Close workspace", role: .destructive) {
                tracked = model.track(.wsClose(workspaceId: w.id), producerId: producerId)
            }
        } message: {
            Text("Its terminals and the agents in them end. The workspace goes to Open Recent in SplitGrid Lite.")
        }
        .onChange(of: manage) { _, on in
            if !on {
                renaming = false
                picking = false
                closing = false
            }
        }
        .onChange(of: model.phase(tracked)) { _, phase in
            if let t = tracked, t.action == .spawnSsh, case .ok(let data) = phase, let paneId = data?.paneId {
                tracked = nil
                model.openSsh(producerId: producerId, paneId: paneId)
            }
        }
        .onChange(of: model.debugPresent) { _, what in
            if what == "folder" { picking = true } else if what == "rename" { renaming = true }
            if what == "folder" || what == "rename" { model.debugPresent = nil }
        }
    }
}

/// A pane: its current session, older ones folded, each with its subagents.
struct PaneSection: View {
    let producerId: String
    let pane: PaneNode
    let now: Double
    @State private var showOlder = false

    var body: some View {
        Section {
            if let first = pane.sessions.first {
                SessionBlock(producerId: producerId, s: first, subs: pane.subs[first.id], now: now)
            }
            let older = Array(pane.sessions.dropFirst())
            if !older.isEmpty {
                if showOlder {
                    ForEach(older) { s in SessionBlock(producerId: producerId, s: s, subs: pane.subs[s.id], now: now) }
                }
                Button(showOlder ? "Hide older" : "\(older.count) older \(older.count == 1 ? "session" : "sessions")") {
                    withAnimation { showOlder.toggle() }
                }
                .font(.footnote)
            }
        } header: {
            HStack {
                Label(pane.title.isEmpty ? "Pane" : pane.title, systemImage: "terminal")
                Spacer()
                WaitingBadge(n: pane.waiting)
            }
        }
    }
}

struct SessionBlock: View {
    @Environment(AppModel.self) private var model
    let producerId: String
    let s: Session
    let subs: [Session]?
    let now: Double
    @State private var showFinished = false

    var body: some View {
        NavigationLink(value: Route.session(Selection(producerId: producerId, sessionId: s.id))) {
            SessionRow(s: s, sub: false, now: now, muted: model.isMuted(producerId, s))
        }
        .muteActions(muted: model.isMuted(session: producerId, s.id)) { model.setMuted(session: producerId, s.id, !model.isMuted(session: producerId, s.id)) }
        if let subs, !subs.isEmpty {
            let split = splitSubs(subs, parent: s)
            ForEach(split.running) { x in subRow(x) }
            if !split.finished.isEmpty {
                if showFinished { ForEach(split.finished) { x in subRow(x) } }
                Button(
                    showFinished
                        ? "Hide finished" : "\(split.finished.count) finished \(split.finished.count == 1 ? "subagent" : "subagents")"
                ) { withAnimation { showFinished.toggle() } }
                .font(.footnote)
                .padding(.leading, 28)
            }
        }
    }

    private func subRow(_ x: Session) -> some View {
        NavigationLink(value: Route.session(Selection(producerId: producerId, sessionId: x.id))) {
            SessionRow(s: x, sub: true, now: now)
        }
        .padding(.leading, 20)
    }
}

struct SessionRow: View {
    let s: Session
    let sub: Bool
    let now: Double
    var muted = false

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            StateDot(state: s.state).alignmentGuide(.firstTextBaseline) { $0[VerticalAlignment.center] + 4 }
            if !sub { AgentIcon(agent: s.agent).alignmentGuide(.firstTextBaseline) { $0[VerticalAlignment.center] + 5 } }
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 5) {
                    if sub { Image(systemName: "person.crop.square").font(.caption).foregroundStyle(.secondary) }
                    Text(s.title?.isEmpty == false ? s.title! : (sub ? "Subagent" : "\(agentLabel(s.agent)) session"))
                        .font(sub ? .subheadline : .body)
                        .lineLimit(2)
                    if muted && !sub { MutedMark() }
                }
                Text(subtitle)
                    .lineLimit(2)
                    .font(.caption)
                .foregroundStyle(.secondary)
                if !sub, let summary = taskSummary(s), !runningTasks(s).isEmpty {
                    Label(summary, systemImage: taskSymbol(runningTasks(s).allSatisfy { $0.kind == "shell" } ? "shell" : "subagent"))
                        .font(.caption2)
                        .foregroundStyle(.blue)
                }
            }
            Spacer(minLength: 4)
            Text(shortAge(s.updatedAt, now: now)).font(.caption.monospacedDigit()).foregroundStyle(.secondary)
        }
        .opacity(s.state == "ended" ? 0.55 : 1)
        .accessibilityElement(children: .combine)
    }

    /// One text, so it wraps as a whole at large text sizes.
    private var subtitle: String {
        var t = sub ? "subagent · \(s.state)" : "\(agentLabel(s.agent)) · \(s.state)"
        if !sub, let d = s.detail, !d.isEmpty { t += " · \(d)" }
        return t
    }
}

struct SshPaneRow: View {
    let pane: SshPane

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Circle()
                .fill(stateColor)
                .frame(width: 8, height: 8)
                .alignmentGuide(.firstTextBaseline) { $0[VerticalAlignment.center] + 4 }
            Image(systemName: "terminal.fill")
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .alignmentGuide(.firstTextBaseline) { $0[VerticalAlignment.center] + 5 }
            VStack(alignment: .leading, spacing: 2) {
                Text(pane.title.isEmpty ? "SSH" : pane.title)
                    .font(.body)
                    .lineLimit(1)
                Text(subtitle)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
            }
            Spacer(minLength: 4)
        }
        .opacity(pane.state == "closed" || pane.state == "disconnected" ? 0.72 : 1)
        .accessibilityElement(children: .combine)
    }

    private var stateColor: Color {
        switch pane.state {
        case "connected": .green
        case "connecting": .orange
        case "failed": .red
        default: .secondary
        }
    }

    private var subtitle: String {
        var parts: [String] = []
        if let addr = pane.address, !addr.isEmpty { parts.append(addr) }
        parts.append(pane.state)
        if pane.state == "failed", let err = pane.error, !err.isEmpty { parts.append(err) }
        return parts.joined(separator: " · ")
    }
}

struct BrowserPaneRow: View {
    let pane: BrowserPane

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            if pane.loading {
                ProgressView()
                    .controlSize(.mini)
                    .frame(width: 14, height: 14)
                    .alignmentGuide(.firstTextBaseline) { $0[VerticalAlignment.center] + 4 }
            } else {
                Image(systemName: "globe")
                    .font(.subheadline)
                    .foregroundStyle(Color.accentColor)
                    .frame(width: 14)
                    .alignmentGuide(.firstTextBaseline) { $0[VerticalAlignment.center] + 5 }
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(pane.title.isEmpty ? (displayUrl.isEmpty ? "Browser" : displayUrl) : pane.title)
                    .font(.body)
                    .lineLimit(1)
                if !displayUrl.isEmpty {
                    Text(displayUrl)
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
            }
            Spacer(minLength: 4)
        }
        .accessibilityElement(children: .combine)
    }

    private var displayUrl: String {
        let trimmed = pane.url.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.hasPrefix("https://") { return String(trimmed.dropFirst(8)) }
        if trimmed.hasPrefix("http://") { return String(trimmed.dropFirst(7)) }
        return trimmed
    }
}
