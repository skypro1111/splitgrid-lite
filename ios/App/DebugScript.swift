import Foundation
import SplitGridKit
import UIKit

/// Debug builds only: drives the app from launch arguments, for checking it in the Simulator without tapping
/// (`simctl` can't tap). It calls the same model methods the screens' buttons call.
///
///     -SGSteps "open:window;open:workspace;spawn:ccc;wait:3;open:session=waiting;permission:1"
///     -SGDraft "/"            put a draft in the next composer
///
/// Steps run one after another, 1.5 s apart, once the first snapshot arrived:
/// `open:window`, `open:workspace[=name]`, `open:session=<state or title words>`, `back`, `prompt:<text>`,
/// `resume` (the first earlier session), `interrupt`, `permission:<n>`, `answer:<pick>[,<pick>…]` (one pick per question), `other:<text>`,
/// `file:<name words>` (open a file a message names), `attach:<path>` (a photo as from the gallery when it is an
/// image, else a file as from Files), `paste:<text>` (puts the text on the clipboard and pastes it),
/// `pasteLong:<text>` (the text repeated to 5000 characters), `pasteImage:<path>` (an image), `send` (the composer's Send), `spawn:<launcher>`, `present:<folder|rename|new|settings>` (settings: its tab), `wsActivate`, `wsCreate:<name>`, `close`, `scrollTop`, `wait:<s>`.
@MainActor
final class DebugScript {
    private var steps: [String]
    private var started = false

    init(steps: [String]) { self.steps = steps }

    static func fromLaunchArguments() -> DebugScript? {
        let d = UserDefaults.standard
        if let draft = d.string(forKey: "SGDraft") { pendingDraft = draft }
        guard let s = d.string(forKey: "SGSteps"), !s.isEmpty else { return pendingDraft == nil ? nil : DebugScript(steps: []) }
        return DebugScript(steps: s.split(separator: ";").map { $0.trimmingCharacters(in: .whitespaces) })
    }

    static var pendingDraft: String?

    func snapshotArrived(_ model: AppModel) {
        guard !started else { return }
        started = true
        if let d = Self.pendingDraft { model.debugDraft = d }
        Task {
            try? await Task.sleep(for: .seconds(1.5))
            for step in steps {
                await run(step, model)
                try? await Task.sleep(for: .seconds(1.5))
            }
            print("[SGSteps] done")
        }
    }

