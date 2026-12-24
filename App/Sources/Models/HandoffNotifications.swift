import AppKit
import Foundation
import Observation
import TetherCore
import UserNotifications

/// Whether Tether may post notifications.
enum NotificationPermission: Sendable, Equatable {
    /// Not read yet.
    case unknown
    /// The person was never asked.
    case notDetermined
    case denied
    case allowed
}

/// What one notification for a request says.
struct HandoffNotification: Equatable, Sendable {
    static let category = "dev.tether.handoff"
    /// A request Automation could do, with a passcode saved: Let Tether Do It on top.
    static let automationCategory = "dev.tether.handoff.automation"
    /// The same for a prompt nobody waits for, which has nothing to answer.
    static let automationPromptCategory = "dev.tether.handoff.automation.prompt"

    let requestID: UUID
    let title: String
    let subtitle: String
    let body: String
    let deviceID: DeviceID?
    /// Offers Let Tether Do It (Settings ▸ Automation).
    var offersAutomation = false
    /// An agent waits for I'm Done or Decline.
    var isAwaited = true

    /// Which buttons it has; none for a prompt that nobody waits for and Tether cannot answer.
    var categoryIdentifier: String {
        switch (offersAutomation, isAwaited) {
        case (true, true): Self.automationCategory
        case (true, false): Self.automationPromptCategory
        case (false, true): Self.category
        case (false, false): ""
        }
    }
}

/// What the person chose on a notification.
enum HandoffNotificationAction: String, Sendable, CaseIterable {
    case done = "dev.tether.handoff.done"
    case decline = "dev.tether.handoff.decline"
    /// A click on the notification itself.
    case open = "dev.tether.handoff.open"
    /// Let Tether Do It: sets Automation to always allow, then enters the saved passcode.
    case allowAlways = "dev.tether.handoff.automation.always"
    /// Let Tether Do It until Tether quits.
    case allowThisSession = "dev.tether.handoff.automation.session"

    var title: String {
        switch self {
        case .done: "I’m Done"
        case .decline: "Decline"
        case .open: "Show"
        case .allowAlways: "Let Tether Do It Always"
        case .allowThisSession: "Let Tether Do It This Session"
        }
    }

    /// The buttons of a notification that offers Let Tether Do It.
    static let automationActions: [HandoffNotificationAction] = [.allowThisSession, .allowAlways, .done, .decline]
    static let automationPromptActions: [HandoffNotificationAction] = [.allowThisSession, .allowAlways]
}

/// The Mac's notification centre, as the notifier uses it. Tests use a fake: they must never ask
/// this Mac for permission or post a notification.
@MainActor
protocol HandoffNotificationCenter: AnyObject {
    /// Set by the notifier: what the person chose on one of its notifications.
    var onResponse: ((_ requestID: UUID, _ deviceID: DeviceID?, _ action: HandoffNotificationAction) -> Void)? { get set }
    func permission() async -> NotificationPermission
    /// Asks the person. Returns what they chose.
    func requestPermission() async -> NotificationPermission
    func post(_ notification: HandoffNotification) async
    func remove(_ requestIDs: [UUID])
    /// System Settings ▸ Notifications ▸ Tether.
    func openSystemSettings()
}

/// Posts a Mac notification for each new request the person cannot see, and removes it when the
/// request ends. Asks for permission the first time a notification is needed, not at launch.
@MainActor
@Observable
final class HandoffNotifier {
    /// The last permission read; Settings shows it.
    private(set) var permission: NotificationPermission = .unknown

    @ObservationIgnored private let center: any HandoffNotificationCenter
    /// Whether Tether is the frontmost app.
    @ObservationIgnored var isAppActive: () -> Bool = { false }
    /// Whether a window shows the device (nil: a request without a device, shown in the main
    /// window).
    @ObservationIgnored var isShown: (DeviceID?) -> Bool = { _ in false }
    @ObservationIgnored var deviceName: (DeviceID) -> String? = { _ in nil }
    /// Answers a request from a notification's action.
    @ObservationIgnored var answer: ((UUID, HandoffOutcome) -> Void)?
    /// Shows the window with the request's device selected.
    @ObservationIgnored var show: ((DeviceID?) -> Void)?
    /// Whether Automation could do the request with a saved passcode (Settings ▸ Automation).
    @ObservationIgnored var offersAutomation: (HandoffCenter.Item) -> Bool = { _ in false }
    /// Let Tether Do It from a notification, with the mode the person chose.
    @ObservationIgnored var letTetherDoIt: ((UUID, AutomationMode) -> Void)?
    @ObservationIgnored private var askedForPermission = false
    @ObservationIgnored private var asking: Task<NotificationPermission, Never>?
    /// Requests that still want their notification.
    @ObservationIgnored private var wanted: Set<UUID> = []
    @ObservationIgnored private var posted: Set<UUID> = []

