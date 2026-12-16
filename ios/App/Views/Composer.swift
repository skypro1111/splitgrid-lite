import PhotosUI
import SplitGridKit
import SwiftUI

let actionWord: [CmdAction: String] = [
    .prompt: "Prompt", .interrupt: "Interrupt", .permission: "Permission answer", .answer: "Answer", .spawn: "New agent",
    .close: "Close pane", .wsCreate: "New workspace", .wsRename: "Rename", .wsFolder: "Set folder", .wsClose: "Close workspace",
    .wsActivate: "Make active", .listDir: "List folder",
]

/// The prompt field with send and interrupt, and the slash-command menu with `/resume`'s list of earlier sessions.
struct Composer: View {
    @Environment(AppModel.self) private var model
    let producer: ProducerState
    let session: Session
    let sel: Selection
    let canControl: Bool
    let why: String?
    let composerErr: CmdState?
    let working: Bool

    @State private var draft = ""
    /// The menu was opened with the "/" button on a draft that doesn't start with "/".
    @State private var forced = false
    /// The draft the menu was closed on; the next edit opens it again.
    @State private var dismissed: String?
    @FocusState private var focused: Bool
    @State private var showPhotos = false
    @State private var showFiles = false
    @State private var photoItems: [PhotosPickerItem] = []

    private var resumable: [Resumable]? { producer.resumable?[session.id] }
    private var commands: [SlashCommand] { withModel(withResume(producer.commands?[session.id] ?? [], resumable), agent: session.agent) }

