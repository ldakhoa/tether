import Foundation
import TetherCore
import TetherViewProbe

struct PasteField: Equatable, Sendable {
    static let typingWarning = "The focused field did not change after typing. Check the field before trying again."
    let display: UInt32
    let pid: Int32
    let identifier: String
    let frame: CGRect
    let value: String

    /// How long to wait before each new look at a field that has not changed yet.
    static let confirmationDelays: [Duration] = [.milliseconds(150), .milliseconds(350)]

    static func checkTyping(
        _ text: String, focusedField: @Sendable () async -> PasteField?,
        delays: [Duration] = confirmationDelays,
        send: @Sendable () async throws -> Void
    ) async throws {
        try Task.checkCancellation()
        guard (2...4096).contains(text.utf8.count), text.utf8.allSatisfy({ (32...126).contains($0) }) else {
            return try await send()
        }
        let before = await focusedField()
        try Task.checkCancellation()
        try await send()
        try await before?.confirmChange(after: text, focusedField: focusedField,
            warning: typingWarning, delays: delays)
    }

    func confirmChange(
        after text: String, focusedField: @Sendable () async -> PasteField?, warning: String,
        delays: [Duration]
    ) async throws {
        guard !value.contains(text) else { return }
        for delay in delays {
            try await Task.sleep(for: delay)
            let after = await focusedField()
            try Task.checkCancellation()
            guard self == after else { return }
        }
        throw DeviceError.operationFailed(warning)
    }

    /// The bridge deadline includes time queued behind other accessibility reads.
    /// Give an incomplete tree one longer read. A complete tree with no verified
    /// field is conclusive for this check, even when focus has gone elsewhere.
    static func read(_ snapshot: @Sendable (TimeInterval) async -> Scan?) async -> PasteField? {
        for timeout in [0.25, 1.0] {
            guard !Task.isCancelled else { return nil }
            if let scan = await snapshot(timeout) { return scan.field }
        }
        return nil
    }

    struct Scan: Sendable {
        private var focusedCount = 0
        private var candidate: PasteField?

        mutating func focused(display: UInt32, pid: Int32, identifier: String?, frame: CGRect, verified: Bool, value: String?, placeholder: String?) {
            focusedCount += 1
            guard verified, pid > 0, let identifier, !identifier.isEmpty, !frame.isEmpty,
                  value == nil || value != placeholder else { return }
            candidate = PasteField(display: display, pid: pid, identifier: identifier, frame: frame, value: value ?? "")
        }

        var field: PasteField? { focusedCount == 1 ? candidate : nil }
    }
}

struct SimulatorPasteboard: Sendable {
    typealias Runner = @Sendable (_ arguments: [String], _ input: Data?) async throws -> ProcessOutput
    /// Another way to read the same pasteboard, for when `devicectl` cannot.
    typealias Reader = @Sendable () async throws -> ProcessOutput

    static let maximumBytes = 256 * 1024
    private static let queue = PasteQueue()
    private let udid: String
    private let run: Runner
    private let otherRead: Reader?

    init(udid: String, runner: @escaping Runner, otherRead: Reader? = nil) {
        self.udid = udid
        self.run = runner
        self.otherRead = otherRead
    }

    init(udid: String, simctl: Simctl) {
        let developerDirectory = simctl.developerDirectory
        self.init(udid: udid) { arguments, input in
            try await Subprocess.run(
                URL(filePath: "/usr/bin/xcrun"), arguments: arguments, environment: ["DEVELOPER_DIR": developerDirectory.path],
                standardInput: input, timeout: .seconds(15))
        } otherRead: {
            // Without a locale the pasteboard is printed in a legacy encoding.
            try await simctl.run(
                ["pbpaste", udid], environment: ["LANG": "en_US.UTF-8", "LC_ALL": "en_US.UTF-8"], timeout: .seconds(15))
        }
    }

