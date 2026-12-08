import Foundation
import TetherCore

struct SimulatorPasteboard: Sendable {
    typealias Runner = @Sendable (_ arguments: [String], _ input: Data?) async throws -> ProcessOutput

    static let maximumBytes = 256 * 1024
    private static let queue = PasteQueue()
    private let udid: String
    private let run: Runner

    init(udid: String, runner: @escaping Runner) {
        self.udid = udid
        self.run = runner
    }

    init(udid: String, developerDirectory: URL) {
        self.init(udid: udid) { arguments, input in
            try await Subprocess.run(
                URL(filePath: "/usr/bin/xcrun"), arguments: arguments, environment: ["DEVELOPER_DIR": developerDirectory.path],
                standardInput: input, timeout: .seconds(15))
        }
    }

    func paste(_ text: String, insert: Bool, press: @Sendable (Keystroke) async throws -> Void) async throws {
        guard text.utf8.count <= Self.maximumBytes else {
            throw DeviceError.operationFailed("Simulator pasteboard text is limited to 256 KiB of UTF-8.")
        }
        let bytes = Data(text.utf8)
        await Self.queue.acquire()
        do {
            try Task.checkCancellation()
            _ = try await command("copy", input: bytes, operation: "copy text to")
            let readback = try await command("paste", input: nil, operation: "read text back from")
            guard readback.standardOutputData == bytes else {
                throw DeviceError.operationFailed("Simulator pasteboard verification failed because the readback bytes differ from the copied text.")
            }
            if insert {
                try Task.checkCancellation()
                // USB HID keyboard usage for V.
                try await press(Keystroke(key: HIDKey(0x19), modifiers: .command))
            }
        } catch {
            await Self.queue.release()
            throw error
        }
        await Self.queue.release()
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

extension SimulatorSession {
    /// Copies UTF-8 text to the simulator pasteboard, verifies it, and optionally presses Command-V.
    /// Simulator's pasteboard sync setting can copy the staged text to the Mac clipboard.
    public func pasteText(_ text: String, insert: Bool = true) async throws {
        try checkOpen()
        if insert, !capabilities.contains(.keyboard) {
            throw DeviceError.unsupported("keyboard input")
        }
        let pasteboard = SimulatorPasteboard(udid: device.id.rawValue, developerDirectory: simctl.developerDirectory)
        try await pasteboard.paste(text, insert: insert) { try await self.press($0) }
    }
}
