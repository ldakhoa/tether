import CoreGraphics
import Foundation
import Synchronization
import TetherCore
internal import TetherCoreFFI

/// A `TetherCore` session as the core's `FfiSessionHost`. Gestures the core builds from
/// touches (double tap, pinch, strokes, drags) arrive as `sendTouch`/`sendTouches`; taps,
/// swipes, typing and the rest use the session's own implementation.
///
/// Input, app launches and links first pass the screen gate, when there is one: a locked device
/// is unlocked (Automation) or the person is asked to unlock it. Reading the screen does not.
final class SessionAdapter: FfiSessionHost {
    let session: any DeviceSession
    let gate: (any ScreenGate)?
    let jevScope: @Sendable () -> JevScope
    let jevAPIKey: @Sendable () async throws -> String?

    private let inputObserver: AgentInputObserver?
    private let touches = Mutex<[UInt32: (Date, CGPoint)]>([:])

    init(
        _ session: any DeviceSession, gate: (any ScreenGate)? = nil,
        jevScope: @escaping @Sendable () -> JevScope = { .off },
        jevAPIKey: @escaping @Sendable () async throws -> String? = { nil }, inputObserver: AgentInputObserver? = nil
    ) {
        self.session = session
        self.gate = gate
        self.jevScope = jevScope
        self.jevAPIKey = jevAPIKey
        self.inputObserver = inputObserver
    }

    /// Lets the gate unlock the device before the agent's input reaches its screen.
    private func prepareScreen() async throws {
        guard let gate else { return }
        try await bridging { try await gate.prepare(session) }
    }

    private func observe(
        _ kind: AgentInputEvent.Kind, action: String, at start: Date,
        point: CGPoint? = nil, end: Date? = nil, endPoint: CGPoint? = nil
    ) async {
        guard let inputObserver else { return }
        let size = session.display?.info.pointSize
        func normalize(_ point: CGPoint?) -> CGPoint? {
            guard let point, let size, size.width > 0, size.height > 0 else { return nil }
            return CGPoint(x: point.x / size.width, y: point.y / size.height)
        }
        await inputObserver(session.device.id, AgentInputEvent(
            timestamp: start, kind: kind, action: action, point: normalize(point),
            endTimestamp: end, endPoint: normalize(endPoint)
        ))
    }

    private func observeTouch(_ phase: FfiTouchPhase, point: CGPoint, finger: UInt32, at timestamp: Date) async {
        guard inputObserver != nil else { return }
        let start = touches.withLock { touches -> (Date, CGPoint)? in
            switch phase {
            case .began:
                touches[finger] = (timestamp, point)
                return nil
            case .ended:
                return touches.removeValue(forKey: finger)
            case .cancelled:
                touches[finger] = nil
                return nil
            case .moved:
                return nil
            }
        }
        guard let (date, origin) = start else { return }
        let isTap = origin == point
        await observe(isTap ? .tap : .drag, action: isTap ? "Tap" : "Drag", at: date,
                      point: origin, end: isTap ? nil : timestamp, endPoint: isTap ? nil : point)
    }

    func device() -> FfiDevice { FfiDevice(session.device) }
    func emulatorGeneration() -> String? { session.device.emulatorGeneration }

    func capabilities() -> UInt32 { session.capabilities.rawValue }

    func displayInfo() -> FfiDisplayInfo? {
        guard let info = session.display?.info else { return nil }
        return FfiDisplayInfo(pixelWidth: info.pixelSize.width, pixelHeight: info.pixelSize.height, scale: info.scale)
    }

    func displayChangeToken() -> UInt64? { session.display?.latestFrame?.sequence }

    func displayStillMs() -> UInt64? {
        session.display?.stillness.map { UInt64(max(0, $0 / .milliseconds(1))) }
    }

    func uiTreeAgeMs() -> UInt64? {
        session.uiTreeAge.map { UInt64(max(0, $0 / .milliseconds(1))) }
    }

    func uiTreeProcessId() -> Int32? { session.uiTreeProcessID }

    func personInputCount() -> UInt64 { PersonInput.shared.count(for: session.device.id) }

    func pasteText(text: String, insert: Bool) async throws {
        if insert { try await prepareScreen() }
        try await bridging { try await session.pasteText(text, insert: insert) }
    }

    func clipboardUnavailable() -> String? { session.clipboardUnavailable }

    func clipboardText() async throws -> String {
        try await bridging { try await session.clipboardText() }
    }

    func setClipboardText(text: String) async throws {
        try await bridging { try await session.setClipboardText(text) }
    }

    func copySelection(cut: Bool) async throws -> String? {
        if session.clipboardUnavailable == nil { try await prepareScreen() }
        return try await bridging { try await session.copySelection(cut: cut) }
    }