    func paste(
        _ text: String, insert: Bool, focusedField: @Sendable () async -> PasteField? = { nil },
        delays: [Duration] = PasteField.confirmationDelays,
        press: @Sendable (Keystroke) async throws -> Void
    ) async throws {
        guard text.utf8.count <= Self.maximumBytes else {
            throw DeviceError.operationFailed("Simulator pasteboard text is limited to 256 KiB of UTF-8.")
        }
        let bytes = Data(text.utf8)
        let before: PasteField? = try await exclusively {
            try Task.checkCancellation()
            _ = try await command("copy", input: bytes, operation: "copy text to")
            // An emptied pasteboard has no text to read back.
            if !bytes.isEmpty {
                let readback = try await command("paste", input: nil, operation: "read text back from")
                guard readback.standardOutputData == bytes else {
                    throw DeviceError.operationFailed("Simulator pasteboard verification failed because the readback bytes differ from the copied text.")
                }
            }
            guard insert else { return nil }
            try Task.checkCancellation()
            let field = !bytes.isEmpty && bytes.count <= 4096 ? await focusedField() : nil
            try Task.checkCancellation()
            try await press(Keystroke(key: HIDKey(0x19), modifiers: .command))
            return field
        }
        try await before?.confirmChange(after: text, focusedField: focusedField,
            warning: "The focused field did not change after Paste. Check the field before trying again.", delays: delays)
    }

    /// The pasteboard's text. Reading writes nothing.
    func read() async throws -> String {
        try await exclusively { try await reader().text }
    }

    /// Presses Copy or Cut and returns what that put on the pasteboard, nil when nothing new did.
    /// The same text copied again reads as nothing: a pasteboard gives no count of its changes.
    func copy(
        cut: Bool, wait: Duration = ClipboardCopy.wait, interval: Duration = ClipboardCopy.interval,
        press: @Sendable (Keystroke) async throws -> Void
    ) async throws -> String? {
        try await exclusively {
            let first = try await reader()
            var before: String? = first.text
            // USB HID keyboard usages for X and C.
            let stroke = Keystroke(key: HIDKey(cut ? 0x1B : 0x06), modifiers: .command)
            return try await ClipboardCopy.run(
                read: {
                    // The value already read is the one before the key.
                    if let value = before {
                        before = nil
                        return value
                    }
                    return try await first.again()
                },
                press: { try await press(stroke) }, wait: wait, interval: interval)
        }
    }

    /// The text now, and how to read it again. Both reads of one copy go the same way, so that a
    /// reader that only fails on an empty pasteboard cannot make old text look new.
    private func reader() async throws -> (text: String, again: @Sendable () async throws -> String) {
        let devicectl: @Sendable () async throws -> String = {
            let output = try await command("paste", input: nil, operation: "read")
            return String(decoding: output.standardOutputData, as: UTF8.self)
        }
        do {
            return (try await devicectl(), devicectl)
        } catch let error as DeviceError {
            guard let otherRead else { throw error }
            let simctl: @Sendable () async throws -> String = {
                let output = try await otherRead()
                guard output.succeeded else { throw error }
                return String(decoding: output.standardOutputData, as: UTF8.self)
            }
            return (try await simctl(), simctl)
        }
    }

    /// The pasteboard's text, or nil when it holds none: `devicectl` prints nothing then.
    /// Reading does not change the pasteboard, so nothing reaches the Mac clipboard.
    func readPasteboard() async throws -> String? {
        let output = try await command("paste", input: nil, operation: "read text from")
        let data = output.standardOutputData
        guard !data.isEmpty else { return nil }
        return String(decoding: data, as: UTF8.self)
    }

