import Foundation
import TetherCore

/// A real device's general pasteboard, through `devicectl device pasteboard` (CoreDevice's
/// pasteboard service, the one Xcode's Device Hub uses). It needs neither the test runner nor an
/// app on the device: the device only has to be paired and in Developer Mode.
extension PhysicalDeviceSession {
    /// The most text `pasteText` puts on the pasteboard, as on a simulator.
    static let maximumPasteboardBytes = 256 * 1024

    /// Puts the text on the device's pasteboard as plain UTF-8 text and, with `insert`, presses
    /// Command-V on the device's keyboard, which pastes into the focused field.
    public func pasteText(_ text: String, insert: Bool) async throws {
        guard text.utf8.count <= Self.maximumPasteboardBytes else {
            throw DeviceError.operationFailed("Pasteboard text is limited to 256 KiB of UTF-8.")
        }
        // devicectl reads the text from a file: Tether's process runner gives it no input.
        let directory = FileManager.default.temporaryDirectory.appending(path: "tether-physical", directoryHint: .isDirectory)
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let file = directory.appending(path: "pasteboard-\(UUID().uuidString).txt")
        try Data(text.utf8).write(to: file, options: [.atomic])
        defer { try? FileManager.default.removeItem(at: file) }
        try await deviceCtl.check(
            Self.pasteboardCopyArguments(deviceID: device.id.rawValue, file: file),
            operation: "put text on the pasteboard", deviceName: device.name, timeout: .seconds(20))
        if insert {
            // USB HID keyboard usage for V.
            try await press(Keystroke(key: HIDKey(0x19), modifiers: .command))
        }
    }

    /// The text on the device's pasteboard, or nil when it holds none. devicectl looks for plain
    /// text, then a URL, and prints nothing when there is neither.
    public func pasteboardText() async throws -> String? {
        let data = try await deviceCtl.standardOutput(
            Self.pasteboardPasteArguments(deviceID: device.id.rawValue),
            operation: "read the pasteboard", deviceName: device.name, timeout: .seconds(20))
        guard !data.isEmpty else { return nil }
        return String(decoding: data, as: UTF8.self)
    }

    static func pasteboardCopyArguments(deviceID: String, file: URL) -> [String] {
        ["device", "pasteboard", "copy", "--device", deviceID, "--file", file.path]
    }

    static func pasteboardPasteArguments(deviceID: String) -> [String] {
        ["device", "pasteboard", "paste", "--device", deviceID]
    }
}