    func deviceUtility(request: FfiDeviceUtility) async throws -> String {
        if case .splitView(let action) = request, action != "status" { try await prepareScreen() }
        return try await bridging {
            switch request {
            case let .setting(action, value, bundleID):
                if let android = self.session as? any AndroidUtilities {
                    return try await android.androidUtility(action: action, value: value, bundleID: bundleID)
                }
                if let simulator = self.session as? any SimulatorUtilities {
                    return try await simulator.simulatorUtility(action: action, value: value, bundleID: bundleID)
                }
                throw DeviceError.unsupported(action)
            case let .media(back, front, audio, bundleID, stop):
                guard let media = self.session as? any MediaSimulation else {
                    throw DeviceError.unsupported("camera and microphone simulation")
                }
                return try await media.simulateMedia(back: back, front: front, audio: audio, bundleID: bundleID, stop: stop)
            case .splitView(let action):
                return try await self.session.controlSplitView(action: action)
            }
        }
    }

    func pasteboardText() async throws -> String? {
        try await bridging { try await session.pasteboardText() }
    }

    func orientation() -> FfiOrientation { FfiOrientation(session.orientation) }

    func refreshOrientation() async throws -> FfiOrientation {
        try await bridging { FfiOrientation(try await session.refreshOrientation()) }
    }

    func setOrientation(orientation: FfiOrientation) async throws {
        try await bridging { try await session.setOrientation(DeviceOrientation(orientation)) }
    }

    func screenshot(request: FfiScreenshotRequest) async throws -> FfiScreenshot {
        try await bridging {
            let native = try await session.screenshot()
            let turned = try ScreenshotRotation.turn(native, quarterTurns: Int(request.quarterTurns))
            let format: Screenshot.Format =
                switch request.format {
                case .png: .png
                case .jpeg(let quality): .jpeg(quality: quality)
                }
            let resolution: Screenshot.Resolution =
                switch request.resolution {
                case .native: .native
                case .points: .points
                }
            let limit = request.maxLongEdge.map { Int($0) }
            let data = try turned.encoded(format, resolution: resolution, maxLongEdge: limit)
            let size = turned.encodedSize(resolution: resolution, maxLongEdge: limit)
            return FfiScreenshot(
                data: data, imageWidth: UInt32(size.width), imageHeight: UInt32(size.height),
                pointWidth: turned.pointSize.width, pointHeight: turned.pointSize.height, scale: turned.scale
            )
        }
    }

    // MARK: Touch

    func prepareForInput() { session.prepareForInput() }

    func sendTouch(phase: FfiTouchPhase, at: FfiPoint) async throws {
        if phase == .began { try await prepareScreen() }
        let start = Date()
        try await bridging { try await session.sendTouch(TouchPhase(phase), at: CGPoint(at)) }
        await observeTouch(phase, point: CGPoint(at), finger: 0, at: start)
    }

    func sendTouches(touches: [FfiTouch]) async throws {
        if touches.contains(where: { $0.phase == .began }) { try await prepareScreen() }
        let points = touches.map {
            TouchPoint(finger: Int($0.finger), phase: TouchPhase($0.phase), location: CGPoint($0.location))
        }
        let start = Date()
        try await bridging { try await session.sendTouches(points) }
        for touch in touches {
            await observeTouch(touch.phase, point: CGPoint(touch.location), finger: UInt32(touch.finger), at: start)
        }
    }

    func tap(at: FfiPoint) async throws {
        try await prepareScreen()
        let start = Date()
        try await bridging { try await session.tap(at: CGPoint(at)) }
        await observe(.tap, action: "Tap", at: start, point: CGPoint(at))
    }

    func longPress(at: FfiPoint, duration: TimeInterval) async throws {
        try await prepareScreen()
        let start = Date()
        try await bridging { try await session.longPress(at: CGPoint(at), duration: .seconds(duration)) }
        await observe(.tap, action: "Long press", at: start, point: CGPoint(at), end: Date())
    }

    func swipe(from: FfiPoint, to: FfiPoint, duration: TimeInterval) async throws {
        try await prepareScreen()
        let start = Date()
        try await bridging { try await session.swipe(from: CGPoint(from), to: CGPoint(to), duration: .seconds(duration)) }
        await observe(.drag, action: "Swipe", at: start, point: CGPoint(from), end: Date(), endPoint: CGPoint(to))
    }

    // MARK: Keyboard and buttons

    func sendKey(key: UInt16, phase: FfiKeyPhase) async throws {
        if phase == .down { try await prepareScreen() }
        let start = Date()
        try await bridging { try await session.sendKey(HIDKey(key), phase: phase == .down ? .down : .up) }
        if phase == .down { await observe(.key, action: "Key press", at: start) }
    }