    var body: some View {
        let commands = self.commands
        let hasResume = commands.contains { $0.name == resumeCommand.name }
        let rq = hasResume ? resumeQuery(draft) : nil
        let resumeOpen = canControl && rq != nil && dismissed != draft
        let modelCmd = commands.first { $0.name == modelCommand.name }
        let mq = modelCmd != nil ? modelQuery(draft) : nil
        let modelOpen = canControl && !resumeOpen && mq != nil && dismissed != draft
        let query = slashQuery(draft) ?? (forced ? "" : nil)
        let matches = query.map { filterCommands(commands, $0) } ?? []
        let menuOpen = canControl && !resumeOpen && !modelOpen && !matches.isEmpty && dismissed != draft
        let lastPrompt = model.lastCmd(for: sel)
        let sending = lastPrompt?.state.state == .pending && lastPrompt?.state.action == .prompt
        let attachments = model.uploads.attachments(sel.key)
        let attachOn = model.canAttach(producer, session)
        let hasText = !jsTrim(draft).isEmpty
        // Send waits until every attachment has its path on the Mac.
        let canSend = canControl && (hasText || !attachments.isEmpty) && attachmentsReady(attachments)

        VStack(spacing: 0) {
            if menuOpen {
                SlashMenu(items: matches) { pick($0) }
            } else if resumeOpen {
                ResumeMenu(items: filterResumable(resumable ?? [], rq ?? ""), total: resumable?.count, query: rq ?? "") { pickResume($0) }
            } else if modelOpen {
                ModelMenu(items: filterModels(modelChoices(modelCmd), mq ?? ""), current: session.model) { pickModel($0) }
            }
            VStack(alignment: .leading, spacing: 6) {
                if let why { Label(why, systemImage: "eye").font(.footnote).foregroundStyle(.secondary) }
                if let e = composerErr {
                    StatusLine(kind: .error("\(actionWord[e.action] ?? "Command") failed: \(cmdErrorText(e.error))"))
                }
                if !attachments.isEmpty {
                    AttachmentChips(items: attachments) { model.uploads.remove(key: sel.key, id: $0) } retry: { model.uploads.retry(key: sel.key, id: $0) }
                }
                HStack(alignment: .bottom, spacing: 8) {
                    if attachOn {
                        AttachMenu(photos: { showPhotos = true }, files: { showFiles = true }, paste: { model.pasteFromClipboard(sel) })
                            .disabled(!canControl)
                    }
                    if !commands.isEmpty {
                        Button {
                            if menuOpen || resumeOpen || modelOpen {
                                dismissed = draft
                            } else {
                                if draft.isEmpty { draft = "/" } else if !draft.hasPrefix("/") { forced = true }
                                dismissed = nil
                                focused = true
                            }
                        } label: {
                            Text("/").font(.title3.monospaced().weight(.semibold)).frame(width: 36, height: 36)
                                .background(Circle().fill(menuOpen || resumeOpen || modelOpen ? Color.accentColor.opacity(0.25) : Color.secondary.opacity(0.15)))
                        }
                        .buttonStyle(.plain)
                        .disabled(!canControl)
                        .accessibilityLabel("Slash commands")
                    }
                    TextField(
                        canControl ? "Message \(agentLabel(session.agent))…" : "Sending is disabled", text: $draft, axis: .vertical
                    )
                    .lineLimit(1...6)
                    .focused($focused)
                    .disabled(!canControl)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                    .background(RoundedRectangle(cornerRadius: 18).fill(Color.secondary.opacity(0.12)))
                    .onChange(of: draft) { _, _ in forced = false }
                    .accessibilityLabel("Prompt")
                    // One button: Stop while the agent works and nothing is typed, otherwise Send. Typing while it works
                    // turns it into Send (the prompt queues in the agent); clearing the text brings Stop back.
                    if working && !hasText && attachments.isEmpty && !sending {
                        Button {
                            model.sendFromChat(.interrupt, sel)
                        } label: {
                            Image(systemName: "stop.fill").font(.body.weight(.bold)).frame(width: 36, height: 36)
                                .foregroundStyle(.white)
                                .background(Circle().fill(canControl ? Color.red : Color.secondary.opacity(0.4)))
                        }
                        .buttonStyle(.plain)
                        .disabled(!canControl)
                        .accessibilityLabel("Stop")
                        .accessibilityHint("Interrupts the agent, like Esc")
                        .transition(.scale.combined(with: .opacity))
                    } else {
                        Button(action: submit) {
                            Group {
                                if sending { ProgressView().tint(.white) } else { Image(systemName: "arrow.up").font(.body.weight(.bold)) }
                            }
                            .frame(width: 36, height: 36)
                            .foregroundStyle(.white)
                            .background(Circle().fill(canSend ? Color.accentColor : Color.secondary.opacity(0.4)))
                        }
                        .buttonStyle(.plain)
                        .disabled(!canSend)
                        .accessibilityLabel("Send")
                        .transition(.scale.combined(with: .opacity))
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .animation(.snappy(duration: 0.2), value: working && !hasText && attachments.isEmpty)
        }
        .background(.bar)
        .onAppear {
            if let d = model.debugDraft {
                draft = d
                model.debugDraft = nil
            }
        }
        .onChange(of: model.composerEvent) { _, e in
            guard let e, e.key == sel.key else { return }
            switch e.kind {
            case .insert(let t): draft += t
            case .send: submit()
            }
        }
        .photosPicker(isPresented: $showPhotos, selection: $photoItems, maxSelectionCount: 10, matching: .images, preferredItemEncoding: .current)
        .onChange(of: photoItems) { _, items in
            guard !items.isEmpty else { return }
            photoItems = []
            let dest = model.attachDest(sel)
            Task {
                for item in items {
                    if let data = try? await item.loadTransferable(type: Data.self) { await model.attachImage(data, name: "Photo", dest) }
                }
            }
        }
        .fileImporter(isPresented: $showFiles, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            guard case .success(let urls) = result else { return }
            let dest = model.attachDest(sel)
            Task {
                for url in urls { await model.attachFile(url, dest) }
            }
        }
    }

    private func jsTrim(_ s: String) -> String { s.trimmingCharacters(in: .whitespacesAndNewlines) }

    private func submit() {
        let text = jsTrim(draft)
        let attachments = model.uploads.attachments(sel.key)
        if !attachments.isEmpty {
            guard canControl, attachmentsReady(attachments) else { return }
            if model.sendFromChat(.prompt(text: attachmentPrompt(text: text, paths: attachments.compactMap(\.path))), sel) != nil {
                draft = ""
                dismissed = nil
                model.uploads.clear(key: sel.key)
            }
            return
        }
        guard !text.isEmpty, canControl else { return }
        // A bare `/resume` would open Claude Code's picker dialog in the pane, which can't be driven from here.
        if text == "/resume" && commands.contains(where: { $0.name == resumeCommand.name }) { return }
        // So would a bare `/model`: its menu lists the names instead.
        if text == "/model" && commands.contains(where: { $0.name == modelCommand.name }) { return }
        if model.sendFromChat(.prompt(text: text), sel) != nil {
            draft = ""
            dismissed = nil
        }
    }

    private func pick(_ c: SlashCommand) {
        // `/resume` and `/model` go on to their lists instead of closing the menu.
        let resume = c.name == resumeCommand.name || c.name == modelCommand.name
        var next = pickCommand(draft, c)
        if resume && !next.contains(where: \.isWhitespace) { next += " " }
        draft = next
        dismissed = resume ? nil : next
        forced = false
        focused = true
    }

    private func pickModel(_ name: String) {
        guard canControl else { return }
        if model.sendFromChat(.prompt(text: "/model \(name)"), sel) != nil {
            draft = ""
            dismissed = nil
            focused = false
        }
    }

    private func pickResume(_ r: Resumable) {
        guard canControl else { return }
        if model.sendFromChat(.prompt(text: resumePrompt(r)), sel) != nil {
            draft = ""
            dismissed = nil
        }
    }
}

struct SlashMenu: View {
    let items: [SlashCommand]
    let onPick: (SlashCommand) -> Void

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(items) { c in
                    Button {
                        onPick(c)
                    } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 6) {
                                Text("/\(c.name)").font(.callout.monospaced().weight(.semibold))
                                if let a = c.args { Text(a).font(.caption.monospaced()).foregroundStyle(.secondary) }
                                Spacer()
                                Text(sourceLabel(c.source)).font(.caption2.weight(.semibold)).foregroundStyle(sourceColor(c.source))
                                    .padding(.horizontal, 6).padding(.vertical, 1)
                                    .background(sourceColor(c.source).opacity(0.12), in: Capsule())
                            }
                            if let d = c.description { Text(d).font(.caption).foregroundStyle(.secondary).lineLimit(2) }
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 8)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    Divider().padding(.leading, 14)
                }
            }
        }
        .frame(maxHeight: 260)
        .background(.regularMaterial)
        .overlay(alignment: .top) { Divider() }
        .accessibilityLabel("Slash commands")
    }

    private func sourceColor(_ s: String) -> Color {
        switch s {
        case "builtin": .gray
        case "user": .blue
        case "project": .green
        case "plugin": .purple
        default: .secondary
        }
    }
}

