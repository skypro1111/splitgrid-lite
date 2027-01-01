import Foundation

// Wire types of SplitGrid Remote protocol v1 (remote/PROTOCOL.md), the viewer side.
//
// Decoding is lenient, like the web's zod schemas and more so (the web viewer trusts the relay): unknown fields
// are ignored, a malformed element of a list is dropped instead of the list, fields zod reads with
// `.optional().catch(undefined)` read as nil when malformed, and unknown `state`/`kind` strings are kept as text.

public struct Pane: Sendable, Equatable, Codable, Identifiable {
    public var id: String
    public var title: String
    /// Newest first; only agent sessions.
    public var sessionIds: [String]

    public init(id: String, title: String, sessionIds: [String]) {
        self.id = id
        self.title = title
        self.sessionIds = sessionIds
    }

    enum CodingKeys: String, CodingKey { case id, title, sessionIds }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        title = c.lenient(String.self, .title) ?? ""
        sessionIds = c.lossyList(String.self, .sessionIds)
    }
}

public struct SshPane: Sendable, Equatable, Codable, Identifiable {
    public var id: String
    public var title: String
    public var address: String?
    public var connectionId: String?
    /// "connecting" | "connected" | "failed" | "closed" | "disconnected"
    public var state: String
    public var error: String?
    public var cols: Int?
    public var rows: Int?

    public init(
        id: String, title: String, address: String? = nil, connectionId: String? = nil, state: String = "disconnected",
        error: String? = nil, cols: Int? = nil, rows: Int? = nil
    ) {
        self.id = id
        self.title = title
        self.address = address
        self.connectionId = connectionId
        self.state = state
        self.error = error
        self.cols = cols
        self.rows = rows
    }

    enum CodingKeys: String, CodingKey { case id, title, address, connectionId, state, error, cols, rows }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        title = c.lenient(String.self, .title) ?? ""
        address = c.lenient(String.self, .address)
        connectionId = c.lenient(String.self, .connectionId)
        state = c.lenient(String.self, .state) ?? "disconnected"
        error = c.lenient(String.self, .error)
        cols = c.lenient(Int.self, .cols)
        rows = c.lenient(Int.self, .rows)
    }
}

public struct SshConnection: Sendable, Equatable, Codable, Identifiable {
    public var id: String
    public var label: String
    public var address: String
    public var group: String?

    public init(id: String, label: String, address: String, group: String? = nil) {
        self.id = id
        self.label = label
        self.address = address
        self.group = group
    }

    enum CodingKeys: String, CodingKey { case id, label, address, group }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        label = c.lenient(String.self, .label) ?? ""
        address = c.lenient(String.self, .address) ?? ""
        group = c.lenient(String.self, .group)
    }
}

public struct BrowserPane: Sendable, Equatable, Codable, Identifiable {
    public var id: String
    public var title: String
    public var url: String
    public var loading: Bool
    public var canBack: Bool
    public var canForward: Bool

    public init(
        id: String, title: String, url: String = "", loading: Bool = false,
        canBack: Bool = false, canForward: Bool = false
    ) {
        self.id = id
        self.title = title
        self.url = url
        self.loading = loading
        self.canBack = canBack
        self.canForward = canForward
    }

    enum CodingKeys: String, CodingKey { case id, title, url, loading, canBack, canForward }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        title = c.lenient(String.self, .title) ?? ""
        url = c.lenient(String.self, .url) ?? ""
        loading = c.lenient(Bool.self, .loading) == true
        canBack = c.lenient(Bool.self, .canBack) == true
        canForward = c.lenient(Bool.self, .canForward) == true
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(id, forKey: .id)
        try c.encode(title, forKey: .title)
        try c.encode(url, forKey: .url)
        if loading { try c.encode(true, forKey: .loading) }
        if canBack { try c.encode(true, forKey: .canBack) }
        if canForward { try c.encode(true, forKey: .canForward) }
    }
}

public struct Workspace: Sendable, Equatable, Codable, Identifiable {
    public var id: String
    public var name: String
    public var cwd: String?
    public var panes: [Pane]
    public var sshPanes: [SshPane]
    public var browserPanes: [BrowserPane]
    /// The one the window shows. Anything but `true` reads as absent.
    public var active: Bool

    public init(
        id: String, name: String, cwd: String? = nil, panes: [Pane], sshPanes: [SshPane] = [],
        browserPanes: [BrowserPane] = [], active: Bool = false
    ) {
        self.id = id
        self.name = name
        self.cwd = cwd
        self.panes = panes
        self.sshPanes = sshPanes
        self.browserPanes = browserPanes
        self.active = active
    }

    enum CodingKeys: String, CodingKey { case id, name, cwd, panes, sshPanes, browserPanes, active }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        name = c.lenient(String.self, .name) ?? ""
        cwd = c.lenient(String.self, .cwd)
        panes = c.lossyList(Pane.self, .panes)
        sshPanes = c.lossyList(SshPane.self, .sshPanes)
        browserPanes = c.lossyList(BrowserPane.self, .browserPanes)
        active = c.lenient(Bool.self, .active) == true
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(id, forKey: .id)
        try c.encode(name, forKey: .name)
        try c.encodeIfPresent(cwd, forKey: .cwd)
        try c.encode(panes, forKey: .panes)
        if !sshPanes.isEmpty { try c.encode(sshPanes, forKey: .sshPanes) }
        if !browserPanes.isEmpty { try c.encode(browserPanes, forKey: .browserPanes) }
        if active { try c.encode(true, forKey: .active) }
    }
}

