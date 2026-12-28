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

    static func confirm(_ outcome: SimulatorTextInput.Outcome, sandboxed: Bool = false) throws {
        switch outcome {
        case .changed, .identical: return
        case .unchanged, .refused: throw DeviceError.operationFailed(PasteField.typingWarning)
        case .unsupported: throw DeviceError.operationFailed("Direct typing requires a native text field or text view.")
        case .helperUnavailable:
            let advice = sandboxed
                ? "Ask the Mac operator to check direct typing support in the simulator sandbox."
                : "Launch the app through Tether to enable direct typing."
            throw DeviceError.operationFailed("Tether could not connect to the app's typing helper. No text was sent. \(advice)")
        case .unavailable: throw DeviceError.operationFailed("Launch the app through Tether and focus an editable field for direct typing.")
        case .unknown: throw DeviceError.operationFailed("Direct typing was not confirmed. Check the field before trying again.")
        }
    }
}
