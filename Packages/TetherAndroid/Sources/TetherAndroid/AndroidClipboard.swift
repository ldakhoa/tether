import Foundation
import TetherCore

/// Copy or Cut on an emulator, and the text that put on its clipboard.
///
/// An emulator gives no sign when the text copied is the text its clipboard already holds. So where
/// nothing else shares that clipboard it is emptied before the key, and put back when the key copied
/// nothing, Copy or Cut. A key that copied more than the emulator hands over also reads as nothing,
/// and putting the old text back then replaces that copy in the guest. Where something may share
/// the clipboard it is only read, and the same text copied again reads as nothing copied.
struct EmulatorCopy: Sendable {
    var read: @Sendable () async throws -> String
    var write: @Sendable (String) async throws -> Void
    /// False for an emulator with a window, which passes its clipboard on to the Mac's.
    var mayEmpty: Bool

    func run(
        wait: Duration = ClipboardCopy.wait, interval: Duration = ClipboardCopy.interval,
        press: @Sendable () async throws -> Void
    ) async throws -> String? {
        let before = try await read()
        // Text too long to give back is left where it is.
        let emptied = mayEmpty && !before.isEmpty && before.utf8.count <= EmulatorController.clipboardLimit
        if emptied { try await write("") }
        do {
            let copied = try await ClipboardCopy.run(read: read, press: press, wait: wait, interval: interval)
            if copied == nil, emptied { await putBack(before) }
            return copied
        } catch {
            if emptied { await putBack(before) }
            throw error
        }
    }

    /// In a task of its own, so that a caller who has left does not leave the clipboard empty, and
    /// never over something put there since.
    private func putBack(_ text: String) async {
        await Task {
            guard (try? await read())?.isEmpty == true else { return }
            try? await write(text)
        }.value
    }
}

extension AndroidSession {
    private static let clipboardNeedsGRPC = "The clipboard needs an emulator that Tether controls over gRPC. "
        + "Pasting still types the text."

    public var clipboardUnavailable: String? { controller == nil ? Self.clipboardNeedsGRPC : nil }

    private func clipboardController() throws -> EmulatorController {
        guard let controller else { throw DeviceError.operationFailed(Self.clipboardNeedsGRPC) }
        return controller
    }

    public func clipboardText() async throws -> String {
        try await clipboardController().clipboard()
    }

    public func setClipboardText(_ text: String) async throws {
        let controller = try clipboardController()
        if emulator?.hasWindow == true { throw DeviceError.operationFailed(AndroidTyping.sharedClipboard) }
        try await controller.setClipboard(text)
    }

    /// Presses the Copy or Cut key, which needs no keyboard on the emulator, and waits for text on
    /// its clipboard.
    public func copySelection(cut: Bool) async throws -> String? {
        let controller = try clipboardController()
        let copy = EmulatorCopy(
            read: { try await controller.clipboard() },
            write: { try await controller.setClipboard($0) },
            mayEmpty: emulator?.hasWindow == false)
        let key = cut ? AndroidDebugActions.cutKeyCode : AndroidDebugActions.copyKeyCode
        return try await copy.run {
            try await self.adb.check("input keyevent \(key)", operation: cut ? "cutting" : "copying")
        }
    }
}
