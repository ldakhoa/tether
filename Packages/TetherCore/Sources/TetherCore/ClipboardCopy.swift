import Foundation

/// Copy or Cut on a device, and the text that put on its clipboard.
///
/// What the clipboard held before the key is never returned: a simulator's can hold what was
/// copied on the Mac.
public enum ClipboardCopy {
    /// How long a device has to put something on its clipboard after the key.
    public static let wait: Duration = .seconds(3)
    /// How often the clipboard is looked at meanwhile.
    public static let interval: Duration = .milliseconds(100)

    /// Reads the clipboard, presses the key and reads until it has changed. Nil when nothing was
    /// put on it within `wait`, or only an empty text. Throws, without pressing, when the
    /// clipboard cannot be read first.
    public static func run(
        read: () async throws -> String,
        press: () async throws -> Void,
        wait: Duration = ClipboardCopy.wait,
        interval: Duration = ClipboardCopy.interval
    ) async throws -> String? {
        let before = try await read()
        try Task.checkCancellation()
        try await press()
        let clock = ContinuousClock()
        let deadline = clock.now + wait
        repeat {
            try await Task.sleep(for: interval)
            let now = try await read()
            if now != before { return now.isEmpty ? nil : now }
        } while clock.now < deadline
        return nil
    }
}
