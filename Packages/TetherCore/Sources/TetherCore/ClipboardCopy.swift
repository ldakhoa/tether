import Foundation

/// Copy or Cut on a device, and the text that put on its clipboard.
///
/// What the clipboard held before the key is never returned: a simulator's can hold what was
/// copied on the Mac. `mark` is what tells a new value from the old one, the text itself where a
/// clipboard can only be read, or a count of changes where the device reports them.
public enum ClipboardCopy {
    /// How long a device has to put something on its clipboard after the key.
    public static let wait: Duration = .seconds(3)
    /// How often the clipboard is looked at meanwhile.
    public static let interval: Duration = .milliseconds(100)

    /// Reads the clipboard, presses the key and reads until it has changed. Nil when nothing was
    /// put on it within `wait`, or only an empty text. Throws, without pressing, when the
    /// clipboard cannot be read first.
    public static func run<Mark: Equatable>(
        read: () async throws -> (mark: Mark, text: String),
        press: () async throws -> Void,
        wait: Duration = ClipboardCopy.wait,
        interval: Duration = ClipboardCopy.interval
    ) async throws -> String? {
        let before = try await read().mark
        try Task.checkCancellation()
        try await press()
        let clock = ContinuousClock()
        let deadline = clock.now + wait
        repeat {
            try await Task.sleep(for: interval)
            let now = try await read()
            if now.mark != before { return now.text.isEmpty ? nil : now.text }
        } while clock.now < deadline
        return nil
    }
}