public struct QuestionOption: Sendable, Equatable, Codable {
    public var label: String
    public var description: String?
    public init(label: String, description: String? = nil) {
        self.label = label
        self.description = description
    }
}

public struct Question: Sendable, Equatable, Codable {
    public var question: String
    public var header: String?
    public var multi: Bool
    public var options: [QuestionOption]

    public init(question: String, header: String? = nil, multi: Bool = false, options: [QuestionOption]) {
        self.question = question
        self.header = header
        self.multi = multi
        self.options = options
    }

    enum CodingKeys: String, CodingKey { case question, header, multi, options }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        question = try c.decode(String.self, forKey: .question)
        header = c.lenient(String.self, .header)
        multi = c.lenient(Bool.self, .multi) ?? false
        // An option list with a bad entry would change the option numbers: the question is dropped instead.
        options = try c.decode([QuestionOption].self, forKey: .options)
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(question, forKey: .question)
        try c.encodeIfPresent(header, forKey: .header)
        if multi { try c.encode(true, forKey: .multi) }
        try c.encode(options, forKey: .options)
    }
}

public struct PermissionOption: Sendable, Equatable, Codable {
    public var n: Int
    public var label: String
    public init(n: Int, label: String) {
        self.n = n
        self.label = label
    }
}

/// What a session is waiting on.
public enum Pending: Sendable, Equatable {
    case question(key: String?, questions: [Question])
    /// `options`: the dialog's numbered choices; nil when absent or malformed (the UI then offers Yes / No).
    case permission(key: String?, tool: String, summary: String, options: [PermissionOption]?)

    /// The fingerprint `permission`/`answer` echo (Claude Code only).
    public var key: String? {
        switch self {
        case .question(let k, _), .permission(let k, _, _, _): return k
        }
    }
}

extension Pending: Codable {
    enum CodingKeys: String, CodingKey { case kind, key, questions, tool, summary, options }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let key = c.lenient(String.self, .key).flatMap { $0.isEmpty ? nil : $0 }
        switch try c.decode(String.self, forKey: .kind) {
        case "question":
            self = .question(key: key, questions: try c.decode([Question].self, forKey: .questions))
        case "permission":
            var options = c.strictListOrNil(PermissionOption.self, .options)
            if let o = options, o.count > 9 || o.contains(where: { !(1...9).contains($0.n) }) { options = nil }
            self = .permission(
                key: key, tool: c.lenient(String.self, .tool) ?? "", summary: c.lenient(String.self, .summary) ?? "", options: options)
        default:
            throw DecodingError.dataCorruptedError(forKey: .kind, in: c, debugDescription: "unknown pending kind")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .question(let key, let questions):
            try c.encode("question", forKey: .kind)
            try c.encodeIfPresent(key, forKey: .key)
            try c.encode(questions, forKey: .questions)
        case .permission(let key, let tool, let summary, let options):
            try c.encode("permission", forKey: .kind)
            try c.encodeIfPresent(key, forKey: .key)
            try c.encode(tool, forKey: .tool)
            try c.encode(summary, forKey: .summary)
            try c.encodeIfPresent(options, forKey: .options)
        }
    }
}

/// A subagent or background shell of a session (`Session.tasks`). Named so it doesn't shadow Swift's `Task`.
public struct AgentTask: Sendable, Equatable, Codable, Identifiable {
    public var id: String
    /// "subagent" | "shell" | other text.
    public var kind: String
    public var title: String
    /// "running" | "done" | "failed" | "killed" | other text.
    public var state: String
    public var startedAt: Double?
    public var endedAt: Double?
    public var background: Bool?
    /// A subagent whose transcript is streamed as a session of its own.
    public var sessionId: String?

    public init(
        id: String, kind: String, title: String, state: String, startedAt: Double? = nil, endedAt: Double? = nil,
        background: Bool? = nil, sessionId: String? = nil
    ) {
        self.id = id
        self.kind = kind
        self.title = title
        self.state = state
        self.startedAt = startedAt
        self.endedAt = endedAt
        self.background = background
        self.sessionId = sessionId
    }
}

public struct Session: Sendable, Equatable, Codable, Identifiable {
    public var id: String
    public var paneId: String
    public var workspaceId: String
    public var agent: String
    public var cwd: String?
    public var title: String?
    /// "working" | "waiting" | "done" | "ready" | "ended"; unknown states are shown as is.
    public var state: String
    public var detail: String?
    /// Claude Code: the model the transcript last named ("Opus 5.5").
    public var model: String?
    public var startedAt: Double
    public var updatedAt: Double
    public var pending: Pending?
    /// Nil: none known (absent, or a malformed list).
    public var tasks: [AgentTask]?
    /// Set on a subagent's own session.
    public var parentId: String?
    public var taskId: String?
    /// The user is looking at this session's pane on the Mac: no notification for it.
    public var watched: Bool?