    init(center: any HandoffNotificationCenter) {
        self.center = center
        center.onResponse = { [weak self] id, device, action in self?.handle(id, device, action) }
    }

    /// Whether a new request needs a notification: not while the person is looking at it.
    func needsNotification(_ item: HandoffCenter.Item) -> Bool {
        !(isAppActive() && isShown(item.deviceID))
    }

    /// A request joined the centre. Returns the work that posts its notification, if any.
    @discardableResult
    func requestAdded(_ item: HandoffCenter.Item) -> Task<Void, Never>? {
        guard needsNotification(item) else { return nil }
        let id = item.id
        wanted.insert(id)
        let content = content(for: item)
        return Task { [weak self] in
            guard let self else { return }
            guard await ensurePermission() == .allowed, wanted.contains(id) else { return }
            await center.post(content)
            posted.insert(id)
            // Answered while it was being posted.
            if !wanted.contains(id) { withdrawNotification(id) }
        }
    }

    /// A request left the centre, however it ended: its notification goes too.
    func requestRemoved(_ item: HandoffCenter.Item) {
        wanted.remove(item.id)
        withdrawNotification(item.id)
    }

    private func withdrawNotification(_ id: UUID) {
        guard posted.remove(id) != nil else { return }
        center.remove([id])
    }

    func content(for item: HandoffCenter.Item) -> HandoffNotification {
        var content = HandoffNotifier.content(for: item, deviceName: item.deviceID.flatMap(deviceName))
        content.offersAutomation = offersAutomation(item)
        return content
    }

    static func content(for item: HandoffCenter.Item, deviceName: String?) -> HandoffNotification {
        let device = deviceName ?? item.deviceID?.rawValue
        let requester = HandoffTitle.requester(of: item)
        return HandoffNotification(
            requestID: item.id,
            title: item.title,
            subtitle: [device, requester].compactMap { $0 }.joined(separator: " · "),
            body: item.request.message,
            deviceID: item.deviceID,
            isAwaited: item.origin == .agent
        )
    }

    /// What the person chose on a notification. macOS has removed it by then.
    func handle(_ id: UUID, _ deviceID: DeviceID?, _ action: HandoffNotificationAction) {
        posted.remove(id)
        switch action {
        case .done: answer?(id, .done)
        case .decline: answer?(id, .declined)
        case .open: show?(deviceID)
        case .allowAlways: letTetherDoIt?(id, .always)
        case .allowThisSession: letTetherDoIt?(id, .untilQuit)
        }
    }

    // MARK: Permission

    /// Reads the permission and, the first time it was never asked for, asks.
    @discardableResult
    func ensurePermission() async -> NotificationPermission {
        let current = await center.permission()
        permission = current
        guard current == .notDetermined else { return current }
        if let asking { return await asking.value }
        if askedForPermission { return permission }
        askedForPermission = true
        let center = center
        let task = Task { await center.requestPermission() }
        asking = task
        let result = await task.value
        asking = nil
        permission = result
        return result
    }

    /// Reads the permission without asking, for Settings.
    func refreshPermission() async {
        permission = await center.permission()
    }

    func openSystemSettings() {
        center.openSystemSettings()
    }
}

/// `UNUserNotificationCenter`, in the live app only.
@MainActor
final class SystemHandoffNotificationCenter: NSObject, HandoffNotificationCenter, ApprovalNotificationCenter, UNUserNotificationCenterDelegate {
    var onResponse: ((UUID, DeviceID?, HandoffNotificationAction) -> Void)?
    var onApprovalResponse: ((UUID, ApprovalNotificationAction) -> Void)?

    private nonisolated static let requestKey = "requestID"
    private nonisolated static let deviceKey = "deviceID"
    private nonisolated static let approvalKey = "approvalID"

    override init() {
        super.init()
        let center = UNUserNotificationCenter.current()
        center.delegate = self
        let actions = [HandoffNotificationAction.done, .decline].map {
            UNNotificationAction(identifier: $0.rawValue, title: $0.title, options: [])
        }
        center.setNotificationCategories(Self.automationCategories.union([
            UNNotificationCategory(identifier: HandoffNotification.category, actions: actions, intentIdentifiers: []),
        ]))
    }

    /// Adds the approvals' buttons, for `tether headless`; the window's panel answers them
    /// otherwise.
    func registerApprovalActions() {
        let handoffActions = [HandoffNotificationAction.done, .decline].map {
            UNNotificationAction(identifier: $0.rawValue, title: $0.title, options: [])
        }
        let approvalActions = { (actions: [ApprovalNotificationAction]) in
            actions.map { UNNotificationAction(identifier: $0.rawValue, title: $0.title, options: $0 == .deny ? [.destructive] : []) }
        }
        UNUserNotificationCenter.current().setNotificationCategories(Self.automationCategories.union([
            UNNotificationCategory(identifier: HandoffNotification.category, actions: handoffActions, intentIdentifiers: []),
            UNNotificationCategory(
                identifier: ApprovalNotification.category,
                actions: approvalActions([.allow, .allowForRun, .deny]), intentIdentifiers: []
            ),
            UNNotificationCategory(
                identifier: ApprovalNotification.erasingCategory,
                actions: approvalActions([.allow, .deny]), intentIdentifiers: []
            ),
            UNNotificationCategory(
                identifier: ApprovalNotification.stoppableCategory,
                actions: approvalActions([.allow, .dontAskAgain, .deny]), intentIdentifiers: []
            ),
        ]))
    }

