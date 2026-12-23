import TetherCore

/// How text reaches an Android device's focused field, decided from what the session has.
///
/// An emulator with a window of its own passes its clipboard on to the Mac's, so nothing Tether
/// types there may go through the device's clipboard: what its keys can type is typed, and the
/// rest is refused with `sharedClipboard`, as a simulator refuses it while the Mac syncs
/// pasteboards.
struct AndroidTyping: Sendable, Equatable {
    enum Route: Sendable, Equatable {
        /// The emulator's own keyboard events, over gRPC, for text of at most `burst` characters.
        case emulatorKeys
        /// On the emulator's clipboard in pieces, each pasted.
        case emulatorClipboard
        /// Tether's agent on a real device.
        case agent
        /// The one-shot paste helper, which puts the text on the device's clipboard and pastes it.
        case pasteHelper
        /// `input text` on the device, line by line.
        case input
    }

    var hasController: Bool
    var injectsKeys: Bool
    var hasAgent: Bool
    var hasPasteHelper: Bool
    /// The emulator has a window, which shares its clipboard with the Mac's.
    var sharesClipboard: Bool

    /// The longest text the emulator's keyboard is given. The emulator sends all of its key events
    /// at once, and once 64 wait Linux drops every one of them, which neither the emulator nor
    /// Android reports. A character takes four, a shifted one eight.
    static let burst = 7

    static let sharedClipboard =
        "This emulator has a window of its own, which shares its clipboard with this Mac's, so Tether "
        + "does not put text on it: only what the emulator's keys type goes in. An emulator that Tether "
        + "starts has no window and takes any text."

    func route(for text: String) throws -> Route {
        let scalars = text.unicodeScalars
        let isPrintableASCII = scalars.allSatisfy { $0.value >= 32 && $0.value < 127 }
        if hasController, !injectsKeys, isPrintableASCII, scalars.count <= Self.burst { return .emulatorKeys }
        if sharesClipboard {
            // `input text` types ASCII, and a new line is pressed as Enter.
            guard scalars.allSatisfy({ $0 == "\n" || ($0.value >= 32 && $0.value < 127) }) else {
                throw DeviceError.operationFailed(Self.sharedClipboard)
            }
            return .input
        }
        if hasController, AndroidSession.pastesWholeText(
            bytes: text.utf8.count, typedByInput: injectsKeys || isPrintableASCII)
        {
            return .emulatorClipboard
        }
        if hasAgent { return .agent }
        if !isPrintableASCII, hasPasteHelper { return .pasteHelper }
        return .input
    }
}
