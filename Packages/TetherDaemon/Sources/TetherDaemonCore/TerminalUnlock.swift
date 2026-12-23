import Darwin
import Foundation
import TetherCore
import TetherPhysical

/// Only a local command at the attended server can start entry. No credential
/// passes through the browser, the handoff message, arguments or command history.
struct TerminalUnlock: Sendable {
    enum Action: String, Sendable { case remember, touchid, forget }
    let registry: DeviceRegistry
    let store: MirrorPasscode
    let output: DaemonOutput

    func run(_ action: Action, on id: DeviceID) async throws -> Bool {
        try Task.checkCancellation()
        guard let device = await registry.devices().first(where: { $0.id == id }),
              device.kind == .physical, device.isBooted,
              device.platform == .iOS || device.platform == .iPadOS
        else { throw CancellationError() }
        if action == .forget {
            try await store.forget(id)
            output.emit("handoff", "Forgot the saved passcode. The unlock request is still waiting.")
            return false
        }
        let state = await store.status(id)
        guard state == (action == .remember ? .missing : .saved) else {
            output.emit("handoff", state == .saved ? "Use touchid or forget the existing code first."
                        : "No usable Touch ID entry. Check Touch ID and the saved code.")
            return false
        }
        guard let session = try await registry.session(for: id) as? PhysicalDeviceSession,
              session.supportsLockScreenKeypad, let current = await registry.registrationCheck(for: session)
        else { throw CancellationError() }
        let subscription = session.screenStateUpdates()
        defer { withExtendedLifetime(subscription) {} }
        guard await session.readScreenState() == .locked, current() else { throw CancellationError() }
        let code: Passcode
        switch action {
        case .remember:
            try Task.checkCancellation()
            guard let entered = Self.readCode() else {
                output.emit("handoff", "Enter four or six digits at the hidden prompt. Nothing was saved.")
                return false
            }
            code = entered
        case .touchid:
            code = try await store.load(id, name: device.name)
        case .forget: return false
        }
        try Task.checkCancellation()
        guard current() else { throw CancellationError() }
        try await session.sendLockScreenInput(.showKeypad)
        for byte in code.withText({ $0.utf8 }) {
            try Task.checkCancellation()
            guard current() else { throw CancellationError() }
            try await session.sendLockScreenInput(.digit(Int(byte - 48)))
        }
        guard try await session.confirmsUnlock(), current() else {
            output.emit("handoff", "Still locked. Check the device before trying again.")
            return false
        }
        try Task.checkCancellation()
        if action == .remember {
            do { try await store.save(code, for: id) }
            catch { output.emit("handoff", "Unlocked, but the passcode could not be saved.") }
        }
        return true
    }

    private static func readCode() -> Passcode? {
        var buffer = [CChar](repeating: 0, count: 16)
        defer { _ = buffer.withUnsafeMutableBytes { $0.initializeMemory(as: UInt8.self, repeating: 0) } }
        guard readpassphrase("Device passcode (hidden, 4 or 6 digits): ", &buffer, 16, RPP_REQUIRE_TTY) != nil,
              let end = buffer.firstIndex(of: 0), end == 4 || end == 6,
              let code = Passcode(String(decoding: buffer[..<end].map { UInt8(bitPattern: $0) }, as: UTF8.self)),
              code.isNumeric else { return nil }
        return code
    }
}
