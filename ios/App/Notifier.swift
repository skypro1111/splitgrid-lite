import Foundation
import SplitGridKit
import UserNotifications

/// Local notifications while the app runs (there is no push): a session needs the person, or finished. Permission
/// is asked for the first time one would be shown, not at launch.
@MainActor
final class Notifier: NSObject, UNUserNotificationCenterDelegate {
    var onOpen: ((Selection) -> Void)?
    var appActive = true
    private var asked = false
    private var allowed = false

    override init() {
        super.init()
        UNUserNotificationCenter.current().delegate = self
    }

    func post(_ alert: SessionAlert, session: Session, windowName: String, selection: Selection) {
        let content = UNMutableNotificationContent()
        let name = session.title.flatMap { $0.isEmpty ? nil : $0 } ?? "\(agentLabel(session.agent)) session"
        switch alert {
        case .permission(let tool, let summary):
            content.title = "Permission needed"
            content.body = summary.isEmpty ? "\(name): \(tool)" : "\(name): \(summary)"
        case .question(let q):
            content.title = "Question from \(agentLabel(session.agent))"
            content.body = q.isEmpty ? name : "\(name): \(q)"
        case .waiting:
            content.title = "Waiting for you"
            content.body = name
        case .finished:
            content.title = "Finished"
            content.body = name
        }
        if !windowName.isEmpty { content.subtitle = windowName }
        content.sound = .default
        content.threadIdentifier = selection.key
        content.userInfo = ["producerId": selection.producerId, "sessionId": selection.sessionId]
        let req = UNNotificationRequest(identifier: "\(selection.key)#\(UUID().uuidString)", content: content, trigger: nil)
        Task {
            if !asked {
                asked = true
                let center = UNUserNotificationCenter.current()
                let st = await center.notificationSettings().authorizationStatus
                if st == .notDetermined {
                    allowed = (try? await center.requestAuthorization(options: [.alert, .sound, .badge])) ?? false
                } else {
                    allowed = st == .authorized || st == .provisional || st == .ephemeral
                }
            }
            guard allowed else { return }
            try? await UNUserNotificationCenter.current().add(req)
        }
    }

    func setBadge(_ n: Int) {
        guard allowed else { return }
        UNUserNotificationCenter.current().setBadgeCount(n)
    }

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        [.banner, .list, .sound]
    }

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        let info = response.notification.request.content.userInfo
        guard let pid = info["producerId"] as? String, let sid = info["sessionId"] as? String else { return }
        await MainActor.run { self.onOpen?(Selection(producerId: pid, sessionId: sid)) }
    }
}
