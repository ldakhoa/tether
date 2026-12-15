import Foundation
import TetherCore
import TetherViewProbe

struct DirectTyping {
    let bundles: Set<String>

    init?(_ setting: String?) {
        guard let setting, !setting.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        bundles = Set(setting.split(separator: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty && !$0.contains("*") && !$0.lowercased().hasPrefix("com.apple.") })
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