    public init(
        id: String, paneId: String, workspaceId: String, agent: String = "claude", cwd: String? = nil, title: String? = nil,
        state: String = "working", detail: String? = nil, startedAt: Double = 1, updatedAt: Double = 1, pending: Pending? = nil,
        tasks: [AgentTask]? = nil, parentId: String? = nil, taskId: String? = nil, model: String? = nil,
        watched: Bool? = nil
    ) {
        self.id = id
        self.paneId = paneId
        self.workspaceId = workspaceId
        self.agent = agent
        self.cwd = cwd
        self.title = title
        self.state = state
        self.detail = detail
        self.startedAt = startedAt
        self.updatedAt = updatedAt
        self.pending = pending
        self.tasks = tasks
        self.parentId = parentId
        self.taskId = taskId
        self.model = model
        self.watched = watched
    }

    enum CodingKeys: String, CodingKey {
        case id, paneId, workspaceId, agent, cwd, title, state, detail, model, startedAt, updatedAt, pending, tasks, parentId, taskId, watched
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        paneId = try c.decode(String.self, forKey: .paneId)
        workspaceId = try c.decode(String.self, forKey: .workspaceId)
        agent = c.lenient(String.self, .agent) ?? ""
        cwd = c.lenient(String.self, .cwd)
        title = c.lenient(String.self, .title)
        state = c.lenient(String.self, .state) ?? ""
        detail = c.lenient(String.self, .detail)
        model = c.lenient(String.self, .model)
        startedAt = c.lenient(Double.self, .startedAt) ?? 0
        updatedAt = c.lenient(Double.self, .updatedAt) ?? startedAt
        pending = c.lenient(Pending.self, .pending)
        tasks = c.strictListOrNil(AgentTask.self, .tasks)
        parentId = c.lenient(String.self, .parentId)
        taskId = c.lenient(String.self, .taskId)
        watched = c.lenient(Bool.self, .watched)
    }

    /// A subagent's own session: read only.
    public var isSubagent: Bool { parentId != nil }
}

public struct ItemTool: Sendable, Equatable, Codable {
    public var name: String
    public var summary: String
    public var input: JSONValue?
    public init(name: String, summary: String, input: JSONValue? = nil) {
        self.name = name
        self.summary = summary
        self.input = input
    }

    enum CodingKeys: String, CodingKey { case name, summary, input }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = c.lenient(String.self, .name) ?? ""
        summary = c.lenient(String.self, .summary) ?? ""
        input = c.lenient(JSONValue.self, .input)
    }
}

/// A media file an item's text names, found on the Mac; the app opens it through the relay (`/api/file`).
public struct ItemFile: Sendable, Equatable, Codable, Hashable {
    public var path: String
    public var name: String
    public var size: Double
    /// "image" | "audio" | "video" | "document"
    public var kind: String
    public init(path: String, name: String, size: Double, kind: String) {
        self.path = path
        self.name = name
        self.size = size
        self.kind = kind
    }

    enum CodingKeys: String, CodingKey { case path, name, size, kind }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        path = try c.decode(String.self, forKey: .path)
        name = c.lenient(String.self, .name) ?? (path as NSString).lastPathComponent
        size = c.lenient(Double.self, .size) ?? 0
        kind = c.lenient(String.self, .kind) ?? ""
    }
}

public struct Item: Sendable, Equatable, Codable, Identifiable {
    public var id: String
    /// Position in the transcript, increasing.
    public var seq: Double
    public var ts: Double?
    /// "user" | "assistant" | "tool_call" | "tool_result" | "notice"
    public var kind: String
    public var text: String?
    public var tool: ItemTool?
    public var callId: String?
    public var isError: Bool?
    /// Media files the text names (user and assistant messages).
    public var files: [ItemFile]?

    public init(
        id: String, seq: Double, ts: Double? = nil, kind: String, text: String? = nil, tool: ItemTool? = nil, callId: String? = nil,
        isError: Bool? = nil, files: [ItemFile]? = nil
    ) {
        self.id = id
        self.seq = seq
        self.ts = ts
        self.kind = kind
        self.text = text
        self.tool = tool
        self.callId = callId
        self.isError = isError
        self.files = files
    }

    enum CodingKeys: String, CodingKey { case id, seq, ts, kind, text, tool, callId, isError, files }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        seq = try c.decode(Double.self, forKey: .seq)
        ts = c.lenient(Double.self, .ts)
        kind = c.lenient(String.self, .kind) ?? ""
        text = c.lenient(String.self, .text)
        tool = c.lenient(ItemTool.self, .tool)
        callId = c.lenient(String.self, .callId)
        isError = c.lenient(Bool.self, .isError)
        files = c.lenient([Lossy<ItemFile>].self, .files).map { $0.compactMap(\.value) }.flatMap { $0.isEmpty ? nil : $0 }
    }
}

/// What `spawn` may start in a window.
public struct Launcher: Sendable, Equatable, Codable, Identifiable {
    public var cmd: String
    public var agent: String?
    public var id: String { cmd }
    public init(cmd: String, agent: String? = nil) {
        self.cmd = cmd
        self.agent = agent
    }
}

