import CryptoKit
import Foundation
import Synchronization
import TetherCore

/// Runs `TetherAndroidAgent.dex` on an Android device over ADB, receiving hardware-encoded H.264
/// frames into `AndroidVideoDisplay` and sending low-latency multi-touch, key and text events over
/// the control stream.
final class AndroidAgentClient: Sendable {
    static let remoteDexPath = "/data/local/tmp/tether-agent.dex"
    static let remoteHashPath = "/data/local/tmp/tether-agent.sha256"

    private static let packetDisplayConfig: UInt8 = 1
    private static let packetVideoFrame: UInt8 = 2

    private static let ctrlTouch: UInt8 = 1
    private static let ctrlKey: UInt8 = 2
    private static let ctrlText: UInt8 = 3
    private static let ctrlWake: UInt8 = 4

    let display: AndroidVideoDisplay

    private struct State {
        var processStream: (any AdbStreamHandle)?
        var videoStream: (any AdbStreamHandle)?
        var controlStream: (any AdbStreamHandle)?
        var videoBuffer = Data()
        var currentGeometry: AndroidVideoDisplay.Geometry?
        var closed = false
    }

    private let state = Mutex(State())
    private let onGeometryChange: @Sendable (AndroidVideoDisplay.Geometry) -> Void

    private init(
        display: AndroidVideoDisplay,
        onGeometryChange: @escaping @Sendable (AndroidVideoDisplay.Geometry) -> Void
    ) {
        self.display = display
        self.onGeometryChange = onGeometryChange
    }

    deinit {
        close()
    }