    func press(keystroke: FfiKeystroke) async throws {
        try await prepareScreen()
        let stroke = Keystroke(key: HIDKey(keystroke.key), modifiers: KeyModifiers(rawValue: keystroke.modifiers))
        let start = Date()
        try await bridging { try await session.press(stroke) }
        await observe(.key, action: "Key press", at: start)
    }

    func checkAutoReplacement(text: String) async throws -> FfiReplacementTarget? {
        let target = try await bridging { try await session.autoReplacementTarget(text) }
        return target.map { FfiReplacementTarget(processId: $0.processID, focus: $0.focus) }
    }

    func replaceTextInApp(text: String, target: FfiReplacementTarget) async throws {
        try await prepareScreen()
        let start = Date()
        try await bridging {
            try Task.checkCancellation()
            try await session.replaceTextInApp(text, target: ReplacementTarget(processID: target.processId, focus: target.focus))
        }
        await observe(.key, action: "Replace text", at: start, end: Date())
    }

    func typeText(text: String) async throws {
        try await prepareScreen()
        let start = Date()
        try await bridging { try await session.typeText(text) }
        await observe(.key, action: "Type text", at: start, end: Date())
    }

    func typeTextRouted(text: String, route: FfiTypingRoute) async throws {
        try await prepareScreen()
        let start = Date()
        try await bridging {
            let edit: TypingRoute = switch route {
            case .direct: .direct
            case .directReplace: .directReplace
            case .keys: .keys
            }
            try await session.typeText(text, route: edit)
        }
        await observe(.key, action: "Type text", at: start, end: Date())
    }

    func replaceText(text: String) async throws {
        try await prepareScreen()
        let start = Date()
        try await bridging { try await session.replaceText(text) }
        await observe(.key, action: "Replace text", at: start, end: Date())
    }

    func imeAction() async throws {
        try await prepareScreen()
        let start = Date()
        try await bridging { try await session.performIMEAction() }
        await observe(.key, action: "Keyboard action", at: start, end: Date())
    }

    func imeLayout() async throws -> FfiKeyboardLayout {
        let layout = try await bridging { try await session.imeLayout() }
        return FfiKeyboardLayout(width: layout.screen.width, height: layout.screen.height,
                                 keyboard: layout.keyboard.map(FfiRect.init), action: layout.action.map(FfiRect.init))
    }

    func systemBack() async throws {
        try await bridging { try await session.systemBack() }
    }

    func hideKeyboard() async throws -> Bool {
        try await bridging { try await session.hideKeyboard() == .hidden }
    }

    func hasRecentKeyboard() async throws -> Bool {
        try await bridging { try await session.hasRecentKeyboard() }
    }

    func resetRecentKeyboard() async throws {
        try await bridging { try await session.resetRecentKeyboard() }
    }

    func toggleKeyboard() async throws {
        let start = Date()
        try await bridging { try await session.toggleKeyboard() }
        await observe(.button, action: "Toggle keyboard", at: start)
    }

    func pressButton(button: FfiHardwareButton) async throws {
        let start = Date()
        try await bridging { try await session.pressButton(HardwareButton(button)) }
        await observe(.button, action: "Press \(button)", at: start)
    }

    func holdButton(button: FfiHardwareButton, duration: TimeInterval) async throws {
        let start = Date()
        try await bridging { try await session.holdButton(HardwareButton(button), duration: .seconds(duration)) }
        await observe(.button, action: "Hold \(button)", at: start, end: Date())
    }

    func rotateCrown(amount: Double, duration: TimeInterval) async throws {
        try await bridging { try await session.rotateCrown(by: amount, duration: .seconds(duration)) }
    }

    /// The posture with the display shown now. `activeDisplayUpdates()` replays the latest
    /// display first, so its first element is the current one.
    func postureState() async throws -> FfiPostureState {
        try await bridging {
            let state = try await session.postureState()
            var display: ActiveDisplay?
            for await current in session.activeDisplayUpdates() {
                display = current
                break
            }
            return FfiPostureState(state, display: display)
        }
    }

    func fold(request: FfiFoldRequest) async throws {
        try await bridging { try await session.fold(FoldRequest(request)) }
    }

    func perform(action: FfiSystemAction) async throws {
        try await bridging { try await session.perform(SystemAction(action)) }
    }

    // MARK: Inspection

    func hitTest(at: FfiPoint) async throws -> [FfiUiNode] {
        try await bridging {
            guard let hit = try await session.accessibilityHitTest(at: CGPoint(at)) else { return [] }
            return FfiUiNode.flatten(hit)
        }
    }

    func nativeTapTree() async throws -> [FfiUiNode] {
        try await bridging {
            guard let tree = try await session.nativeTapTree() else { return [] }
            return FfiUiNode.flatten(tree)
        }
    }