public struct SlashCommand: Sendable, Equatable, Codable, Identifiable {
    /// Without the slash: "compact", "plugin:skill".
    public var name: String
    public var description: String?
    /// "builtin" | "user" | "project" | "plugin" | other text.
    public var source: String
    /// Argument hint, e.g. "[instructions]".
    public var args: String?
    public var id: String { name }

    public init(name: String, description: String? = nil, source: String = "builtin", args: String? = nil) {
        self.name = name
        self.description = description
        self.source = source
        self.args = args
    }

    enum CodingKeys: String, CodingKey { case name, description, source, args }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = try c.decode(String.self, forKey: .name)
        if name.isEmpty { throw DecodingError.dataCorruptedError(forKey: .name, in: c, debugDescription: "empty name") }
        description = c.lenient(String.self, .description)
        source = c.lenient(String.self, .source) ?? ""
        args = c.lenient(String.self, .args)
    }
}

/// An earlier main session of the same project that `/resume <id>` can open.
public struct Resumable: Sendable, Equatable, Codable, Identifiable {
    public var id: String
    public var title: String
    public var updatedAt: Double
    public var prompts: Int?
    public init(id: String, title: String, updatedAt: Double, prompts: Int? = nil) {
        self.id = id
        self.title = title
        self.updatedAt = updatedAt
        self.prompts = prompts
    }
}

/// `listDir`'s answer.
public struct DirListing: Sendable, Equatable, Codable {
    public var path: String
    public var parent: String?
    public var home: String
    public var dirs: [String]
    public var truncated: Bool

    public init(path: String, parent: String? = nil, home: String, dirs: [String], truncated: Bool = false) {
        self.path = path
        self.parent = parent
        self.home = home
        self.dirs = dirs
        self.truncated = truncated
    }

    enum CodingKeys: String, CodingKey { case path, parent, home, dirs, truncated }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        path = try c.decode(String.self, forKey: .path)
        parent = c.lenient(String.self, .parent)
        home = try c.decode(String.self, forKey: .home)
        dirs = try c.decode([String].self, forKey: .dirs)
        truncated = c.lenient(Bool.self, .truncated) == true
    }
}

/// What a window sent back with a command result.
public enum CmdData: Sendable, Equatable {
    case listing(DirListing)
    case workspace(id: String)
    case pane(id: String)

    public var listing: DirListing? {
        if case .listing(let l) = self { return l }
        return nil
    }

    public var paneId: String? {
        if case .pane(let id) = self { return id }
        return nil
    }
}

extension CmdData: Decodable {
    private struct WorkspaceRef: Decodable { let workspaceId: String }
    private struct PaneRef: Decodable { let paneId: String }
    public init(from decoder: Decoder) throws {
        if let l = try? DirListing(from: decoder) {
            self = .listing(l)
        } else if let p = try? PaneRef(from: decoder) {
            self = .pane(id: p.paneId)
        } else {
            self = .workspace(id: try WorkspaceRef(from: decoder).workspaceId)
        }
    }
}

public struct Hello: Sendable, Equatable {
    public var producerId: String
    public var deviceId: String
    public var deviceName: String
    public var envId: String
    public var envName: String
    public var control: Bool
    public var launchers: [Launcher]?
    /// Saved SSH connections `spawnSsh` may open.
    public var sshConnections: [SshConnection]?
    /// The window lets viewers open the files items list.
    public var files: Bool
    /// The window takes attachments (`POST /api/upload`); false from an older Lite.
    public var uploads: Bool
    /// The window streams interactive SSH terminal panes.
    public var ssh: Bool
    /// The window mirrors embedded browser panes.
    public var browser: Bool
    /// Producer protocol version (`1` for Lite 0.1.0, `2` for Lite 0.2.0+); nil when absent.
    public var v: Int?

    public init(
        producerId: String, deviceId: String, deviceName: String, envId: String, envName: String, control: Bool, launchers: [Launcher]? = nil,
        sshConnections: [SshConnection]? = nil, files: Bool = false, uploads: Bool = false, ssh: Bool = false, browser: Bool = false, v: Int? = nil
    ) {
        self.producerId = producerId
        self.deviceId = deviceId
        self.deviceName = deviceName
        self.envId = envId
        self.envName = envName
        self.control = control
        self.launchers = launchers
        self.sshConnections = sshConnections
        self.files = files
        self.uploads = uploads
        self.ssh = ssh
        self.browser = browser
        self.v = v
    }
}

/// A producer message the relay forwards to viewers.
public enum FwdMsg: Sendable, Equatable {
    case hello(Hello)
    case tree([Workspace])
    case session(Session)
    case items(sessionId: String, reset: Bool, items: [Item])
    case commands(sessionId: String, commands: [SlashCommand], resumable: [Resumable]?)
    case gone(sessionId: String)
    case control(Bool)
    /// The window's full state answering the relay's `sync` has been sent (PROTOCOL.md): cached sessions it did not
    /// send are gone.
    case synced
}

