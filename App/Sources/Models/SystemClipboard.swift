import AppKit
import TetherCore

/// The Mac's clipboard (`NSPasteboard.general`), for Send Clipboard and Get Clipboard. Only the
/// live app uses it: the demo and the tests keep a `MemoryClipboard`.
@MainActor
final class SystemClipboard: TextClipboard {
    var text: String? { NSPasteboard.general.string(forType: .string) }

    func setText(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }
}
