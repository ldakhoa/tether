import Foundation
import UserNotifications

/// What the Reminder row on Your trip says.
enum ReminderState: Equatable, Sendable {
    /// "Remind me"
    case idle
    /// "Reminder set"
    case set
    /// "Notifications are off"
    case off
}

/// The local notification Your trip schedules: five seconds after Remind me, shown as a banner
/// also while the app is in front.
enum Reminders {
    static let identifier = "lakeside-trip-reminder"
    static let delay: TimeInterval = 5

    /// Asks for permission to notify (the system asks the person only the first time) and logs
    /// the answer.
    static func requestPermission() async -> Bool {
        let granted = (try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound, .badge])) ?? false
        AppLog.info("notifications \(granted ? "granted" : "denied")")
        return granted
    }

    static func schedule(language: AppLanguage) async {
        let content = UNMutableNotificationContent()
        content.title = language("Your stay is confirmed")
        content.body = language("Lakeside Cabin, Jun 12 – 15. Confirmation LK-2048.")
        content.sound = .default
        let trigger = UNTimeIntervalNotificationTrigger(timeInterval: delay, repeats: false)
        let request = UNNotificationRequest(identifier: identifier, content: content, trigger: trigger)
        if (try? await UNUserNotificationCenter.current().add(request)) != nil {
            AppLog.info("reminder scheduled")
        }
    }
}

/// Shows notifications while the app is in front, and opens Your trip when one is opened: the
/// reminder, or a remote notification (such as `Assets/trip-push.apns`) whose `link` key holds a
/// `lakeside-demo://` link.
final class NotificationHandler: NSObject, UNUserNotificationCenterDelegate, Sendable {
    private let model: DemoModel

    init(model: DemoModel) {
        self.model = model
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping @Sendable (UNNotificationPresentationOptions) -> Void
    ) {
        completionHandler([.banner, .list, .sound])
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping @Sendable () -> Void
    ) {
        let request = response.notification.request
        let isReminder = request.identifier == Reminders.identifier
        let link = (request.content.userInfo["link"] as? String).flatMap(URL.init(string:))
        let model = model
        Task { @MainActor in
            if isReminder {
                AppLog.info("reminder opened")
                model.showTrip()
            } else if let link {
                model.open(link)
            }
            completionHandler()
        }
    }
}