/// A window as the relay knows it.
public struct ProducerState: Sendable, Equatable, Codable, Identifiable {
    public var producerId: String
    public var deviceId: String
    public var deviceName: String
    public var envId: String
    public var envName: String
    public var online: Bool
    public var control: Bool
    public var workspaces: [Workspace]
    public var sessions: [Session]
    /// What `spawn` may start; nil: none.
    public var launchers: [Launcher]?
    /// Saved SSH connections `spawnSsh` may open; nil: none.
    public var sshConnections: [SshConnection]?
    /// Slash commands by session id.
    public var commands: [String: [SlashCommand]]?
    /// Earlier sessions `/resume` can open, by session id.
    public var resumable: [String: [Resumable]]?
    /// The window lets viewers open the files items list.
    public var files: Bool = false
    /// The window takes attachments; the snapshot may leave it out (then the next hello brings it).
    public var uploads: Bool = false
    /// The window streams interactive SSH terminal panes.
    public var ssh: Bool = false
    /// The window mirrors embedded browser panes.
    public var browser: Bool = false
    /// Producer protocol version (`1` for Lite 0.1.0, `2` for Lite 0.2.0+); nil when unknown (older relay).
    public var v: Int?
    public var id: String { producerId }

    /// Current producer protocol version this app expects from SplitGrid Lite.
    public static let currentProtocolV = 2

    /// True when the window is online and reported a protocol version older than `currentProtocolV`.
    public var isOutdated: Bool { online && v.map { $0 < Self.currentProtocolV } == true }

    public init(
        producerId: String, deviceId: String, deviceName: String, envId: String, envName: String, online: Bool = true, control: Bool = true,
        workspaces: [Workspace] = [], sessions: [Session] = [], launchers: [Launcher]? = nil, sshConnections: [SshConnection]? = nil,
        commands: [String: [SlashCommand]]? = nil, resumable: [String: [Resumable]]? = nil, ssh: Bool = false, browser: Bool = false, v: Int? = nil
    ) {
        self.producerId = producerId
        self.deviceId = deviceId
        self.deviceName = deviceName
        self.envId = envId
        self.envName = envName
        self.online = online
        self.control = control
        self.workspaces = workspaces
        self.sessions = sessions
        self.launchers = launchers
        self.sshConnections = sshConnections
        self.commands = commands
        self.resumable = resumable
        self.ssh = ssh
        self.browser = browser
        self.v = v
    }

    enum CodingKeys: String, CodingKey {
        case producerId, deviceId, deviceName, envId, envName, online, control, workspaces, sessions, launchers, sshConnections, commands, resumable, files, uploads, ssh, browser, v
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        producerId = try c.decode(String.self, forKey: .producerId)
        deviceId = c.lenient(String.self, .deviceId) ?? producerId
        deviceName = c.lenient(String.self, .deviceName) ?? ""
        envId = c.lenient(String.self, .envId) ?? ""
        envName = c.lenient(String.self, .envName) ?? ""
        online = c.lenient(Bool.self, .online) ?? false
        control = c.lenient(Bool.self, .control) ?? false
        workspaces = c.lossyList(Workspace.self, .workspaces)
        sessions = c.lossyList(Session.self, .sessions)
        launchers = c.lenient([Lossy<Launcher>].self, .launchers).map { $0.compactMap(\.value) }
        sshConnections = c.lenient([Lossy<SshConnection>].self, .sshConnections).map { $0.compactMap(\.value) }
        commands = c.lenient([String: [Lossy<SlashCommand>]].self, .commands)?.mapValues { $0.compactMap(\.value) }
        resumable = c.lenient([String: [Lossy<Resumable>]].self, .resumable)?.mapValues { $0.compactMap(\.value) }
        files = c.lenient(Bool.self, .files) == true
        uploads = c.lenient(Bool.self, .uploads) == true
        ssh = c.lenient(Bool.self, .ssh) == true
        browser = c.lenient(Bool.self, .browser) == true
        v = c.lenient(Int.self, .v)
    }

    /// For the phone's cache (ViewCache.swift); reads back with `init(from:)`.
    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(producerId, forKey: .producerId)
        try c.encode(deviceId, forKey: .deviceId)
        try c.encode(deviceName, forKey: .deviceName)
        try c.encode(envId, forKey: .envId)
        try c.encode(envName, forKey: .envName)
        try c.encode(online, forKey: .online)
        try c.encode(control, forKey: .control)
        try c.encode(workspaces, forKey: .workspaces)
        try c.encode(sessions, forKey: .sessions)
        try c.encodeIfPresent(launchers, forKey: .launchers)
        try c.encodeIfPresent(sshConnections, forKey: .sshConnections)
        try c.encodeIfPresent(commands, forKey: .commands)
        try c.encodeIfPresent(resumable, forKey: .resumable)
        if files { try c.encode(true, forKey: .files) }
        if uploads { try c.encode(true, forKey: .uploads) }
        if ssh { try c.encode(true, forKey: .ssh) }
        if browser { try c.encode(true, forKey: .browser) }
        try c.encodeIfPresent(v, forKey: .v)
    }
}

/// One mirrored screenshot frame from an embedded browser pane.
public struct BrowserFrame: Sendable, Equatable {
    public var producerId: String
    public var paneId: String
    public var url: String
    public var title: String
    public var loading: Bool
    public var canBack: Bool
    public var canForward: Bool
    public var viewportWidth: Double?
    public var viewportHeight: Double?
    public var imageWidth: Int
    public var imageHeight: Int
    public var mime: String
    public var data: Data