    func post(_ notification: ApprovalNotification) async {
        let content = UNMutableNotificationContent()
        content.title = notification.title
        content.subtitle = notification.subtitle
        content.body = notification.body
        content.categoryIdentifier = notification.categoryIdentifier
        content.sound = .default
        content.userInfo = [Self.approvalKey: notification.requestID.uuidString]
        let request = UNNotificationRequest(identifier: notification.requestID.uuidString, content: content, trigger: nil)
        try? await UNUserNotificationCenter.current().add(request)
    }

    func permission() async -> NotificationPermission {
        await withCheckedContinuation { continuation in
            UNUserNotificationCenter.current().getNotificationSettings { settings in
                let permission: NotificationPermission = switch settings.authorizationStatus {
                case .notDetermined: .notDetermined
                case .denied: .denied
                default: .allowed
                }
                continuation.resume(returning: permission)
            }
        }
    }

    func requestPermission() async -> NotificationPermission {
        let granted = (try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound])) ?? false
        return granted ? .allowed : .denied
    }

    /// Requests Automation could do: Let Tether Do It, then the usual buttons where an agent waits.
    private static var automationCategories: Set<UNNotificationCategory> {
        let kinds = [
            (HandoffNotification.automationCategory, HandoffNotificationAction.automationActions),
            (HandoffNotification.automationPromptCategory, HandoffNotificationAction.automationPromptActions),
        ]
        return Set(kinds.map { identifier, actions in
            let buttons = actions.map { UNNotificationAction(identifier: $0.rawValue, title: $0.title, options: []) }
            return UNNotificationCategory(identifier: identifier, actions: buttons, intentIdentifiers: [])
        })
    }

    func post(_ notification: HandoffNotification) async {
        let content = UNMutableNotificationContent()
        content.title = notification.title
        content.subtitle = notification.subtitle
        content.body = notification.body
        content.categoryIdentifier = notification.categoryIdentifier
        content.sound = .default
        var info = [Self.requestKey: notification.requestID.uuidString]
        if let device = notification.deviceID { info[Self.deviceKey] = device.rawValue }
        content.userInfo = info
        let request = UNNotificationRequest(identifier: notification.requestID.uuidString, content: content, trigger: nil)
        try? await UNUserNotificationCenter.current().add(request)
    }

    func remove(_ requestIDs: [UUID]) {
        let ids = requestIDs.map(\.uuidString)
        let center = UNUserNotificationCenter.current()
        center.removePendingNotificationRequests(withIdentifiers: ids)
        center.removeDeliveredNotifications(withIdentifiers: ids)
    }

    func openSystemSettings() {
        let bundle = Bundle.main.bundleIdentifier ?? ""
        if let url = URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension?id=\(bundle)") {
            NSWorkspace.shared.open(url)
        }
    }

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        let info = response.notification.request.content.userInfo
        let id = (info[Self.requestKey] as? String).flatMap(UUID.init(uuidString:))
        let device = (info[Self.deviceKey] as? String).map { DeviceID($0) }
        let actionID = response.actionIdentifier
        completionHandler()
        if let approval = (info[Self.approvalKey] as? String).flatMap(UUID.init(uuidString:)) {
            // A click on the notification itself answers nothing: the terminal still asks.
            guard let action = ApprovalNotificationAction(rawValue: actionID) else { return }
            Task { @MainActor in self.onApprovalResponse?(approval, action) }
            return
        }
        guard let id else { return }
        let action: HandoffNotificationAction? = actionID == UNNotificationDefaultActionIdentifier
            ? .open
            : HandoffNotificationAction(rawValue: actionID)
        guard let action else { return }
        Task { @MainActor in self.onResponse?(id, device, action) }
    }

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        // Posted only when the person cannot see the request, so show it even while Tether is
        // frontmost (the device is then in no window).
        completionHandler([.banner, .list, .sound])
    }
}

/// Posts nothing and never asks. The demo and the test host use it.
@MainActor
final class SilentHandoffNotificationCenter: HandoffNotificationCenter {
    var onResponse: ((UUID, DeviceID?, HandoffNotificationAction) -> Void)?

    func permission() async -> NotificationPermission { .allowed }
    func requestPermission() async -> NotificationPermission { .allowed }
    func post(_ notification: HandoffNotification) async {}
    func remove(_ requestIDs: [UUID]) {}
    func openSystemSettings() {}
}
