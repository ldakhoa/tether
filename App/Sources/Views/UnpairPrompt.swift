import Foundation

/// The words of the Unpair… confirmation, in one place so the sidebar's dialog and the tests that
/// check or draw it use the same text.
enum UnpairPrompt {
    static let buttonTitle = "Unpair"

    static func title(for deviceName: String) -> String {
        "Unpair “\(deviceName)”?"
    }

    static func message(for deviceName: String) -> String {
        "This Mac will stop trusting “\(deviceName)”, and its mirror and any agent session on it will close. To use it again, connect it with a cable, unlock it and tap Trust on the device."
    }
}