    public init(
        producerId: String, paneId: String, url: String, title: String, loading: Bool = false,
        canBack: Bool = false, canForward: Bool = false, viewportWidth: Double? = nil, viewportHeight: Double? = nil,
        imageWidth: Int, imageHeight: Int, mime: String = "image/jpeg", data: Data
    ) {
        self.producerId = producerId
        self.paneId = paneId
        self.url = url
        self.title = title
        self.loading = loading
        self.canBack = canBack
        self.canForward = canForward
        self.viewportWidth = viewportWidth
        self.viewportHeight = viewportHeight
        self.imageWidth = imageWidth
        self.imageHeight = imageHeight
        self.mime = mime
        self.data = data
    }
}

/// Interactive action sent to a mirrored browser pane.
public enum BrowserAction: Sendable, Equatable {
    case click(x: Double, y: Double)
    case scroll(x: Double, y: Double, dx: Double, dy: Double)
    case type(text: String)
    case key(key: String)
    case navigate(url: String)
    case back
    case forward
    case reload
}

extension BrowserAction: Encodable {
    enum CodingKeys: String, CodingKey { case kind, x, y, dx, dy, text, key, url }
    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .click(let x, let y):
            try c.encode("click", forKey: .kind)
            try c.encode(x, forKey: .x)
            try c.encode(y, forKey: .y)
        case .scroll(let x, let y, let dx, let dy):
            try c.encode("scroll", forKey: .kind)
            try c.encode(x, forKey: .x)
            try c.encode(y, forKey: .y)
            try c.encode(dx, forKey: .dx)
            try c.encode(dy, forKey: .dy)
        case .type(let text):
            try c.encode("type", forKey: .kind)
            try c.encode(text, forKey: .text)
        case .key(let key):
            try c.encode("key", forKey: .kind)
            try c.encode(key, forKey: .key)
        case .navigate(let url):
            try c.encode("navigate", forKey: .kind)
            try c.encode(url, forKey: .url)
        case .back:
            try c.encode("back", forKey: .kind)
        case .forward:
            try c.encode("forward", forKey: .kind)
        case .reload:
            try c.encode("reload", forKey: .kind)
        }
    }
}

/// Relay → viewer.
public enum ToViewer: Sendable, Equatable {
    case snapshot([ProducerState])
    /// `append`: a big backlog is split; the first frame replaces, later ones append.
    case backlog(producerId: String, sessionId: String, items: [Item], append: Bool)
    /// Raw VT bytes from an interactive SSH pane (`reset`: initial snapshot on `termOpen`).
    case termData(producerId: String, paneId: String, data: Data, reset: Bool, cols: Int?, rows: Int?)
    /// One mirrored JPEG/PNG screenshot frame from an embedded browser pane.
    case browserFrame(BrowserFrame)
    case fwd(producerId: String, msg: FwdMsg)
    case offline(producerId: String)
    case removed(producerId: String)
    case cmdResult(id: String, ok: Bool, error: String?, data: CmdData?)
    case mutes(MuteSet)
}

extension ToViewer {
    private enum K: String, CodingKey {
        case t, producers, producerId, sessionId, paneId, items, append, msg, id, ok, error, data, cols, rows
        case v, deviceId, deviceName, envId, envName, control, launchers, sshConnections, workspaces, session, reset, commands, resumable, files, uploads, ssh, browser
        case url, title, loading, canBack, canForward, viewportWidth, viewportHeight, imageWidth, imageHeight, mime
    }

    /// One frame from the relay; nil for an unknown `t`, an unknown forwarded message or a malformed frame.
    public static func decode(_ data: Data) -> ToViewer? {
        try? JSONDecoder().decode(Frame.self, from: data).value
    }

    public static func decode(_ text: String) -> ToViewer? { decode(Data(text.utf8)) }

