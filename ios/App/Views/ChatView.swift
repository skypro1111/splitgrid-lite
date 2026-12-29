import QuickLook
import SplitGridKit
import SwiftUI

/// A session as a chat: its transcript, what it waits on (with the answer form), and the composer.
struct ChatView: View {
    @Environment(AppModel.self) private var model
    let sel: Selection

    var body: some View {
        Group {
            if let p = model.view.producers[sel.producerId], let s = p.sessions.first(where: { $0.id == sel.sessionId }) {
                ChatBody(producer: p, session: s, sel: sel)
            } else {
                ContentUnavailableView(
                    model.connected ? "Session gone" : "Not connected", systemImage: "bubble.left.and.exclamationmark.bubble.right",
                    description: Text(model.connected ? "This session is no longer shown." : "The session shows again once the app reconnects."))
            }
        }
        // Inside a session the tabs give the screen to the chat and the composer (AppModel.tabBarHidden).
        .toolbar(model.tabBarHidden ? .hidden : .visible, for: .tabBar)
        // A file a message names, once fetched (FileViews.swift).
        .quickLookPreview(Bindable(model.files).preview)
    }
}

struct ChatBody: View {
    @Environment(AppModel.self) private var model
    let producer: ProducerState
    let session: Session
    let sel: Selection

    @State private var atBottom = true
    /// Until the user scrolls, the chat follows the end (the backlog arrives after the view appears).
    @State private var userScrolled = false
    /// Whether the viewport is currently near the top of the laid-out rows.
    @State private var nearTop = false
    /// Debounces paging up so a single pull near the top loads one page and waits for layout to settle.
    @State private var pagingUp = false
    /// The command sent from the answer form, tied to the pending it answered.
    @State private var panelCmd: (sig: String, id: String?)?
    /// The rows laid out: the last page, and a page more each time the top is reached (a long chat, up to 300
    /// items each with its Markdown, would otherwise hold the tap until all of it is built).
    @State private var window = RowWindow()

    private var canControl: Bool { producer.online && producer.control }
    private var why: String? {
        !producer.online ? "This window is offline." : !producer.control ? "Control is off in this window (view only)." : nil
    }
    private var isSub: Bool { session.parentId != nil }
    private var parent: Session? { session.parentId.flatMap { pid in producer.sessions.first { $0.id == pid } } }
    /// An ended parent's transcript is no longer read, so its subagent's last "working" is not known to be true.
    private var working: Bool { session.state == "working" && parent?.state != "ended" }

