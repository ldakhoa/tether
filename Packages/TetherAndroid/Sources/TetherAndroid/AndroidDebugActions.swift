import Foundation
import TetherCore
import UniformTypeIdentifiers

/// The shell commands behind pasting text, a memory warning and importing photos and videos on
/// an Android device, kept pure so they are tested without one.
enum AndroidDebugActions {
    /// `KEYCODE_PASTE`: pastes the clipboard into the focused field.
    static let pasteKeyCode = 279
    static let copyKeyCode = 278
    static let cutKeyCode = 277

    /// The foreground app hears `onTrimMemory(TRIM_MEMORY_RUNNING_CRITICAL)`, the nearest thing
    /// Android has to a memory warning for an app in use.
    static func trimMemory(package: String) -> String {
        "am send-trim-memory \(AndroidParsing.shellQuoted(package)) RUNNING_CRITICAL"
    }

    /// Where an imported file goes in shared storage, where the Photos and Gallery apps find it:
    /// `Pictures` for images and `Movies` for videos. Nil for any other kind of file.
    static func mediaPath(for file: URL) -> String? {
        guard let type = UTType(filenameExtension: file.pathExtension) else { return nil }
        let folder: String
        if type.conforms(to: .image) {
            folder = "Pictures"
        } else if type.conforms(to: .movie) || type.conforms(to: .video) {
            folder = "Movies"
        } else {
            return nil
        }
        return "/sdcard/\(folder)/\(safeName(file.lastPathComponent))"
    }

    /// The file's name with anything but letters, digits, `.`, `-` and `_` replaced by `_`, so
    /// that it is one plain shell word on any device.
    static func safeName(_ name: String) -> String {
        let allowed = Set("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._-")
        let cleaned = String(name.map { allowed.contains($0) ? $0 : "_" })
        return cleaned.hasPrefix(".") ? "_" + cleaned : cleaned
    }

    /// Writes standard input, `size` bytes, to `path`.
    static func write(size: Int, to path: String) -> String {
        let quoted = AndroidParsing.shellQuoted(path)
        return "sh -c 'head -c \(size) > \"$0\"' \(quoted)"
    }

    /// Asks the media scanner to add the file to the media library at once.
    static func scan(_ path: String) -> String {
        "am broadcast -a android.intent.action.MEDIA_SCANNER_SCAN_FILE -d \(AndroidParsing.shellQuoted("file://" + path))"
    }
}

extension AndroidSession {
    /// On an emulator the text goes on its clipboard through the emulator itself (the headless
    /// emulator Tether starts does not share its clipboard with the Mac), then Paste is pressed.
    /// An emulator with a window shares its clipboard with the Mac's, so the text is typed there
    /// instead, and refused where its keys cannot type it. A real device has no such channel: the
    /// text is pasted through Tether's agent, which leaves it on the device's clipboard.
    public func pasteText(_ text: String, insert: Bool) async throws {
        if controller != nil, emulator?.hasWindow == true {
            guard insert else { throw DeviceError.operationFailed(AndroidTyping.sharedClipboard) }
            try await typeText(text)
            return
        }
        if let controller {
            try await controller.setClipboard(text)
            if insert {
                try await adb.check("input keyevent \(AndroidDebugActions.pasteKeyCode)", operation: "pasting")
            }
            return
        }
        guard let dexURL = AndroidAgentLibrary.locate() else {
            throw DeviceError.unsupported("the clipboard (Tether's Android agent is missing from this build)")
        }
        if insert {
            try await AndroidAgentClient.pasteText(text, dexURL: dexURL, over: adb)
        } else {
            try await AndroidAgentClient.setClipboard(text, dexURL: dexURL, over: adb)
        }
    }

    /// The clipboard's text: from the emulator itself, or on a real device through Tether's agent.
    /// The emulator cannot tell an empty clipboard from an empty string, so both read as nil.
    public func pasteboardText() async throws -> String? {
        if let controller {
            let text = try await controller.clipboard()
            return text.isEmpty ? nil : text
        }
        guard let dexURL = AndroidAgentLibrary.locate() else {
            throw DeviceError.unsupported("the clipboard (Tether's Android agent is missing from this build)")
        }
        return try await AndroidAgentClient.clipboardText(dexURL: dexURL, over: adb)
    }

    public func simulateMemoryWarning() async throws {
        guard let app = try await foregroundApp() else {
            throw DeviceError.operationFailed("No app is in the foreground to send a memory warning to.")
        }
        let output = try await adb.check(
            AndroidDebugActions.trimMemory(package: app.bundleID), operation: "sending a memory warning")
        if output.localizedCaseInsensitiveContains("error") || output.localizedCaseInsensitiveContains("exception") {
            throw DeviceError.operationFailed(
                "Android refused the memory warning for \(app.bundleID): \(output.trimmingCharacters(in: .whitespacesAndNewlines))")
        }
    }

    public func send(_ event: EmulatorEvent) async throws {
        guard !isPhysicalDevice else { throw DeviceError.unsupported(event.unsupportedFeature) }
        guard let console else { throw DeviceError.operationFailed("The emulator's console is not reachable.") }
        guard let command = EmulatorConsoleCommands.event(event) else {
            throw DeviceError.operationFailed("The number or the message is not one the emulator takes.")
        }
        _ = try await console.commandAsync(command)
        if case .fingerprintTouch = event {
            // The finger rests a moment, as a person's would, and is lifted even if the caller
            // gives up meanwhile: a finger left on the sensor blocks the next touch.
            try? await Task.sleep(for: .milliseconds(300))
            _ = try await console.commandAsync(EmulatorConsoleCommands.liftFinger)
        }
    }

    public func addMedia(_ fileURLs: [URL]) async throws {
        let files = try fileURLs.map { url in
            guard let path = AndroidDebugActions.mediaPath(for: url) else {
                throw DeviceError.unsupported("importing \(url.lastPathComponent) (only images and videos)")
            }
            return (url, path)
        }
        for (url, path) in files {
            let data = try Data(contentsOf: url)
            _ = try await adb.exec(AndroidDebugActions.write(size: data.count, to: path), input: data, timeout: .seconds(180))
            let written = try await adb.shell("stat -c %s \(AndroidParsing.shellQuoted(path))", timeout: .seconds(10)).output
            guard Int(written.trimmingCharacters(in: .whitespacesAndNewlines)) == data.count else {
                throw DeviceError.operationFailed("Could not copy \(url.lastPathComponent) to the device.")
            }
            _ = try await adb.check(AndroidDebugActions.scan(path), operation: "adding \(url.lastPathComponent) to the media library")
        }
    }
}