    private struct Frame: Decodable {
        let value: ToViewer?
        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: K.self)
            switch try c.decode(String.self, forKey: .t) {
            case "snapshot":
                value = .snapshot(c.lossyList(ProducerState.self, .producers))
            case "backlog":
                value = .backlog(
                    producerId: try c.decode(String.self, forKey: .producerId), sessionId: try c.decode(String.self, forKey: .sessionId),
                    items: c.lossyList(Item.self, .items), append: c.lenient(Bool.self, .append) == true)
            case "termData":
                let pid = try c.decode(String.self, forKey: .producerId)
                let pane = try c.decode(String.self, forKey: .paneId)
                let b64 = try c.decode(String.self, forKey: .data)
                if let raw = Data(base64Encoded: b64) {
                    value = .termData(
                        producerId: pid, paneId: pane, data: raw, reset: c.lenient(Bool.self, .reset) == true,
                        cols: c.lenient(Int.self, .cols), rows: c.lenient(Int.self, .rows))
                } else {
                    value = nil
                }
            case "browserFrame":
                let pid = try c.decode(String.self, forKey: .producerId)
                let pane = try c.decode(String.self, forKey: .paneId)
                let b64 = try c.decode(String.self, forKey: .data)
                let iw = try c.decode(Int.self, forKey: .imageWidth)
                let ih = try c.decode(Int.self, forKey: .imageHeight)
                if let raw = Data(base64Encoded: b64), iw > 0, ih > 0 {
                    value = .browserFrame(
                        BrowserFrame(
                            producerId: pid,
                            paneId: pane,
                            url: c.lenient(String.self, .url) ?? "",
                            title: c.lenient(String.self, .title) ?? "",
                            loading: c.lenient(Bool.self, .loading) == true,
                            canBack: c.lenient(Bool.self, .canBack) == true,
                            canForward: c.lenient(Bool.self, .canForward) == true,
                            viewportWidth: c.lenient(Double.self, .viewportWidth),
                            viewportHeight: c.lenient(Double.self, .viewportHeight),
                            imageWidth: iw,
                            imageHeight: ih,
                            mime: c.lenient(String.self, .mime) ?? "image/jpeg",
                            data: raw
                        ))
                } else {
                    value = nil
                }
            case "fwd":
                let pid = try c.decode(String.self, forKey: .producerId)
                value = try c.decode(FwdFrame.self, forKey: .msg).msg.map { .fwd(producerId: pid, msg: $0) }
            case "offline":
                value = .offline(producerId: try c.decode(String.self, forKey: .producerId))
            case "removed":
                value = .removed(producerId: try c.decode(String.self, forKey: .producerId))
            case "cmdResult":
                value = .cmdResult(
                    id: try c.decode(String.self, forKey: .id), ok: c.lenient(Bool.self, .ok) == true, error: c.lenient(String.self, .error),
                    data: c.lenient(CmdData.self, .data))
            case "mutes":
                value = .mutes(MuteSet(wire: try MuteSet.Wire(from: decoder)))
            default:
                value = nil
            }
        }
    }

    private struct FwdFrame: Decodable {
        let msg: FwdMsg?
        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: K.self)
            switch try c.decode(String.self, forKey: .t) {
            case "hello":
                let pid = try c.decode(String.self, forKey: .producerId)
                msg = .hello(
                    Hello(
                        producerId: pid, deviceId: try c.decode(String.self, forKey: .deviceId),
                        deviceName: c.lenient(String.self, .deviceName) ?? "", envId: try c.decode(String.self, forKey: .envId),
                        envName: c.lenient(String.self, .envName) ?? "", control: c.lenient(Bool.self, .control) == true,
                        launchers: c.strictListOrNil(Launcher.self, .launchers),
                        sshConnections: c.lenient([Lossy<SshConnection>].self, .sshConnections).map { $0.compactMap(\.value) },
                        files: c.lenient(Bool.self, .files) == true, uploads: c.lenient(Bool.self, .uploads) == true,
                        ssh: c.lenient(Bool.self, .ssh) == true, browser: c.lenient(Bool.self, .browser) == true, v: c.lenient(Int.self, .v)))
            case "tree":
                msg = .tree(c.lossyList(Workspace.self, .workspaces))
            case "session":
                msg = .session(try c.decode(Session.self, forKey: .session))
            case "items":
                msg = .items(
                    sessionId: try c.decode(String.self, forKey: .sessionId), reset: c.lenient(Bool.self, .reset) == true,
                    items: c.lossyList(Item.self, .items))
            case "commands":
                msg = .commands(
                    sessionId: try c.decode(String.self, forKey: .sessionId), commands: c.lossyList(SlashCommand.self, .commands),
                    resumable: c.strictListOrNil(Resumable.self, .resumable))
            case "gone":
                msg = .gone(sessionId: try c.decode(String.self, forKey: .sessionId))
            case "control":
                msg = .control(try c.decode(Bool.self, forKey: .control))
            case "synced":
                msg = .synced
            default:
                msg = nil
            }
        }
    }
}

// ── Viewer → relay ──────────────────────────────────────────────────────────

/// One question's answer: 1-based option numbers, or (single choice only) free text.
public struct Answer: Sendable, Equatable, Codable {
    public var picks: [Int]
    public var other: String?
    public init(picks: [Int], other: String? = nil) {
        self.picks = picks
        self.other = other
    }
}

public enum CmdAction: String, Sendable, Equatable, Codable, CaseIterable {
    case prompt, interrupt, permission, answer, spawn, spawnSsh, sshReconnect, close, wsCreate, wsRename, wsFolder, wsClose, wsActivate, listDir
}

/// A command's body, without the ids.
public enum CmdBody: Sendable, Equatable {
    case prompt(text: String)
    case interrupt
    case permission(key: String, option: Int)
    case answer(key: String, answers: [Answer])
    case spawn(workspaceId: String, launcher: String)
    case spawnSsh(workspaceId: String, connectionId: String)
    case sshReconnect(paneId: String)
    case close(paneId: String)
    case wsCreate(name: String?, cwd: String?)
    case wsRename(workspaceId: String, name: String)
    case wsFolder(workspaceId: String, cwd: String)
    case wsClose(workspaceId: String)
    case wsActivate(workspaceId: String)
    case listDir(path: String?)