    private func command(_ action: String, input: Data?, operation: String) async throws -> ProcessOutput {
        let arguments = ["devicectl", "device", "pasteboard", action, "--device", udid, "--timeout", "10", "--quiet"]
        do {
            let output = try await run(arguments, input)
            guard output.succeeded else {
                let detail = output.standardError.trimmingCharacters(in: .whitespacesAndNewlines)
                throw DeviceError.operationFailed(detail.isEmpty ? "devicectl exited with status \(output.status)." : detail)
            }
            return output
        } catch is CancellationError {
            throw CancellationError()
        } catch {
            throw DeviceError.operationFailed("Could not \(operation) the simulator pasteboard: \(error.localizedDescription)")
        }
    }

    /// Runs one pasteboard operation at a time, across sessions.
    private func exclusively<T: Sendable>(_ body: () async throws -> T) async throws -> T {
        await Self.queue.acquire()
        do {
            let value = try await body()
            await Self.queue.release()
            return value
        } catch {
            await Self.queue.release()
            throw error
        }
    }

    /// Keep copy, verification and insertion together, including across sessions. The system can
    /// synchronize pasteboards, so requests for different simulators also take turns.
    private actor PasteQueue {
        private var busy = false
        private var waiters: [CheckedContinuation<Void, Never>] = []

        func acquire() async {
            if busy {
                await withCheckedContinuation { waiters.append($0) }
            } else {
                busy = true
            }
        }

        func release() {
            if waiters.isEmpty {
                busy = false
            } else {
                waiters.removeFirst().resume()
            }
        }
    }
}

/// Simulator's "Automatically Sync Pasteboard" preference. While it is on, what is put on a
/// simulator's pasteboard reaches the Mac's clipboard, so Tether writes none. Tether reads the
/// preference each time and never changes it.
public enum SimulatorPasteboardSync {
    /// How to turn the sync off, as a clause without a final full stop.
    public static let turnOff = "Turn off Edit ▸ Automatically Sync Pasteboard in Simulator, or run "
        + "`defaults write com.apple.iphonesimulator PasteboardAutomaticSync -bool false` on the Mac"

    public static func isOn() -> Bool {
        let domain = "com.apple.iphonesimulator" as CFString
        guard CFPreferencesAppSynchronize(domain) else { return true }
        return isOn(preference: CFPreferencesCopyAppValue("PasteboardAutomaticSync" as CFString, domain))
    }

    /// Simulator syncs unless the preference says otherwise.
    static func isOn(preference: CFPropertyList?) -> Bool {
        switch preference {
        case let number as NSNumber: number.doubleValue != 0
        // NSString.boolValue also returns false for empty or malformed text.
        // Only explicit off values permit writes or a dedicated worker.
        case let text as NSString: !["0", "no", "false"].contains(text.lowercased)
        default: true
        }
    }
}

/// What may be done with one simulator's pasteboard, and the sentence for what may not.
struct SimulatorClipboardAccess {
    var platform: DevicePlatform
    var syncs: @Sendable () -> Bool = { SimulatorPasteboardSync.isOn() }

    private static let turnOff = SimulatorPasteboardSync.turnOff

    /// Why the pasteboard cannot be read, copied from or written.
    var unavailable: String? {
        switch platform {
        case .iOS, .iPadOS: nil
        case .watchOS: "Tether cannot reach the clipboard of a watchOS simulator."
        case .visionOS: "Tether cannot reach the clipboard of a visionOS simulator."
        default: "Tether cannot reach this simulator's clipboard."
        }
    }

    /// Why nothing may be put on the pasteboard.
    var writeRefusal: String? {
        if let unavailable { return unavailable }
        guard syncs() else { return nil }
        return "Simulator is syncing its pasteboard with this Mac's clipboard, so Tether does not write it. "
            + "\(Self.turnOff)."
    }

    /// Why `text`, which the US keyboard layout cannot type, is not put in through the pasteboard.
    func typingRefusal(of text: String) -> String? {
        guard writeRefusal != nil else { return nil }
        let sample = text.first { USKeyboardLayout.keystroke(for: $0) == nil }.map { " \"\($0)\"" } ?? " this text"
        let start = "Cannot type\(sample): the US keyboard layout has no key for it, and "
        if unavailable != nil { return start + "Tether cannot paste it on this simulator." }
        return start + "Tether pastes only while Simulator is not syncing its pasteboard with this Mac's "
            + "clipboard. \(Self.turnOff)."
    }
}