    /// Uploads `TetherAndroidAgent.dex` if needed, starts it via `app_process`, connects the video
    /// and control sockets, and waits for the first display geometry packet.
    static func start(
        over adb: any AdbTransport,
        dexURL: URL,
        initialInfo: DisplayInfo,
        displayID: Int = 0,
        onGeometryChange: @escaping @Sendable (AndroidVideoDisplay.Geometry) -> Void
    ) async throws -> AndroidAgentClient {
        try await deployIfNeeded(dexURL: dexURL, over: adb)

        let socketName = "tether-agent-\(UInt32.random(in: 100_000...999_999))"
        let ready = AsyncResult<Void>()
        let outputTail = Mutex("")

        let command = "CLASSPATH=\(remoteDexPath) app_process / dev.tether.agent.Main \(socketName) \(displayID)"
        let processStream = try await adb.open(
            "shell,v2,raw:\(command)",
            onData: { chunk in
                let text = String(decoding: chunk, as: UTF8.self)
                outputTail.withLock { $0 = String(($0 + text).suffix(512)) }
                if text.contains("READY") {
                    ready.resolve(.success(()))
                }
            },
            onClose: { error in
                let detail = outputTail.withLock { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
                ready.resolve(.failure(error ?? DeviceError.operationFailed("tether-agent exited early\(detail.isEmpty ? "" : ": \(detail)").")))
            })

        do {
            try await ready.value(timeout: .seconds(10), operation: "starting the Android mirror agent") {
                processStream.close()
            }
        } catch {
            processStream.close()
            throw error
        }

        let display = AndroidVideoDisplay(initialInfo: initialInfo)
        let client = AndroidAgentClient(display: display, onGeometryChange: onGeometryChange)
        client.state.withLock { $0.processStream = processStream }

        let firstGeometry = AsyncResult<AndroidVideoDisplay.Geometry>()
        let service = "localabstract:\(socketName)"
        do {
            let videoStream = try await adb.open(
                service,
                onData: { [weak client] chunk in
                    client?.consumeVideo(chunk, firstGeometry: firstGeometry)
                },
                onClose: { [weak client] _ in
                    firstGeometry.resolve(.failure(DeviceError.operationFailed("The Android mirror agent closed its video stream.")))
                    client?.close()
                })
            let controlStream = try await adb.open(
                service,
                onData: { _ in },
                onClose: { [weak client] _ in
                    client?.close()
                })
            client.state.withLock { state in
                state.videoStream = videoStream
                state.controlStream = controlStream
            }
            _ = try await firstGeometry.value(timeout: .seconds(8), operation: "reading the Android display geometry") {
                client.close()
            }
            try Task.checkCancellation()
            guard !client.isClosed else { throw DeviceError.operationFailed("The Android mirror agent disconnected during setup.") }
            return client
        } catch {
            client.close()
            throw error
        }
    }

    /// Sets an Android audio stream's volume via `IAudioService` with calling package
    /// `"com.android.shell"`, avoiding the Android 14/15 AOSP bug where `cmd media_session volume`
    /// fails AppOps under UID 2000.
    static func setVolume(stream: Int = 3, index: Int, dexURL: URL, over adb: any AdbTransport) async throws {
        try await deployIfNeeded(dexURL: dexURL, over: adb)
        try await adb.check(
            "CLASSPATH=\(remoteDexPath) app_process / dev.tether.agent.Main --set-volume \(stream) \(index)",
            timeout: .seconds(10),
            operation: "changing the volume"
        )
    }

    /// Pastes arbitrary UTF-8 text (including Vietnamese, CJK and emoji) into the focused Android
    /// input field via `IClipboard` + `KEYCODE_PASTE`. Used on emulators for non-ASCII text that
    /// gRPC `sendText` and `adb input text` cannot inject.
    static func pasteText(_ text: String, dexURL: URL, over adb: any AdbTransport) async throws {
        try await deployIfNeeded(dexURL: dexURL, over: adb)
        let b64 = Data(text.utf8).base64EncodedString()
        try await adb.check(
            "CLASSPATH=\(remoteDexPath) app_process / dev.tether.agent.Main --paste-text \(AndroidParsing.shellQuoted(b64))",
            timeout: .seconds(10),
            operation: "typing Unicode text"
        )
    }

    static func touchMap(dexURL: URL, geometry: AndroidAccessibility.Geometry, over adb: any AdbTransport) async throws -> AndroidTouchMap {
        try await deployIfNeeded(dexURL: dexURL, requireTouchMap: true, over: adb)
        let result = try await adb.shell("CLASSPATH=\(remoteDexPath) app_process / dev.tether.agent.TouchMap", timeout: .seconds(3))
        guard result.succeeded else { throw DeviceError.operationFailed("Could not check the Android touch target.") }
        return try AndroidTouchMap(data: result.standardOutput, geometry: geometry)
    }

    static func keyboardLayout(dexURL: URL, geometry: AndroidAccessibility.Geometry, over adb: any AdbTransport) async throws -> KeyboardLayout {
        try await deployIfNeeded(dexURL: dexURL, requireKeyboard: true, over: adb)
        try Task.checkCancellation()
        let result = try await adb.shell("CLASSPATH=\(remoteDexPath) app_process / dev.tether.agent.TouchMap --keyboard", timeout: .seconds(3))
        guard result.succeeded else { throw DeviceError.operationFailed("Could not locate the Android keyboard.") }
        return try AndroidTouchMap.keyboard(data: result.standardOutput, geometry: geometry)
    }

    enum FieldAction {
        case replace(String)
        case imeAction
    }

    static func perform(_ action: FieldAction, apiLevel: Int, dexURL: URL, over adb: any AdbTransport) async throws {
        try Task.checkCancellation()
        let operation: String
        var payload: Data?
        switch action {
        case let .replace(text):
            guard apiLevel >= 33 else { throw DeviceError.unsupported("replacing text before Android 13") }
            guard text.utf8.count <= 65536, !text.utf8.contains(0) else {
                throw DeviceError.operationFailed("Replacement text must fit in 64 KiB and contain no null bytes.")
            }
            operation = "--replace-text"
            var length = UInt32(text.utf8.count).bigEndian
            var frame = withUnsafeBytes(of: &length) { Data($0) }
            frame.append(contentsOf: text.utf8)
            payload = frame
        case .imeAction:
            guard apiLevel >= 30 else { throw DeviceError.unsupported("keyboard actions before Android 11") }
            operation = "--ime-action"
        }
        try await deployIfNeeded(dexURL: dexURL, requireField: true, over: adb)
        try Task.checkCancellation()
        let reply = try await adb.exec("CLASSPATH=\(remoteDexPath) app_process / dev.tether.agent.TouchMap \(operation)",
                                       input: payload, timeout: .seconds(5))
        switch String(data: reply, encoding: .utf8) {
        case "applied": return
        case "no-window": throw DeviceError.operationFailed("Focus the app on the emulator's main display.")
        case "no-focus": throw DeviceError.operationFailed("Tap a visible, editable field before using a keyboard action.")
        case "stale": throw DeviceError.operationFailed("The focused Android field changed before the action.")
        case "not-editable": throw DeviceError.operationFailed("The focused Android field is hidden or not editable.")
        case "unsupported":
            switch action {
            case .replace: throw DeviceError.unsupported("replacement in this Android field")
            case .imeAction: throw DeviceError.unsupported("a keyboard action in this Android field")
            }
        case "rejected": throw DeviceError.operationFailed("The Android field declined the requested action.")
        default:
            throw DeviceError.operationFailed("Android did not confirm the action. Check the focused field before trying again.")
        }
    }

    private static func deployIfNeeded(
        dexURL: URL, requireTouchMap: Bool = false, requireField: Bool = false, requireKeyboard: Bool = false, over adb: any AdbTransport
    ) async throws {
        let dexData = try Data(contentsOf: dexURL)
        if requireKeyboard && dexData.range(of: Data("Ldev/tether/agent/KeyboardArea;".utf8)) == nil {
            throw DeviceError.unsupported("checking the keyboard with this Android helper")
        }
        if requireField && dexData.range(of: Data("Ldev/tether/agent/FocusedField;".utf8)) == nil {
            throw DeviceError.unsupported("focused field actions with this Android helper")
        }
        if requireTouchMap && dexData.range(of: Data("Ldev/tether/agent/TouchMap;".utf8)) == nil {
            throw DeviceError.unsupported("accessibility hit testing")
        }
        let sha256 = SHA256.hash(data: dexData).map { String(format: "%02x", $0) }.joined()
        try await deployIfNeeded(dexData: dexData, sha256: sha256, over: adb)
    }

    /// Puts UTF-8 text on the clipboard through `IClipboard`, without pasting it.
    static func setClipboard(_ text: String, dexURL: URL, over adb: any AdbTransport) async throws {
        let dexData = try Data(contentsOf: dexURL)
        let digest = SHA256.hash(data: dexData).map { String(format: "%02x", $0) }.joined()
        try await deployIfNeeded(dexData: dexData, sha256: digest, over: adb)
        let b64 = Data(text.utf8).base64EncodedString()
        try await adb.check(
            "CLASSPATH=\(remoteDexPath) app_process / dev.tether.agent.Main --set-clipboard \(AndroidParsing.shellQuoted(b64))",
            timeout: .seconds(10),
            operation: "putting text on the clipboard"
        )
    }

    /// The clipboard's text, read through `IClipboard` as the shell user; nil when it holds none.
    static func clipboardText(dexURL: URL, over adb: any AdbTransport) async throws -> String? {
        let dexData = try Data(contentsOf: dexURL)
        let digest = SHA256.hash(data: dexData).map { String(format: "%02x", $0) }.joined()
        try await deployIfNeeded(dexData: dexData, sha256: digest, over: adb)
        let output = try await adb.check(
            "CLASSPATH=\(remoteDexPath) app_process / dev.tether.agent.Main --get-clipboard",
            timeout: .seconds(10),
            operation: "reading the clipboard"
        )
        return try parseClipboard(output)
    }

    /// Reads the agent's `--get-clipboard` answer: a line `text:<Base64>`, or `empty`.
    static func parseClipboard(_ output: String) throws -> String? {
        for line in output.split(whereSeparator: \.isNewline) {
            let line = line.trimmingCharacters(in: .whitespaces)
            if line == "empty" { return nil }
            if line.hasPrefix("text:") {
                guard let data = Data(base64Encoded: String(line.dropFirst(5))) else { break }
                return String(decoding: data, as: UTF8.self)
            }
        }
        throw DeviceError.operationFailed("Could not read the clipboard: Tether's Android agent gave no answer it understands.")
    }

    private static func deployIfNeeded(dexData: Data, sha256: String, over adb: any AdbTransport) async throws {
        let existing = try? await adb.shell("cat \(remoteHashPath) 2>/dev/null", timeout: .seconds(5)).output
            .trimmingCharacters(in: .whitespacesAndNewlines)
        if existing == sha256 {
            let exists = try? await adb.shell("[ -s \(remoteDexPath) ] && echo ok", timeout: .seconds(5)).output
            if exists?.contains("ok") == true { return }
        }
        let staging = "\(remoteDexPath).tmp"
        _ = try await adb.exec(
            "sh -c 'head -c \(dexData.count) > \(staging) && chmod 644 \(staging) && mv -f \(staging) \(remoteDexPath) && printf %s \(sha256) > \(remoteHashPath)'",
            input: dexData,
            timeout: .seconds(30)
        )
    }

    var isClosed: Bool { state.withLock { $0.closed } }

    func close() {
        let (proc, video, ctrl) = state.withLock { state -> ((any AdbStreamHandle)?, (any AdbStreamHandle)?, (any AdbStreamHandle)?) in
            state.closed = true
            defer {
                state.processStream = nil
                state.videoStream = nil
                state.controlStream = nil
            }
            return (state.processStream, state.videoStream, state.controlStream)
        }
        ctrl?.close()
        video?.close()
        proc?.close()
        display.invalidate()
    }

    // MARK: Video packet framing

    private func consumeVideo(_ chunk: Data, firstGeometry: AsyncResult<AndroidVideoDisplay.Geometry>) {
        enum Packet {
            case geometry(AndroidVideoDisplay.Geometry)
            case frame(ptsUs: Int64, data: Data)
        }

        let packets: [Packet] = state.withLock { state in
            guard !state.closed else { return [] }
            state.videoBuffer.append(chunk)
            var decoded: [Packet] = []
            while !state.videoBuffer.isEmpty {
                let start = state.videoBuffer.startIndex
                let type = state.videoBuffer[start]
                switch type {
                case Self.packetDisplayConfig:
                    guard state.videoBuffer.count >= 29 else { return decoded }
                    let logicalW = Int(Int32(bitPattern: state.videoBuffer.readBE(UInt32.self, at: 1)))
                    let logicalH = Int(Int32(bitPattern: state.videoBuffer.readBE(UInt32.self, at: 5)))
                    let videoW = Int(Int32(bitPattern: state.videoBuffer.readBE(UInt32.self, at: 9)))
                    let videoH = Int(Int32(bitPattern: state.videoBuffer.readBE(UInt32.self, at: 13)))
                    let density = Int(Int32(bitPattern: state.videoBuffer.readBE(UInt32.self, at: 17)))
                    let rotation = Int(Int32(bitPattern: state.videoBuffer.readBE(UInt32.self, at: 21)))
                    let displayID = Int(Int32(bitPattern: state.videoBuffer.readBE(UInt32.self, at: 25)))
                    state.videoBuffer = state.videoBuffer.subdata(in: start + 29..<state.videoBuffer.endIndex)
                    let geometry = AndroidVideoDisplay.Geometry(
                        logicalWidth: logicalW,
                        logicalHeight: logicalH,
                        videoWidth: videoW,
                        videoHeight: videoH,
                        densityDpi: density,
                        rotation: rotation,
                        displayID: displayID
                    )
                    state.currentGeometry = geometry
                    decoded.append(.geometry(geometry))
                case Self.packetVideoFrame:
                    guard state.videoBuffer.count >= 17 else { return decoded }
                    let ptsUs = Int64(bitPattern: state.videoBuffer.readBE(UInt64.self, at: 1))
                    let length = Int(state.videoBuffer.readBE(UInt32.self, at: 13))
                    guard length >= 0, state.videoBuffer.count >= 17 + length else { return decoded }
                    let payload = state.videoBuffer.subdata(in: start + 17..<start + 17 + length)
                    state.videoBuffer = state.videoBuffer.subdata(in: start + 17 + length..<state.videoBuffer.endIndex)
                    decoded.append(.frame(ptsUs: ptsUs, data: payload))
                default:
                    // Out of sync; drop stream.
                    state.videoBuffer.removeAll()
                    return decoded
                }
            }
            return decoded
        }

        for packet in packets {
            switch packet {
            case .geometry(let geometry):
                display.updateGeometry(geometry)
                firstGeometry.resolve(.success(geometry))
                onGeometryChange(geometry)
            case .frame(let ptsUs, let data):
                display.receiveH264(data, presentationTimeUs: ptsUs)
            }
        }
    }

    // MARK: Binary control messages

    /// One finger event in shown (upright) logical pixel coordinates.
    struct TouchMessage: Sendable {
        var pointerID: Int32
        var phase: TouchPhase
        var x: Float
        var y: Float
        var pressure: Float
    }

    func sendTouches(_ touches: [TouchMessage], displayID: Int = 0) async throws {
        guard !touches.isEmpty else { return }
        let clipped = Array(touches.prefix(255))
        var payload = Data(capacity: 6 + clipped.count * 17)
        payload.append(Self.ctrlTouch)
        payload.appendBE(UInt32(bitPattern: Int32(displayID)))
        payload.append(UInt8(clipped.count))
        for touch in clipped {
            payload.appendBE(UInt32(bitPattern: touch.pointerID))
            let phaseByte: UInt8 =
                switch touch.phase {
                case .began: 0
                case .moved: 1
                case .ended: 2
                case .cancelled: 3
                }
            payload.append(phaseByte)
            payload.appendBE(touch.x.bitPattern)
            payload.appendBE(touch.y.bitPattern)
            payload.appendBE(touch.pressure.bitPattern)
        }
        try await writeControl(payload)
    }

    func sendKey(keyCode: Int, phase: KeyPhase, metaState: Int = 0) async throws {
        var payload = Data(capacity: 10)
        payload.append(Self.ctrlKey)
        payload.append(phase == .down ? 0 : 1)
        payload.appendBE(UInt32(bitPattern: Int32(keyCode)))
        payload.appendBE(UInt32(bitPattern: Int32(metaState)))
        try await writeControl(payload)
    }

    func sendText(_ text: String) async throws {
        let utf8 = Data(text.utf8)
        var payload = Data(capacity: 5 + utf8.count)
        payload.append(Self.ctrlText)
        payload.appendBE(UInt32(utf8.count))
        payload.append(utf8)
        try await writeControl(payload)
    }

    func wakeScreen() async throws {
        try await writeControl(Data([Self.ctrlWake]))
    }

    private func writeControl(_ data: Data) async throws {
        guard let stream = state.withLock({ $0.controlStream }) else {
            throw DeviceError.operationFailed("The Android mirror agent control channel is closed.")
        }
        try await stream.write(data)
    }
}

/// Maps USB HID key usage codes (`HIDKey`) to Android `KeyEvent.KEYCODE_*` constants for physical
/// devices controlled through `AndroidAgentClient`.
enum AndroidHIDKeyMap {
    static func androidKeyCode(for key: HIDKey) -> Int? {
        let usage = key.rawValue
        switch usage {
        case 0x04...0x1D: return 29 + Int(usage - 0x04)  // A..Z -> KEYCODE_A (29)..KEYCODE_Z (54)
        case 0x1E...0x26: return 8 + Int(usage - 0x1E)   // 1..9 -> KEYCODE_1 (8)..KEYCODE_9 (16)
        case 0x27: return 7    // 0 -> KEYCODE_0
        case 0x28: return 66   // Return -> KEYCODE_ENTER
        case 0x29: return 111  // Escape -> KEYCODE_ESCAPE
        case 0x2A: return 67   // Backspace -> KEYCODE_DEL
        case 0x2B: return 61   // Tab -> KEYCODE_TAB
        case 0x2C: return 62   // Space -> KEYCODE_SPACE
        case 0x2D: return 69   // - -> KEYCODE_MINUS
        case 0x2E: return 70   // = -> KEYCODE_EQUALS
        case 0x2F: return 71   // [ -> KEYCODE_LEFT_BRACKET
        case 0x30: return 72   // ] -> KEYCODE_RIGHT_BRACKET
        case 0x31: return 73   // \ -> KEYCODE_BACKSLASH
        case 0x33: return 74   // ; -> KEYCODE_SEMICOLON
        case 0x34: return 75   // ' -> KEYCODE_APOSTROPHE
        case 0x35: return 68   // ` -> KEYCODE_GRAVE
        case 0x36: return 55   // , -> KEYCODE_COMMA
        case 0x37: return 56   // . -> KEYCODE_PERIOD
        case 0x38: return 76   // / -> KEYCODE_SLASH
        case 0x39: return 115  // Caps Lock -> KEYCODE_CAPS_LOCK
        case 0x3A...0x45: return 131 + Int(usage - 0x3A)  // F1..F12
        case 0x4A: return 122  // Home -> KEYCODE_MOVE_HOME
        case 0x4B: return 92   // Page Up -> KEYCODE_PAGE_UP
        case 0x4C: return 112  // Forward Delete -> KEYCODE_FORWARD_DEL
        case 0x4D: return 123  // End -> KEYCODE_MOVE_END
        case 0x4E: return 93   // Page Down -> KEYCODE_PAGE_DOWN
        case 0x4F: return 22   // Right Arrow -> KEYCODE_DPAD_RIGHT
        case 0x50: return 21   // Left Arrow -> KEYCODE_DPAD_LEFT
        case 0x51: return 20   // Down Arrow -> KEYCODE_DPAD_DOWN
        case 0x52: return 19   // Up Arrow -> KEYCODE_DPAD_UP
        case 0xE0: return 113  // Left Control -> KEYCODE_CTRL_LEFT
        case 0xE1: return 59   // Left Shift -> KEYCODE_SHIFT_LEFT
        case 0xE2: return 57   // Left Alt -> KEYCODE_ALT_LEFT
        case 0xE3: return 117  // Left Meta -> KEYCODE_META_LEFT
        case 0xE4: return 114  // Right Control -> KEYCODE_CTRL_RIGHT
        case 0xE5: return 60   // Right Shift -> KEYCODE_SHIFT_RIGHT
        case 0xE6: return 58   // Right Alt -> KEYCODE_ALT_RIGHT
        case 0xE7: return 118  // Right Meta -> KEYCODE_META_RIGHT
        default: return nil
        }
    }
}
