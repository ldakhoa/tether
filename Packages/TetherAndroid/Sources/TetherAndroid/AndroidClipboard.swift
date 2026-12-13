import Foundation
import Synchronization
import TetherCore

/// What an emulator's clipboard stream has said: the value it held when the stream opened, then
/// each one put on it, the same text again included.
final class EmulatorClipboardEvents: Sendable {
    private struct State {
        var count = 0
        var text = ""
        var ended: (any Error)?
    }

    private let state = Mutex(State())

    func received(_ text: String) {
        state.withLock {
            $0.count += 1
            $0.text = text
        }
    }

    func ended(_ error: (any Error)?) {
        state.withLock { $0.ended = error ?? DeviceError.operationFailed("The emulator stopped reporting its clipboard.") }
    }

    /// The latest value and how many have come, once the first has.
    func latest(wait: Duration = .seconds(3)) async throws -> (mark: Int, text: String) {
        let clock = ContinuousClock()
        let deadline = clock.now + wait
        while true {
            let now = state.withLock { $0 }
            if let error = now.ended { throw error }
            if now.count > 0 { return (now.count, now.text) }
            guard clock.now < deadline else {
                throw DeviceError.operationFailed("The emulator did not report its clipboard.")
            }
            try await Task.sleep(for: .milliseconds(20))
        }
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
        try await clipboardController().setClipboard(text)
    }

    /// Presses the Copy or Cut key, which needs no keyboard on the emulator, and waits for the
    /// emulator to say what was put on its clipboard.
    public func copySelection(cut: Bool) async throws -> String? {
        let controller = try clipboardController()
        let events = EmulatorClipboardEvents()
        let stream = try controller.streamClipboard(
            onText: { events.received($0) }, onEnd: { events.ended($0) })
        defer { controller.client.cancel(stream) }
        let key = cut ? AndroidDebugActions.cutKeyCode : AndroidDebugActions.copyKeyCode
        return try await ClipboardCopy.run(
            read: { try await events.latest() },
            press: { try await self.adb.check("input keyevent \(key)", operation: cut ? "cutting" : "copying") })
    }
}
