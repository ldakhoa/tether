import Foundation
import TetherCore

extension PromptRecognizer {
    // The runtime permission dialog moved from PackageInstaller to PermissionController in
    // Android 10. Its resource IDs identify each action even on a translated device.
    private static let permissionControllers: Set<String> = [
        "com.android.permissioncontroller", "com.google.android.permissioncontroller",
        "com.android.packageinstaller", "com.google.android.packageinstaller",
    ]

    private static let permissionActions: [String: PromptButtonRole] = [
        "permission_allow_button": .allow,
        "permission_allow_always_button": .allow,
        "permission_allow_foreground_only_button": .allowWhileUsing,
        "permission_allow_one_time_button": .allowOnce,
        "permission_allow_all_button": .allowFullAccess,
        "permission_allow_selected_button": .limitAccess,
        "permission_deny_button": .dontAllow,
        "permission_deny_and_dont_ask_again_button": .dontAllow,
        "permission_no_upgrade_button": .dontAllow,
        "permission_no_upgrade_and_dont_ask_again_button": .dontAllow,
        "permission_no_upgrade_one_time_button": .dontAllow,
        "permission_no_upgrade_one_time_and_dont_ask_again_button": .dontAllow,
        "permission_dont_allow_more_selected_button": .dontAllow,
    ]

    /// Only the permission controller's own views qualify. Ordinary Android apps may use the
    /// same text, button positions or even resource IDs as a system dialog.
    func androidPermissionPrompt(in root: UIElement) -> Prompt? {
        guard let owner = root.identifier, Self.permissionControllers.contains(owner) else { return nil }
        let prefix = owner + ":id/"
        let elements = root.flattened()
        let titles = elements.filter { $0.identifier == prefix + "permission_message" }
        guard titles.count == 1, let title = titles[0].label, !title.isEmpty,
            !elements.contains(where: Self.isSecureField)
        else { return nil }

        var actions: [UIElement] = []
        var buttons: [PromptButton] = []
        for view in elements where view.role == "Button" {
            guard let id = view.identifier, id.hasPrefix(prefix),
                let role = Self.permissionActions[String(id.dropFirst(prefix.count))],
                let label = view.label, !label.isEmpty, !view.frame.isEmpty, root.frame.contains(view.center)
            else { continue }
            actions.append(view)
            buttons.append(PromptButton(label: label, role: role, frame: view.frame, isEnabled: view.isEnabled))
        }
        guard !buttons.isEmpty else { return nil }

        let details = elements.filter { $0.identifier == prefix + "detail_message" || $0.identifier == prefix + "permission_rationale_message" }
        let message = details.compactMap(\.label).joined(separator: "\n")
        let request = title.firstMatch(of: /^Allow (.+?) to (.+)$/)
        let subject = request.map { String($0.2) } ?? title
        let normalized = PromptVocabulary.normalize(subject)
        let permission = Self.androidPermissions.first { $0.1.contains(where: normalized.contains) }?.0
            ?? vocabularies.lazy.compactMap { $0.permission(in: subject) }.first ?? .other
        return Prompt(
            kind: .permission, permission: permission, app: Self.quotedName(in: title) ?? request.map { String($0.1) },
            title: title, message: message.isEmpty ? nil : message, buttons: buttons, layout: Self.layout(of: actions),
            frame: Self.span(titles + details + actions), matchedText: true)
    }

    private static let androidPermissions: [(PromptPermission, [String])] = [
        (.location, ["location"]),
        (.camera, ["take pictures", "use the camera"]),
        (.microphone, ["record audio", "use the microphone"]),
        (.notifications, ["send notifications", "send you notifications"]),
        (.storage, ["photos, media", "photos, videos, music", "photos and media"]),
        (.photos, ["photos and videos", "more photos"]),
        (.mediaLibrary, ["music and audio"]),
        (.motion, ["physical activity"]),
        (.bodySensors, ["body sensors", "sensor data about your vital signs"]),
        (.sms, ["sms messages"]),
        (.callLog, ["call logs"]),
        (.phone, ["manage phone calls"]),
    ]
}
