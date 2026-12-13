import Synchronization
import TetherCore

/// Keys sent from inside Android with its `input` command, for an emulator whose virtual device has
/// no hardware keyboard (`hw.keyboard=no`, which `avdmanager` writes). Such a guest has no keyboard
/// input device at all, so every key the emulator's control port or console sends is dropped:
/// buttons, typed text and shortcuts alike.
final class AndroidInjectedKeys: Sendable {
    /// `KEYCODE_*` of Alt, Shift, Control and Meta, left and right.
    private static let modifiers: Set<Int> = [57, 58, 59, 60, 113, 114, 117, 118]

    /// The modifier keys now down, in the order they went down.
    private let held = Mutex<[Int]>([])

    /// Whether the emulator's hardware configuration (`getStatus`) says it has a keyboard. One
    /// that does not say has.
    static func hardwareKeyboard(in configuration: [String: String]) -> Bool {
        guard let value = configuration["hw.keyboard"]?.lowercased() else { return true }
        return value != "false" && value != "no"
    }

    /// `input` types one stroke: a key alone, or with the modifiers held while it goes down.
    static func command(keyCode: Int, holding modifiers: [Int]) -> String {
        modifiers.isEmpty
            ? "input keyevent \(keyCode)"
            : "input keycombination " + (modifiers + [keyCode]).map(String.init).joined(separator: " ")
    }

    /// The commands that type `line`, which holds no line break. `input text` reads `%s` as a
    /// space, so a `%s` in the text itself is split between two commands.
    static func textCommands(_ line: Substring) -> [String] {
        let parts = line.split(separator: "%s", omittingEmptySubsequences: false)
        return parts.indices.compactMap { index in
            // Each cut leaves the "%" at the end of one piece and the "s" at the start of the next.
            let piece = (index > 0 ? "s" : "") + parts[index] + (index < parts.count - 1 ? "%" : "")
            guard !piece.isEmpty else { return nil }
            return "input text \(AndroidParsing.shellQuoted(AndroidParsing.inputTextArgument(piece)))"
        }
    }

    /// `input` has no way to leave a key down, so a modifier is only remembered until a key goes
    /// down with it, and a key is typed whole when it goes down.
    func send(_ keyCode: Int, phase: KeyPhase, over adb: any AdbTransport) async throws {
        if Self.modifiers.contains(keyCode) {
            held.withLock { held in
                held.removeAll { $0 == keyCode }
                if phase == .down { held.append(keyCode) }
            }
            return
        }
        guard phase == .down else { return }
        let command = Self.command(keyCode: keyCode, holding: held.withLock { $0 })
        try await adb.check(command, timeout: .seconds(15), operation: "pressing a key")
    }
}