    func uiTree(forTarget: Bool) async throws -> [FfiUiNode] {
        try await bridging {
            let tree = try await forTarget ? session.uiTreeForTarget() : session.uiTree()
            return FfiUiNode.flatten(tree)
        }
    }

    func accessibilityHit(at: FfiPoint) async throws -> FfiUiNode? {
        try await bridging {
            guard let hit = try await session.accessibilityHit(at: CGPoint(at)) else { return nil }
            return FfiUiNode.flatten(hit).first
        }
    }

    // MARK: Apps

    func installedApps() async throws -> [FfiApp] {
        try await bridging { try await session.installedApps().map(FfiApp.init) }
    }

    func runningApps() async throws -> [String] {
        try await bridging { try await session.runningApps() }
    }

    func foregroundApp() async throws -> FfiApp? {
        try await bridging { try await session.foregroundApp().map(FfiApp.init) }
    }

    func launchApp(bundleId: String, options: FfiLaunchOptions) async throws -> Int32? {
        // Opening an app on a locked device unlocks it first.
        try await prepareScreen()
        let launch = AppLaunchOptions(
            arguments: options.arguments, androidExtras: options.androidExtras,
            environment: options.environment, terminateRunning: options.terminateRunning
        )
        return try await bridging { try await session.launchApp(bundleID: bundleId, options: launch) }
    }

    func terminateApp(bundleId: String) async throws {
        try await bridging { try await session.terminateApp(bundleID: bundleId) }
    }

    func installApp(path: String) async throws {
        try await bridging { try await session.installApp(at: URL(filePath: path)) }
    }

    func uninstallApp(bundleId: String) async throws {
        try await bridging { try await session.uninstallApp(bundleID: bundleId) }
    }

    func clearAppData(bundleId: String) async throws {
        try await bridging { try await session.clearAppData(bundleID: bundleId) }
    }

    func openUrl(url: String) async throws {
        try await prepareScreen()
        guard let parsed = URL(string: url) else {
            throw FfiDeviceError.OperationFailed(message: "\(url) is not a valid URL.")
        }
        try await bridging { try await session.openURL(parsed) }
    }

    func downloadAppData(bundleId: String, directory: String) async throws -> String {
        try await bridging {
            try await session.downloadAppData(bundleID: bundleId, to: URL(filePath: directory, directoryHint: .isDirectory))
                .filePath
        }
    }

    // MARK: Diagnostics

    func diagnosticReports() async throws -> [FfiReport] {
        try await bridging { try await session.diagnosticReports().map(FfiReport.init) }
    }

    func readDiagnosticReport(id: String) async throws -> Data {
        try await bridging { try await session.readDiagnosticReport(id) }
    }

    func recentLogs(filter: FfiLogFilter, interval: TimeInterval, limit: UInt32) async throws -> [FfiLogEntry] {
        let filter = LogFilter(
            process: filter.process, subsystem: filter.subsystem, messageContains: filter.messageContains,
            minimumLevel: LogLevel(filter.minimumLevel)
        )
        return try await bridging {
            try await session.recentLogs(matching: filter, last: .seconds(interval), limit: Int(limit))
                .map(FfiLogEntry.init)
        }
    }
}

/// Turns screenshots upright. The core decides how far (from the device's orientation); this
/// only moves pixels.
package enum ScreenshotRotation {
    /// `screenshot` turned `quarterTurns` quarter turns clockwise.
    package static func turn(_ screenshot: Screenshot, quarterTurns: Int) throws -> Screenshot {
        let turns = ((quarterTurns % 4) + 4) % 4
        guard turns != 0 else { return screenshot }
        let image = screenshot.image
        let width = image.width
        let height = image.height
        let (outWidth, outHeight) = turns % 2 == 0 ? (width, height) : (height, width)
        let space = image.colorSpace ?? CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB()
        guard
            let context = CGContext(
                data: nil, width: outWidth, height: outHeight, bitsPerComponent: 8, bytesPerRow: 0, space: space,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            )
        else {
            throw DeviceError.operationFailed("Could not turn the screenshot upright.")
        }
        // Core Graphics' origin is bottom-left and positive angles turn counter-clockwise.
        context.translateBy(x: CGFloat(outWidth) / 2, y: CGFloat(outHeight) / 2)
        context.rotate(by: -CGFloat(turns) * .pi / 2)
        context.draw(
            image,
            in: CGRect(x: -CGFloat(width) / 2, y: -CGFloat(height) / 2, width: CGFloat(width), height: CGFloat(height))
        )
        guard let turned = context.makeImage() else {
            throw DeviceError.operationFailed("Could not turn the screenshot upright.")
        }
        return Screenshot(image: turned, scale: screenshot.scale)
    }
}
