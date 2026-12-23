import TetherCore
import TetherPhysical

extension MirrorPasscode {
    /// Only the opt-in keypad collects digits. Take and clear each attempt before any
    /// asynchronous work so a rejected code cannot become the next code's prefix.
    struct Draft: CustomReflectable {
        var enabled = false { didSet { digits = "" } }
        var length = 6 { didSet { digits = "" } }
        private var digits = ""
        var count: Int { digits.count }
        var customMirror: Mirror { Mirror(self, children: [], displayStyle: .struct) }

        mutating func delete() {
            if !digits.isEmpty { digits.removeLast() }
        }

        mutating func append(_ digit: Int) -> Passcode? {
            guard enabled, (0...9).contains(digit) else { return nil }
            digits += String(digit)
            guard digits.count == length else { return nil }
            defer { digits = "" }
            return Passcode(digits)
        }
    }

    /// A dispatched key or a missing lock reading is never evidence of success.
    @MainActor
    static func rememberAfterUnlock(_ value: Passcode, verify: () async throws -> Bool,
                                    save: (Passcode) async throws -> Void) async throws -> Bool {
        guard try await verify() else { return false }
        try Task.checkCancellation()
        try await save(value)
        return true
    }

    @MainActor
    static func enter(_ value: Passcode, send: (Int) async throws -> Void) async throws {
        guard value.isNumeric else { throw DeviceError.unsupported("a non-numeric lock screen key") }
        for byte in value.withText({ $0.utf8 }) {
            try Task.checkCancellation()
            try await send(Int(byte - 48))
        }
    }
}
