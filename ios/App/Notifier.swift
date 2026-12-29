import Foundation
import SplitGridKit
import UserNotifications

/// Local notifications while the app runs: a session needs the person, or finished. Permission is asked for the
/// first time one would be shown, or when the relay can push to this phone natively (then right after sign-in).
@MainActor
final class Notifier: NSObject, UNUserNotificationCenterDelegate {
    var onOpen: ((Selection) -> Void)?
    var isMutedAll: (() -> Bool)?
    var appActive = true
    private var asked = false
    private var allowed = false

    override init() {
        super.init()
        UNUserNotificationCenter.current().delegate = self
    }

    /// Laid out like the relay's pushes: the agent and what happened, then window › workspace, then the
    /// latest message / permission / question (falling back to the session title only when there is no text).
    func post(_ alert: SessionAlert, session: Session, lastText: String = "", windowName: String, workspaceName: String, selection: Selection) {
        guard isMutedAll?() != true else { return }
        let content = UNMutableNotificationContent()
        let agent = agentLabel(session.agent)
        var what = ""
        switch alert {
        case .permission(let tool, let summary):
            content.title = "\(agent) · Permission needed"
            what = summary.isEmpty ? tool : "\(tool): \(summary)"
        case .question(let q):
            content.title = "\(agent) · Question"
            if case .question(_, let qs)? = session.pending, !qs.isEmpty {
                what = qs.map { q in ([q.question] + q.options.enumerated().map { "\($0.offset + 1). \($0.element.label)" }).joined(separator: "\n") }
                    .joined(separator: "\n\n")
            } else {
                what = q
            }
        case .waiting:
            content.title = "\(agent) · Waiting for you"
            what = plainNotificationText(lastText)
        case .finished:
            content.title = "\(agent) · Finished"
            what = plainNotificationText(lastText)
        }
        let trimmedWhat = what.trimmingCharacters(in: .whitespacesAndNewlines)
        let head = session.title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let body = !trimmedWhat.isEmpty ? trimmedWhat : !head.isEmpty ? head : "\(agent) session"
        content.body = body.count > 400 ? String(body.prefix(399)).trimmingCharacters(in: .whitespacesAndNewlines) + "…" : body
        content.subtitle = [windowName, workspaceName].filter { !$0.isEmpty }.joined(separator: " › ")
        content.sound = .default
        content.threadIdentifier = selection.key
        content.userInfo = ["producerId": selection.producerId, "sessionId": selection.sessionId]
        let req = UNNotificationRequest(identifier: "\(selection.key)#\(UUID().uuidString)", content: content, trigger: nil)
        Task {
            if !asked { _ = await authorize() }
            guard allowed else { return }
            try? await UNUserNotificationCenter.current().add(req)
        }
    }

    private func plainNotificationText(_ md: String) -> String {
        let trimmed = md.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }
        let lines = trimmed.components(separatedBy: .newlines).compactMap { line -> String? in
            let s = line.trimmingCharacters(in: .whitespaces)
            if s.hasPrefix("```") { return nil }
            let strippedHeading = s.replacingOccurrences(of: #"^#{1,6}\s+"#, with: "", options: .regularExpression)
            return strippedHeading
                .replacingOccurrences(of: #"\*\*([^*\n]+)\*\*"#, with: "$1", options: .regularExpression)
                .replacingOccurrences(of: #"`([^`\n]+)`"#, with: "$1", options: .regularExpression)
        }
        return lines.joined(separator: "\n")
            .replacingOccurrences(of: #"\n{3,}"#, with: "\n\n", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Asks for permission if never asked, else reads it (the person may have changed it in iOS Settings).
    func authorize() async -> Bool {
        asked = true
        let center = UNUserNotificationCenter.current()
        let st = await center.notificationSettings().authorizationStatus
        if st == .notDetermined {
            allowed = (try? await center.requestAuthorization(options: [.alert, .sound, .badge])) ?? false
        } else {
            allowed = st == .authorized || st == .provisional || st == .ephemeral
        }
        return allowed
    }

    func setBadge(_ n: Int) {
        guard allowed else { return }
        UNUserNotificationCenter.current().setBadgeCount(n)
    }

    // Completion-handler forms, finished on the main thread: with the `async` forms the system completed a tap that
    // launched the app off the main thread, and UIKit stopped the app ("Call must be made on main thread").
    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping @Sendable (UNNotificationPresentationOptions) -> Void
    ) {
        let info = notification.request.content.userInfo
        let isSessionAlert = (info["producerId"] as? String)?.isEmpty == false && (info["sessionId"] as? String)?.isEmpty == false
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                if isSessionAlert && self.isMutedAll?() == true {
                    completionHandler([])
                } else {
                    completionHandler([.banner, .list, .sound])
                }
            }
        }
    }

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping @Sendable () -> Void
    ) {
        let info = response.notification.request.content.userInfo
        let pid = info["producerId"] as? String
        let sid = info["sessionId"] as? String
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                if let pid, let sid, !pid.isEmpty, !sid.isEmpty { self.onOpen?(Selection(producerId: pid, sessionId: sid)) }
            }
            completionHandler()
        }
    }
}