    var body: some View {
        let items = model.view.items[sel.key]
        let loaded = model.view.loaded.contains(sel.key)
        let rows = groupedChatRows(items ?? [])
        // The prompt just sent, until the transcript has it (the agent writes it once it takes it up).
        let echo = model.sentPrompts[sel.key].flatMap { sp in
            sp.shows(items: items ?? [], cmd: model.view.cmds[sp.cmdId]) ? sp : nil
        }
        let pending = isSub ? nil : session.pending
        let sig = pendingSignature(pending)
        // .none: nothing sent from the form for this pending; .some(nil): it could not be sent.
        let panelId: String?? = panelCmdId(sig)
        let lastCmd = model.lastCmd(for: sel)
        let composerErr: CmdState? = {
            guard let lc = lastCmd, lc.state.state == .error else { return nil }
            if case .some(.some(let pid)) = panelId, pid == lc.id { return nil }
            return lc.state
        }()

        ScrollViewReader { proxy in
            ScrollView {
                // A plain VStack, not a LazyVStack: a lazy stack with a bottom anchor and scrollTo while the keyboard
                // and the row count change sometimes left the chat blank until it was opened again. Rows are
                // Equatable, so an update only redraws the rows that changed.
                VStack(alignment: .leading, spacing: 14) {
                    ChatHeader(producer: producer, session: session, parent: parent, onOpen: open)
                    if !loaded && items == nil && !producer.online {
                        // Nothing cached and no window to ask (PROTOCOL.md: no `open` for an offline window).
                        Text("No saved messages. They show once this window is online.").foregroundStyle(.secondary).frame(maxWidth: .infinity)
                    } else if !loaded && items == nil {
                        ChatSkeleton()
                    } else if loaded && rows.isEmpty {
                        Text("No messages yet.").foregroundStyle(.secondary).frame(maxWidth: .infinity)
                    }
                    if window.hasEarlier(in: rows) {
                        Button {
                            loadEarlier(rows: rows, proxy: proxy)
                        } label: {
                            HStack(spacing: 8) {
                                ProgressView().controlSize(.small)
                                Text("Load earlier").font(.footnote).foregroundStyle(.secondary)
                            }
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 6)
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Load earlier messages")
                    }
                    ForEach(rows[window.start(in: rows)...]) { row in
                        Group {
                            switch row {
                            case .message(let it): MessageRow(item: it, sel: sel).equatable()
                            case .tool(let call, let result): ToolRow(call: call, result: result).equatable()
                            case .toolGroup(let tools): ToolGroupRow(tools: tools).equatable()
                            }
                        }
                        .id(row.id)
                    }
                    if let echo {
                        MessageRow(item: Item(id: "echo", seq: .infinity, kind: "user", text: echo.text))
                            .opacity(0.55)
                            .accessibilityHint("Sent; shows in the transcript once the agent takes it up")
                            .id("echo")
                    }
                    if working {
                        HStack(spacing: 8) {
                            ProgressView().controlSize(.small)
                            Text(session.detail?.isEmpty == false ? session.detail! : "Working…").font(.footnote).foregroundStyle(.secondary)
                        }
                        .accessibilityLabel("working")
                    }
                    if let pending {
                        PendingSection(
                            pending: pending, session: session, canControl: canControl, why: why,
                            status: panelStatus(panelId),
                            onPermission: { n in track(sig, model.sendFromChat(.permission(key: pending.key ?? "", option: n), sel)) },
                            onNo: { track(sig, model.sendFromChat(.interrupt, sel)) },
                            onAnswer: { a in track(sig, model.sendFromChat(.answer(key: pending.key ?? "", answers: a), sel)) }
                        )
                        .id(sig)
                    }
                    Color.clear.frame(height: 1).id("bottom")
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 12)
            }
            .defaultScrollAnchor(.bottom)
            .scrollDismissesKeyboard(.interactively)
            // A tap on the chat puts the keyboard away (a drag down does too); buttons in it still work.
            .simultaneousGesture(TapGesture().onEnded { hideKeyboard() })
            .onScrollGeometryChange(for: Bool.self) { g in
                g.visibleRect.maxY >= g.contentSize.height - 80
            } action: { _, near in
                atBottom = near
            }
            .onScrollPhaseChange { _, phase in
                if phase == .interacting { userScrolled = true }
                if (phase == .decelerating || phase == .idle) && userScrolled && nearTop {
                    loadEarlier(rows: rows, proxy: proxy)
                }
            }
            // One pin per change of the end (a new row, or a longer last row), after layout, and only when the user is
            // at the end or hasn't scrolled yet.
            .onChange(of: rows.last) { _, _ in pin(proxy) }
            // Near the top (content-space visibleRect.minY, not contentOffset.y which includes top safe-area insets):
            // load a page more above, keeping the previous first row anchored.
            .onScrollGeometryChange(for: Bool.self) { g in
                g.visibleRect.minY < 160
            } action: { _, near in
                nearTop = near
                if near && userScrolled {
                    loadEarlier(rows: rows, proxy: proxy)
                }
            }
            .onChange(of: userScrolled) { _, scrolled in
                if scrolled && nearTop {
                    loadEarlier(rows: rows, proxy: proxy)
                }
            }
            .onReceive(NotificationCenter.default.publisher(for: .sgScrollTop)) { _ in
                if let first = rows[window.start(in: rows)...].first { proxy.scrollTo(first.id, anchor: .top) }
            }
            .onAppear { window.settle(rows) }
            .onChange(of: rows.first?.id) { _, _ in window.settle(rows) }
            // The backlog replacing cached items: its last page (unless the person paged up).
            .onChange(of: loaded) { _, now in if now { window.settleLoaded(rows) } else { window.settle(rows) } }
            .onChange(of: echo) { _, new in
                // Sending is the person's own move: follow it to the end even after scrolling up.
                if new != nil { userScrolled = false }
                pin(proxy)
            }
            .onChange(of: sig) { _, _ in
                // A pending form coming or going changes the height a lot; the lazy stack only settles a frame
                // later, so pin to the end again after layout.
                guard atBottom || !userScrolled else { return }
                Task { @MainActor in
                    try? await Task.sleep(for: .milliseconds(60))
                    proxy.scrollTo("bottom", anchor: .bottom)
                }
            }
            .onChange(of: session.state) { _, _ in if atBottom { proxy.scrollTo("bottom", anchor: .bottom) } }
            .overlay(alignment: .bottomTrailing) {
                if !atBottom {
                    Button {
                        withAnimation { proxy.scrollTo("bottom", anchor: .bottom) }
                    } label: {
                        Label("Latest", systemImage: "arrow.down")
                            .font(.footnote.weight(.semibold))
                            .padding(.horizontal, 12)
                            .padding(.vertical, 8)
                            .background(.regularMaterial, in: Capsule())
                    }
                    .padding(12)
                }
            }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if !isSub {
                Composer(producer: producer, session: session, sel: sel, canControl: canControl, why: why, composerErr: composerErr, working: working)
            }
        }
        .sgScreen()
        .navigationTitle(session.title?.isEmpty == false ? session.title! : "\(agentLabel(session.agent)) session")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .principal) {
                VStack(spacing: 1) {
                    Text(session.title?.isEmpty == false ? session.title! : "\(agentLabel(session.agent)) session")
                        .font(.headline).lineLimit(1)
                    HStack(spacing: 4) {
                        AgentIcon(agent: session.agent, size: 12)
                        StateDot(state: session.state)
                        Text(session.state).font(.caption2).foregroundStyle(.secondary)
                    }
                }
                .accessibilityElement(children: .combine)
            }
            if !isSub {
                ToolbarItem(placement: .topBarTrailing) {
                    let muted = model.isMuted(session: producer.producerId, session.id)
                    MuteButton(muted: muted, what: "session") { model.setMuted(session: producer.producerId, session.id, !muted) }
                }
            }
            if !isSub && canControl {
                ToolbarItem(placement: .topBarTrailing) {
                    ClosePaneButton { model.closePane(sel, paneId: session.paneId) }.id(session.id)
                }
            }
        }
        .onChange(of: sig) { _, _ in panelCmd = nil }
    }

    private func loadEarlier(rows: [ChatRow], proxy: ScrollViewProxy) {
        guard !pagingUp, window.hasEarlier(in: rows) else { return }
        var tx = Transaction()
        tx.disablesAnimations = true
        guard let keep = withTransaction(tx, { window.showEarlier(rows) }) else { return }
        pagingUp = true
        Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(30))
            withTransaction(tx) { proxy.scrollTo(keep, anchor: .top) }
            try? await Task.sleep(for: .milliseconds(220))
            pagingUp = false
        }
    }

    private func pin(_ proxy: ScrollViewProxy) {
        guard atBottom || !userScrolled else { return }
        Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(30))
            proxy.scrollTo("bottom", anchor: .bottom)
        }
    }

    private func panelCmdId(_ sig: String) -> String?? {
        guard let pc = panelCmd, pc.sig == sig else { return .none }
        return .some(pc.id)
    }

    private func track(_ sig: String, _ id: String?) { panelCmd = (sig, id) }

    private func panelStatus(_ id: String??) -> SendStatus? {
        guard let id else { return nil }
        guard let cid = id else { return .offline }
        guard let c = model.view.cmds[cid] else { return nil }
        switch c.state {
        case .pending: return .pending
        case .ok: return .ok
        case .error: return .error(c.error)
        }
    }

    private func open(_ sessionId: String) {
        model.show(Selection(producerId: producer.producerId, sessionId: sessionId), push: true)
    }
}

