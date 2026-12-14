import Foundation

/// The text on a clipboard: the Mac's own in the app (`NSPasteboard.general`), or one held in
/// memory in the demo, in tests and wherever nothing may reach the Mac's clipboard.
@MainActor
public protocol TextClipboard: AnyObject {
    /// The clipboard's text, or nil when it holds none.
    var text: String? { get }
    /// Replaces what is on the clipboard with `text`.
    func setText(_ text: String)
}

/// A clipboard that lives in memory and never reaches the Mac's.
@MainActor
public final class MemoryClipboard: TextClipboard {
    public private(set) var text: String?

    public init(text: String? = nil) {
        self.text = text
    }

    public func setText(_ text: String) {
        self.text = text
    }
}

/// Send Clipboard and Get Clipboard: text between the Mac's clipboard and a device's pasteboard
/// (clipboard on Android). Copying and pasting on the device itself goes through the device's
/// own pasteboard and never needs this.
public enum ClipboardTransfer {
    public enum Outcome: Equatable, Sendable {
        /// The Mac's text is on the device's pasteboard.
        case sent
        /// The device's text is on the Mac's clipboard.
        case received
        /// There was nothing to send: the Mac's clipboard holds no text.
        case nothingToSend
        /// There was nothing to get: the device's pasteboard holds no text.
        case nothingToReceive
    }

    /// Puts the clipboard's text on the device's pasteboard without pasting it.
    @MainActor
    public static func send(from clipboard: any TextClipboard, to session: any DeviceSession) async throws -> Outcome {
        guard let text = clipboard.text, !text.isEmpty else { return .nothingToSend }
        try await session.pasteText(text, insert: false)
        return .sent
    }

    /// Puts the device pasteboard's text on the clipboard. The clipboard is left as it was when
    /// the device holds no text or cannot be read.
    @MainActor
    public static func receive(from session: any DeviceSession, into clipboard: any TextClipboard) async throws -> Outcome {
        guard let text = try await session.pasteboardText(), !text.isEmpty else { return .nothingToReceive }
        clipboard.setText(text)
        return .received
    }
}
