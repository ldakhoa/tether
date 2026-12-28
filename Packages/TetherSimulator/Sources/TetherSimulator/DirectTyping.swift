import Foundation
import TetherCore
import TetherViewProbe

struct DirectTyping {
    /// What a run that asked for direct typing hears when the app in front is not on the list.
    static let notListed = "Direct typing needs the app under test in front, listed by this Mac's operator in TETHER_SIMULATOR_TEXT_APPS. Nothing was typed."

    let bundles: Set<String>
    let webBundles: Set<String>

    init?(_ setting: String?, webApps: String? = nil) {
        guard [setting, webApps].contains(where: { $0?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false }) else { return nil }
        webBundles = Self.identifiers(webApps ?? "")
        bundles = Self.identifiers(setting ?? "").union(webBundles)
    }

    private static func identifiers(_ setting: String) -> Set<String> {
        Set(setting.split(separator: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty && !$0.contains("*") && !$0.lowercased().hasPrefix("com.apple.") })
    }

    func checksKeyboardText(_ text: String) -> Bool {
        !webBundles.isEmpty && text.utf8.count > 1 && text.utf8.allSatisfy { (32...126).contains($0) }
    }

    func allows(_ app: AppInfo) -> Bool {
        !app.isSystemApp && bundles.contains(app.bundleID)
    }

    static func confirm(_ outcome: SimulatorTextInput.Outcome) throws {
        switch outcome {
        case .changed, .identical: return
        case .unchanged, .refused: throw DeviceError.operationFailed(PasteField.typingWarning)
        case .unsupported: throw DeviceError.operationFailed("Direct typing requires a native text field or text view.")
        case .unavailable: throw DeviceError.operationFailed("Launch the app through Tether and focus an editable field for direct typing.")
        case .unknown: throw DeviceError.operationFailed("Direct typing was not confirmed. Check the field before trying again.")
        }
    }
}

extension SimulatorSession {
    public func checkAutoReplacement(_ text: String) async throws {
        guard capabilities.contains(.sandboxed), let policy = directTyping else { return }
        try checkOpen()
        try Task.checkCancellation()
        try await policy.checkSandboxReplacement(text) { try await self.foregroundApp() }
    }
}

extension DirectTyping {
    /// With a direct typing policy, auto never pastes non-keyboard text. The sandbox
    /// blocks the helper, including for printable strings sent to opted-in web apps.
    func checkSandboxReplacement(_ text: String, foreground: () async throws -> AppInfo?) async throws {
        if USKeyboardLayout.keystrokes(for: text) != nil {
            guard checksKeyboardText(text) else { return }
            let app = try? await foreground()
            try Task.checkCancellation()
            if let app, app.processID != nil, !(allows(app) && webBundles.contains(app.bundleID)) {
                return
            }
        }
        throw DeviceError.operationFailed("The simulator sandbox blocks automatic typing for this text. The field was not cleared. Use keys for US keyboard input.")
    }
}