    private func run(_ step: String, _ m: AppModel) async {
        let (verb, arg) = step.split(separator: ":", maxSplits: 1).map(String.init).splitPair
        print("[SGSteps] \(verb) \(arg)")
        let envs = m.devices.flatMap(\.envs).filter { $0.producer.online }
        let env = currentEnv(m) ?? envs.first
        switch verb {
        case "wait":
            try? await Task.sleep(for: .seconds(Double(arg) ?? 1))
        case "link":
            // A `splitgrid://` link, as a Bark push opens it.
            if let url = URL(string: arg) { m.openLink(url) }
        case "open":
            if arg == "window", let e = env {
                m.tab = .devices
                m.path = [.window(e.producer.producerId)]
            } else if arg.hasPrefix("workspace"), let e = env {
                let name = arg.split(separator: "=", maxSplits: 1).dropFirst().first.map(String.init)
                let w = e.workspaces.first { w in name.map { w.name.localizedCaseInsensitiveContains($0) } ?? !w.panes.isEmpty }
                if let w {
                    m.tab = .devices
                    m.path = [.window(e.producer.producerId), .workspace(producerId: e.producer.producerId, workspaceId: w.id)]
                }
            } else if arg.hasPrefix("session=") {
                let want = String(arg.dropFirst("session=".count))
                for e in envs {
                    if let s = e.producer.sessions.first(where: { $0.parentId == nil && ($0.state == want || ($0.title ?? "").localizedCaseInsensitiveContains(want)) })
                        ?? e.producer.sessions.first(where: { ($0.title ?? "").localizedCaseInsensitiveContains(want) })
                    {
                        m.openFromNotification(Selection(producerId: e.producer.producerId, sessionId: s.id))
                        break
                    }
                }
            }
        case "file":
            // The first file named in the open session whose name contains `arg`.
            if let sel = m.selection,
                let f = (m.view.items[sel.key] ?? []).flatMap({ $0.files ?? [] }).first(where: { arg.isEmpty || $0.name.localizedCaseInsensitiveContains(arg) })
            {
                m.files.open(f, sel)
            }
        case "attach":
            guard let sel = m.selection else { return }
            let url = URL(fileURLWithPath: arg)
            let dest = m.attachDest(sel)
            if let data = try? Data(contentsOf: url), prepareImage(data, maxSide: 8) != nil {
                await m.attachImage(data, name: url.deletingPathExtension().lastPathComponent, dest)
            } else {
                await m.attachFile(url, dest)
            }
        case "paste":
            guard let sel = m.selection else { return }
            UIPasteboard.general.string = arg.replacingOccurrences(of: "\\n", with: "\n")
            m.paste(UIPasteboard.general.itemProviders, sel)
        case "pasteLong":
            // A paste over the limit: `arg` repeated to 5000 characters.
            guard let sel = m.selection else { return }
            UIPasteboard.general.string = String(String(repeating: arg.isEmpty ? "x" : arg, count: 5000).prefix(5000))
            m.paste(UIPasteboard.general.itemProviders, sel)
        case "pasteImage":
            guard let sel = m.selection, let image = UIImage(contentsOfFile: arg) else { return }
            UIPasteboard.general.image = image
            m.paste(UIPasteboard.general.itemProviders, sel)
        case "send":
            if let sel = m.selection { m.debugComposerSend(sel) }
        case "back":
            if !m.path.isEmpty { m.path.removeLast() }
        case "prompt":
            if let sel = m.selection { m.sendFromChat(.prompt(text: arg), sel) }
        case "resume":
            if let sel = m.selection, let r = m.view.producers[sel.producerId]?.resumable?[sel.sessionId]?.first {
                m.sendFromChat(.prompt(text: resumePrompt(r)), sel)
            }
        case "interrupt":
            if let sel = m.selection { m.sendFromChat(.interrupt, sel) }
        case "permission":
            if let sel = m.selection, let key = m.session(sel)?.pending?.key { m.sendFromChat(.permission(key: key, option: Int(arg) ?? 1), sel) }
        case "answer", "other":
            guard let sel = m.selection, case .question(let key?, let qs)? = m.session(sel)?.pending else { return }
            let picks = arg.split(separator: ",").compactMap { Int($0) }
            let answers = qs.enumerated().map { i, q in
                verb == "other" && canTypeOther(q) ? Answer(picks: [], other: arg) : Answer(picks: q.multi ? (picks.isEmpty ? [1] : picks) : [picks.indices.contains(i) ? picks[i] : 1])
            }
            m.sendFromChat(.answer(key: key, answers: answers), sel)
        case "spawn":
            if case .workspace(let pid, let wid)? = m.path.last {
                m.spawn(producerId: pid, workspaceId: wid, launcher: arg)
            }
        case "present":
            if arg == "settings" { m.tab = .settings } else { m.debugPresent = arg }
        case "wsActivate":
            if case .workspace(let pid, let wid)? = m.path.last { _ = m.track(.wsActivate(workspaceId: wid), producerId: pid) }
        case "wsCreate":
            if let e = env { _ = m.track(.wsCreate(name: arg.isEmpty ? nil : arg, cwd: nil), producerId: e.producer.producerId) }
        case "scrollTop":
            // The open chat to its first laid-out row, as if the person scrolled up there.
            NotificationCenter.default.post(name: .sgScrollTop, object: nil)
        case "close":
            if let sel = m.selection, let s = m.session(sel) { m.closePane(sel, paneId: s.paneId) }
        default:
            print("[SGSteps] unknown step \(step)")
        }
    }

    private func currentEnv(_ m: AppModel) -> EnvNode? {
        for r in m.path.reversed() {
            switch r {
            case .window(let pid), .workspace(let pid, _): return m.env(pid)
            case .session(let s): return m.env(s.producerId)
            }
        }
        return nil
    }
}

extension Array where Element == String {
    fileprivate var splitPair: (String, String) { (first ?? "", count > 1 ? self[1] : "") }
}

extension Notification.Name {
    static let sgScrollTop = Notification.Name("SGScrollTop")
}