    public var action: CmdAction {
        switch self {
        case .prompt: .prompt
        case .interrupt: .interrupt
        case .permission: .permission
        case .answer: .answer
        case .spawn: .spawn
        case .spawnSsh: .spawnSsh
        case .sshReconnect: .sshReconnect
        case .close: .close
        case .wsCreate: .wsCreate
        case .wsRename: .wsRename
        case .wsFolder: .wsFolder
        case .wsClose: .wsClose
        case .wsActivate: .wsActivate
        case .listDir: .listDir
        }
    }

    /// Whether the command is about a session (else it goes out with an empty `sessionId`).
    public var isSessionCommand: Bool {
        switch self {
        case .prompt, .interrupt, .permission, .answer: true
        default: false
        }
    }
}

/// Viewer → relay.
public enum ViewerMsg: Sendable, Equatable {
    case open(producerId: String, sessionId: String)
    case termOpen(producerId: String, paneId: String, cols: Int?, rows: Int?)
    case termClose(producerId: String, paneId: String)
    case termInput(producerId: String, paneId: String, data: Data)
    case termResize(producerId: String, paneId: String, cols: Int, rows: Int)
    case browserOpen(producerId: String, paneId: String, maxWidth: Int?)
    case browserClose(producerId: String, paneId: String)
    case browserAction(producerId: String, paneId: String, action: BrowserAction)
    case cmd(id: String, producerId: String, sessionId: String, body: CmdBody)
    /// Whether the app is in front: the relay holds pushes back while it is (PROTOCOL.md, "Push").
    case focus(active: Bool)

    /// A command; `sessionId` is sent only for session commands (empty otherwise, as the protocol wants).
    public static func command(id: String, producerId: String, sessionId: String?, body: CmdBody) -> ViewerMsg {
        .cmd(id: id, producerId: producerId, sessionId: body.isSessionCommand ? (sessionId ?? "") : "", body: body)
    }

    private enum WireAction: Encodable {
        case cmd(CmdAction)
        case browser(BrowserAction)

        func encode(to encoder: Encoder) throws {
            switch self {
            case .cmd(let a): try a.encode(to: encoder)
            case .browser(let b): try b.encode(to: encoder)
            }
        }
    }

    private struct Wire: Encodable {
        var t: String
        var id: String?
        var producerId: String?
        var sessionId: String?
        var active: Bool?
        var action: WireAction?
        var text: String?
        var key: String?
        var option: Int?
        var answers: [Answer]?
        var workspaceId: String?
        var launcher: String?
        var connectionId: String?
        var paneId: String?
        var name: String?
        var cwd: String?
        var path: String?
        var data: String?
        var cols: Int?
        var rows: Int?
        var maxWidth: Int?
    }

    public func encoded() -> Data {
        let wire: Wire
        switch self {
        case .open(let pid, let sid):
            wire = Wire(t: "open", producerId: pid, sessionId: sid)
        case .termOpen(let pid, let pane, let cols, let rows):
            wire = Wire(t: "termOpen", producerId: pid, paneId: pane, cols: cols, rows: rows)
        case .termClose(let pid, let pane):
            wire = Wire(t: "termClose", producerId: pid, paneId: pane)
        case .termInput(let pid, let pane, let data):
            wire = Wire(t: "termInput", producerId: pid, paneId: pane, data: data.base64EncodedString())
        case .termResize(let pid, let pane, let cols, let rows):
            wire = Wire(t: "termResize", producerId: pid, paneId: pane, cols: cols, rows: rows)
        case .browserOpen(let pid, let pane, let maxWidth):
            wire = Wire(t: "browserOpen", producerId: pid, paneId: pane, maxWidth: maxWidth)
        case .browserClose(let pid, let pane):
            wire = Wire(t: "browserClose", producerId: pid, paneId: pane)
        case .browserAction(let pid, let pane, let action):
            wire = Wire(t: "browserAction", producerId: pid, action: .browser(action), paneId: pane)
        case .focus(let active):
            wire = Wire(t: "focus", active: active)
        case .cmd(let id, let pid, let sid, let body):
            var w = Wire(t: "cmd", id: id, producerId: pid, sessionId: sid, action: .cmd(body.action))
            switch body {
            case .prompt(let text): w.text = text
            case .interrupt: break
            case .permission(let key, let option):
                w.key = key
                w.option = option
            case .answer(let key, let answers):
                w.key = key
                w.answers = answers
            case .spawn(let ws, let launcher):
                w.workspaceId = ws
                w.launcher = launcher
            case .spawnSsh(let ws, let conn):
                w.workspaceId = ws
                w.connectionId = conn
            case .sshReconnect(let pane): w.paneId = pane
            case .close(let pane): w.paneId = pane
            case .wsCreate(let name, let cwd):
                w.name = name
                w.cwd = cwd
            case .wsRename(let ws, let name):
                w.workspaceId = ws
                w.name = name
            case .wsFolder(let ws, let cwd):
                w.workspaceId = ws
                w.cwd = cwd
            case .wsClose(let ws), .wsActivate(let ws): w.workspaceId = ws
            case .listDir(let path): w.path = path
            }
            wire = w
        }
        let enc = JSONEncoder()
        enc.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return (try? enc.encode(wire)) ?? Data()
    }

    public func encodedString() -> String { String(decoding: encoded(), as: UTF8.self) }
}