/// Grey message bubbles that pulse, while the chat is laid out or its transcript is on the way.
struct ChatSkeleton: View {
    @State private var dim = false
    private let bubbles: [(mine: Bool, width: CGFloat, lines: Int)] = [(true, 0.55, 1), (false, 0.85, 3), (false, 0.7, 2), (true, 0.45, 1), (false, 0.8, 4)]

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            ForEach(bubbles.indices, id: \.self) { i in
                let b = bubbles[i]
                GeometryReader { g in
                    RoundedRectangle(cornerRadius: 14)
                        .fill(.quaternary)
                        .frame(width: g.size.width * b.width)
                        .frame(maxWidth: .infinity, alignment: b.mine ? .trailing : .leading)
                }
                .frame(height: CGFloat(b.lines) * 18 + 16)
            }
        }
        .opacity(dim ? 0.45 : 1)
        .animation(.easeInOut(duration: 0.8).repeatForever(autoreverses: true), value: dim)
        .onAppear { dim = true }
        .accessibilityElement()
        .accessibilityLabel("Loading messages")
    }
}

/// "Close pane", then a second tap within 4 s: it ends the terminal and its agent.
struct ClosePaneButton: View {
    let onClose: () -> Void
    @State private var armed = false

    var body: some View {
        Button {
            if armed {
                armed = false
                onClose()
            } else {
                armed = true
                Task {
                    try? await Task.sleep(for: .seconds(4))
                    armed = false
                }
            }
        } label: {
            if armed {
                Text("Tap again to close").font(.footnote.weight(.semibold)).foregroundStyle(.red)
            } else {
                Label("Close pane", systemImage: "xmark.rectangle")
            }
        }
        .accessibilityHint("Closes this pane in SplitGrid Lite: its terminal and the agent in it end.")
        .sensoryFeedback(.warning, trigger: armed) { _, new in new }
    }
}