/// `/resume`'s second level: the project's earlier sessions, newest first. Picking one sends `/resume <id>`.
struct ResumeMenu: View {
    let items: [Resumable]
    /// Entries before filtering; nil: the window sent no list.
    let total: Int?
    let query: String
    let onPick: (Resumable) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 6) {
                Text("/resume").font(.callout.monospaced().weight(.semibold))
                Text("Earlier sessions in this project").font(.caption).foregroundStyle(.secondary)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            Divider()
            if (total ?? 0) == 0 {
                Text("No earlier sessions in this project").font(.footnote).foregroundStyle(.secondary).padding(14)
            } else if items.isEmpty {
                Text("No earlier session matches “\(query)”").font(.footnote).foregroundStyle(.secondary).padding(14)
            }
            ScrollView {
                TimelineView(.periodic(from: .now, by: 60)) { ctx in
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(items) { r in
                            Button {
                                onPick(r)
                            } label: {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(r.title.isEmpty ? r.id : r.title).font(r.title.isEmpty ? .callout.monospaced() : .callout).lineLimit(2)
                                    HStack(spacing: 8) {
                                        Text(relativeTime(r.updatedAt, now: ctx.date.timeIntervalSince1970 * 1000))
                                        if let n = r.prompts { Text("\(n) \(n == 1 ? "prompt" : "prompts")") }
                                    }
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                }
                                .padding(.horizontal, 14)
                                .padding(.vertical, 8)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            Divider().padding(.leading, 14)
                        }
                    }
                }
            }
        }
        .frame(maxHeight: 300)
        .background(.regularMaterial)
        .overlay(alignment: .top) { Divider() }
        .accessibilityLabel("Earlier sessions")
    }
}

/// `/model`'s second level: the names Claude Code takes, the session's current one ticked. Picking one sends
/// `/model <name>`, which switches at once and also becomes the default for new sessions.
struct ModelMenu: View {
    let items: [String]
    let current: String?
    let onPick: (String) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text("/model").font(.callout.monospaced().weight(.semibold))
                    if let current { Text("now \(current)").font(.caption).foregroundStyle(.secondary) }
                }
                Text("Also becomes the default for new sessions").font(.caption2).foregroundStyle(.secondary)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            Divider()
            if items.isEmpty {
                Text("No model matches; Send passes the name as typed").font(.footnote).foregroundStyle(.secondary).padding(14)
            }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(items, id: \.self) { name in
                        Button {
                            onPick(name)
                        } label: {
                            HStack {
                                Text(name).font(.callout.monospaced())
                                Spacer()
                                if modelMatches(name, current: current) {
                                    Image(systemName: "checkmark").font(.callout.weight(.semibold)).foregroundStyle(Color.accentColor)
                                }
                            }
                            .padding(.horizontal, 14)
                            .padding(.vertical, 10)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(modelMatches(name, current: current) ? "\(name), current" : name)
                        Divider().padding(.leading, 14)
                    }
                }
            }
        }
        .frame(maxHeight: 300)
        .background(.regularMaterial)
        .overlay(alignment: .top) { Divider() }
        .accessibilityLabel("Models")
    }
}