extension SimulatorSession {
    private var clipboardAccess: SimulatorClipboardAccess { SimulatorClipboardAccess(platform: device.platform) }
    private var pasteboard: SimulatorPasteboard { SimulatorPasteboard(udid: device.id.rawValue, simctl: simctl) }

    public var clipboardUnavailable: String? { clipboardAccess.unavailable }

    public func clipboardText() async throws -> String {
        try checkOpen()
        if let reason = clipboardAccess.unavailable { throw DeviceError.operationFailed(reason) }
        return try await pasteboard.read()
    }

    public func setClipboardText(_ text: String) async throws {
        try checkOpen()
        if let reason = clipboardAccess.writeRefusal { throw DeviceError.operationFailed(reason) }
        try await pasteboard.paste(text, insert: false) { _ in }
    }

    public func copySelection(cut: Bool) async throws -> String? {
        try checkOpen()
        if let reason = clipboardAccess.unavailable { throw DeviceError.operationFailed(reason) }
        guard capabilities.contains(.keyboard) else { throw DeviceError.unsupported("keyboard input") }
        return try await pasteboard.copy(cut: cut) { try await self.press($0) }
    }

    public func checkAutoReplacement(_ text: String) async throws {
        _ = try await autoReplacementTarget(text)
    }

    public func autoReplacementTarget(_ text: String) async throws -> ReplacementTarget? {
        try checkOpen()
        try Task.checkCancellation()
        let route = try await DirectTyping.checkReplacement(
            text, policy: directTyping, sandboxed: capabilities.contains(.sandboxed), clipboard: clipboardAccess
        ) { try await self.foregroundApp() }
        guard let route else { return nil }
        // Check the actual responder before the final field and device-grant checks. Only
        // the app can tell if another field took focus in the same process during that wait.
        let focus = UUID().uuidString
        let outcome = await SimulatorTextInput.prepareReplacement(
            simulator: device.id.rawValue, bundleID: route.app.bundleID, processID: route.pid, web: route.web, focus: focus)
        try checkOpen()
        try Task.checkCancellation()
        guard outcome == .ready else {
            try DirectTyping.confirm(route.web && outcome == .unsupported ? .unavailable : outcome)
            throw DeviceError.operationFailed("Could not confirm the focused field. Check the form before trying again.")
        }
        return ReplacementTarget(processID: route.pid, focus: focus)
    }

    /// Puts in text the US keyboard layout cannot type: on the pasteboard and pasted, where that
    /// reaches no clipboard of the Mac's.
    func typeThroughPasteboard(_ text: String) async throws {
        if let reason = clipboardAccess.typingRefusal(of: text) { throw DeviceError.operationFailed(reason) }
        try checkOpen()
        _ = await GuestPreparation.passwordAutoFill.prepare(guest)
        try await pasteboard.paste(text, insert: true, focusedField: pasteField) { try await self.press($0) }
    }

    /// Copies UTF-8 text to the simulator pasteboard, verifies it, and optionally presses Command-V.
    /// Simulator's pasteboard sync setting can copy the staged text to the Mac clipboard.
    public func pasteText(_ text: String, insert: Bool = true) async throws {
        try checkOpen()
        if insert, !capabilities.contains(.keyboard) {
            throw DeviceError.unsupported("keyboard input")
        }
        try await pasteboard.paste(text, insert: insert, focusedField: pasteField) { try await self.press($0) }
    }

    /// The simulator pasteboard's text, read with `devicectl device pasteboard paste`.
    public func pasteboardText() async throws -> String? {
        try checkOpen()
        return try await pasteboard.readPasteboard()
    }
}