struct ChatHeader: View {
    let producer: ProducerState
    let session: Session
    let parent: Session?
    let onOpen: (String) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                AgentIcon(agent: session.agent, size: 18)
                Text(agentLabel(session.agent)).font(.subheadline.weight(.semibold))
                if let m = session.model, !m.isEmpty {
                    Text(m).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                        .padding(.horizontal, 6).padding(.vertical, 1)
                        .background(.quaternary, in: Capsule())
                        .accessibilityLabel("Model \(m)")
                }
                StateBadge(state: session.state)
                Spacer()
            }
            if let cwd = session.cwd {
                Label { Text(cwd).font(.caption.monospaced()).lineLimit(1).truncationMode(.head) } icon: { Image(systemName: "folder") }
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            if let d = session.detail, !d.isEmpty {
                Text(d).font(.caption).foregroundStyle(.secondary).lineLimit(2)
            }
            if producer.isOutdated {
                Label("Older SplitGrid Lite — update and restart on Mac", systemImage: "exclamationmark.triangle.fill")
                    .font(.caption.weight(.medium))
                    .foregroundStyle(.orange)
            }
            if session.parentId != nil {
                HStack(spacing: 8) {
                    Label("Subagent — read only", systemImage: "person.crop.square")
                        .font(.caption.weight(.semibold))
                        .padding(.horizontal, 8)
                        .padding(.vertical, 4)
                        .background(.quaternary, in: Capsule())
                    if let parent {
                        Button {
                            onOpen(parent.id)
                        } label: {
                            Label(parent.title?.isEmpty == false ? parent.title! : "\(agentLabel(parent.agent)) session", systemImage: "arrow.uturn.left")
                                .font(.caption)
                                .lineLimit(1)
                        }
                    }
                }
            }
            TaskStrip(session: session, canOpen: { sid in producer.sessions.contains { $0.id == sid } }, onOpen: onOpen)
        }
        .padding(12)
        .background(.background.secondary, in: RoundedRectangle(cornerRadius: 12))
    }
}

/// The session's subagents and background shells: counts that open into a list. A subagent whose own session is
/// streamed opens that session's chat.
struct TaskStrip: View {
    let session: Session
    let canOpen: (String) -> Bool
    let onOpen: (String) -> Void
    @State private var open = false

    var body: some View {
        let tasks = session.tasks ?? []
        if !tasks.isEmpty {
            let c = taskCounts(session)
            DisclosureGroup(isExpanded: $open) {
                TimelineView(.periodic(from: .now, by: 1)) { ctx in
                    let now = ctx.date.timeIntervalSince1970 * 1000
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(tasks) { t in
                            let label = taskStateLabel(t, session)
                            let line = HStack(spacing: 8) {
                                Image(systemName: taskSymbol(t.kind)).foregroundStyle(.secondary)
                                Text(t.title.isEmpty ? (t.kind == "subagent" ? "Subagent" : "Shell") : t.title).lineLimit(2)
                                Spacer(minLength: 4)
                                Text(label).font(.caption2.weight(.semibold)).foregroundStyle(label == "running" ? .blue : .secondary)
                                Text(elapsed(t, now: now, sessionEnded: session.state == "ended") ?? "")
                                    .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                            }
                            .font(.caption)
                            if let sid = t.sessionId, canOpen(sid) {
                                Button { onOpen(sid) } label: {
                                    HStack { line; Image(systemName: "chevron.right").font(.caption2).foregroundStyle(.tertiary) }
                                }
                                .buttonStyle(.plain)
                                .accessibilityHint("Opens this subagent's chat")
                            } else {
                                line
                            }
                        }
                    }
                    .padding(.top, 6)
                }
            } label: {
                HStack(spacing: 6) {
                    if c.subagents > 0 { chip("\(c.subagents) \(c.subagents == 1 ? "subagent" : "subagents")", "person.crop.square", .blue) }
                    if c.shells > 0 { chip("\(c.shells) \(c.shells == 1 ? "shell" : "shells")", "terminal", .blue) }
                    if c.other > 0 { chip("\(c.other) other", nil, .blue) }
                    if c.anyRunning { Text("running").font(.caption).foregroundStyle(.secondary) }
                    if c.unknown > 0 { chip("\(c.unknown) unknown", nil, .secondary) }
                    if c.finished > 0 { chip("\(c.finished) finished", nil, .secondary) }
                }
                .accessibilityLabel(taskSummary(session) ?? "")
            }
        }
    }

    private func chip(_ text: String, _ symbol: String?, _ color: Color) -> some View {
        HStack(spacing: 3) {
            if let symbol { Image(systemName: symbol) }
            Text(text)
        }
        .font(.caption.weight(.medium))
        .foregroundStyle(color)
        .padding(.horizontal, 7)
        .padding(.vertical, 3)
        .background(color.opacity(0.12), in: Capsule())
    }
}
