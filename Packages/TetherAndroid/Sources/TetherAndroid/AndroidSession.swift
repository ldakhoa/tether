import CoreGraphics
import Foundation
import ImageIO
import Synchronization
import TetherCore

/// An open connection to one running Android emulator.
///
/// Frames and input go through the emulator's gRPC service when it was started with `-grpc`
/// (Tether always starts it so): a stream of raw frames, and touch and key events that reach the
/// guest's input devices in about a millisecond. Everything that happens inside Android
/// (the accessibility tree, apps, logs, settings, rotation) goes through adb. Without gRPC, the
/// session falls back to adb for frames (`screencap`, a few per second) and input (`input`).
public final class AndroidSession: DeviceSession {
    public let device: DeviceDescriptor
    public let emulator: RunningEmulator

    private struct State {
        var orientation: DeviceOrientation = .portrait
        var simulatedLocation: GeoLocation?
        var routeTask: Task<Void, Never>?
        var orientationTask: Task<Void, Never>?
        /// gRPC touch identifier per finger that is down.
        var fingers: [Int: Int] = [:]
        var nextIdentifier = 1
        var processNames: [Int32: String] = [:]
        var invalidated = false
    }

    let adb: AdbConnection
    let controller: EmulatorController?
    let console: EmulatorConsole?
    private let androidDisplay: AndroidDisplay?
    private let pollingDisplay: AdbPollingDisplay?
    /// Native framebuffer size in pixels and pixels per point.
    let pixelSize: CGSize
    let scale: Double
    let emulatorVersion: String
    /// The Android API level (`ro.build.version.sdk`); 0 when it could not be read.
    let apiLevel: Int
    private let state = Mutex(State())
    /// What a person must still do for HTTPS after the last `setNetworkRoute`.
    let certificateStep = Mutex<String?>(nil)
    private let orientationChanges = Broadcaster<DeviceOrientation>(delivery: .everyValue, replaysLatest: true)

    private init(
        device: DeviceDescriptor, emulator: RunningEmulator, adb: AdbConnection, controller: EmulatorController?,
        console: EmulatorConsole?, display: AndroidDisplay?, pollingDisplay: AdbPollingDisplay?, pixelSize: CGSize,
        scale: Double, emulatorVersion: String, apiLevel: Int, orientation: DeviceOrientation
    ) {
        self.device = device
        self.emulator = emulator
        self.adb = adb
        self.controller = controller
        self.console = console
        self.androidDisplay = display
        self.pollingDisplay = pollingDisplay
        self.pixelSize = pixelSize
        self.scale = scale
        self.emulatorVersion = emulatorVersion
        self.apiLevel = apiLevel
        state.withLock { $0.orientation = orientation }
        orientationChanges.send(orientation)
    }

    static func open(device: DeviceDescriptor, emulator: RunningEmulator) async throws -> AndroidSession {
        let adb = try await AdbConnection.connect(port: emulator.adbPort, key: try AdbKey.load())
        // One round trip for the geometry, the rotation and the API level.
        let probe = try await adb.shell(
            "wm size; wm density; dumpsys window displays | grep -m1 mCurrentRotation; echo api=$(getprop ro.build.version.sdk)",
            timeout: .seconds(15))
        guard let shownSize = AndroidParsing.screenSize(probe.output), let density = AndroidParsing.density(probe.output) else {
            adb.close()
            throw DeviceError.operationFailed("Could not read \(device.name)'s screen size: \(probe.failureMessage)")
        }
        // `wm size` reports the natural (portrait) size.
        let pixelSize = shownSize
        let scale = AndroidParsing.scale(density: density)
        let orientation = AndroidParsing.orientation(rotation: AndroidParsing.displayRotation(probe.output) ?? 0)
        let apiLevel = probe.output.firstMatch(of: /api=(\d+)/).flatMap { Int($0.1) } ?? 0

        var controller: EmulatorController?
        var version = ""
        // An emulator started with -grpc-use-token wants the token it wrote into its discovery file.
        if let port = emulator.grpcPort, let client = try? GRPCClient(port: port, bearerToken: emulator.grpcToken) {
            let candidate = EmulatorController(client: client)
            if let status = try? await candidate.status() {
                controller = candidate
                version = status.version
            } else {
                client.close()
            }
        }
        let console = try? EmulatorConsole(port: emulator.consolePort)

        var display: AndroidDisplay?
        var polling: AdbPollingDisplay?
        if let controller {
            display = try AndroidDisplay(controller: controller, pixelSize: pixelSize, scale: scale)
            try display?.start()
        } else {
            polling = AdbPollingDisplay(adb: adb, info: DisplayInfo(pixelSize: pixelSize, scale: scale))
            polling?.start()
        }
        let session = AndroidSession(
            device: device, emulator: emulator, adb: adb, controller: controller, console: console, display: display,
            pollingDisplay: polling, pixelSize: pixelSize, scale: scale, emulatorVersion: version, apiLevel: apiLevel, orientation: orientation)
        session.startWatchingOrientation()
        // A capture that ended without taking the emulator off its proxy (the app quit, or the
        // emulator stopped) left every app without a network; nobody else will notice.
        await session.networkRouting.clearIfStale { LoopbackSocket.isListening(port: $0) }
        return session
    }

    public var capabilities: DeviceCapabilities {
        var capabilities: DeviceCapabilities = [
            .display, .touch, .keyboard, .hardwareButtons, .uiTree, .apps, .openURL, .systemActions, .logs, .rotation,
            .settings, .diagnosticReports,
        ]
        if controller != nil { capabilities.insert(.multiTouch) }
        if console != nil { capabilities.insert(.location) }
        return capabilities
    }

    public var display: (any DeviceDisplay)? { androidDisplay ?? pollingDisplay }

    /// The gRPC display, for measuring its frame rate.
    var streamingDisplay: AndroidDisplay? { androidDisplay }

    public func invalidate() async {
        let tasks = state.withLock { state -> [Task<Void, Never>?] in
            state.invalidated = true
            return [state.routeTask, state.orientationTask]
        }
        for task in tasks { task?.cancel() }
        androidDisplay?.invalidate()
        pollingDisplay?.invalidate()
        controller?.client.close()
        console?.close()
        adb.close()
        orientationChanges.finish()
    }

    /// Runs a command in the emulator's shell (as adb's `shell` user) and returns what it wrote
    /// to standard output and standard error, and its exit status.
    public func runShell(_ command: String, timeout: Duration = .seconds(60)) async throws -> (output: String, error: String, status: Int32) {
        let result = try await adb.shell(command, timeout: timeout)
        return (result.output, result.errorText, result.exitStatus)
    }

    public func diagnostics() async -> SessionDiagnostics {
        let engine = emulatorVersion.isEmpty ? "Android Emulator" : "Android Emulator \(emulatorVersion)"
        if androidDisplay != nil {
            return SessionDiagnostics(
                engine: engine, mirror: "gRPC screenshot stream", quality: "Lossless · native resolution",
                input: "Ready")
        }
        return SessionDiagnostics(
            engine: engine, mirror: "adb screencap (no gRPC port)", quality: "Lossless · a few frames per second",
            input: "Ready (adb input, one finger)")
    }

    // MARK: Points and pixels

    func pixels(_ point: CGPoint) -> (x: Int, y: Int) {
        let x = min(max(Int((point.x * scale).rounded()), 0), Int(pixelSize.width) - 1)
        let y = min(max(Int((point.y * scale).rounded()), 0), Int(pixelSize.height) - 1)
        return (x, y)
    }

    /// A native point as the shown (rotated) pixel coordinates `input` takes.
    func shownPixels(_ point: CGPoint) -> (x: Int, y: Int) {
        let native = CGPoint(x: point.x * scale, y: point.y * scale)
        let shown = orientation.uprightPoint(for: native, in: pixelSize)
        return (Int(shown.x.rounded()), Int(shown.y.rounded()))
    }

    // MARK: Screenshot

    /// From the live stream's newest frame. (The emulator's own `getScreenshot` call crashed
    /// emulator 30.9 when it runs without a window, so it is not used.)
    public func screenshot() async throws -> Screenshot {
        if let display = androidDisplay {
            let deadline = ContinuousClock.now + .seconds(5)
            while display.latestFrame == nil && ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(20)) }
            if let frame = display.latestFrame {
                return try Screenshot(surface: frame.surface, scale: scale, colorSpace: display.info.colorSpace)
            }
        }
        let png = try await adb.exec("screencap -p", timeout: .seconds(20))
        guard let cgImage = Self.decodePNG(png) else { throw DeviceError.operationFailed("screencap returned no image.") }
        // screencap writes the picture as shown; turn it back to the native orientation.
        let turns = orientation.quarterTurnsToUpright
        return Screenshot(image: try Self.rotated(cgImage, clockwiseQuarterTurns: (4 - turns) % 4), scale: scale)
    }

    static func decodePNG(_ data: Data) -> CGImage? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
        return CGImageSourceCreateImageAtIndex(source, 0, nil)
    }

    static func turnedToNative(_ image: CGImage, emulatorRotation: Int) throws -> CGImage {
        try rotated(image, clockwiseQuarterTurns: AndroidDisplay.clockwiseTurnsToNative(emulatorRotation: emulatorRotation))
    }

    static func rotated(_ image: CGImage, clockwiseQuarterTurns turns: Int) throws -> CGImage {
        guard turns % 4 != 0 else { return image }
        let swap = turns % 2 == 1
        let width = swap ? image.height : image.width
        let height = swap ? image.width : image.height
        guard
            let context = CGContext(
                data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                space: image.colorSpace ?? CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { throw DeviceError.operationFailed("Could not turn the screenshot.") }
        // Core Graphics' origin is bottom-left, so a clockwise turn on screen is a negative angle.
        context.translateBy(x: CGFloat(width) / 2, y: CGFloat(height) / 2)
        context.rotate(by: -CGFloat(turns % 4) * .pi / 2)
        context.draw(image, in: CGRect(x: -CGFloat(image.width) / 2, y: -CGFloat(image.height) / 2, width: CGFloat(image.width), height: CGFloat(image.height)))
        guard let result = context.makeImage() else { throw DeviceError.operationFailed("Could not turn the screenshot.") }
        return result
    }

    // MARK: Orientation

    public var orientation: DeviceOrientation { state.withLock { $0.orientation } }

    public func orientationUpdates() -> AsyncStream<DeviceOrientation> { orientationChanges.stream() }

    public func refreshOrientation() async throws -> DeviceOrientation { try await readOrientation() }

    /// Locks the screen to `orientation` the way the rotation lock does: automatic rotation off,
    /// the user rotation set. Returns once Android shows it.
    public func setOrientation(_ orientation: DeviceOrientation) async throws {
        let rotation = AndroidParsing.rotation(for: orientation)
        try await adb.check(
            "settings put system accelerometer_rotation 0 && settings put system user_rotation \(rotation)",
            operation: "rotating the screen")
        // Android turns the screen only when the app in front allows that orientation; the
        // Pixel home screen, for one, stays portrait.
        let deadline = ContinuousClock.now + .seconds(4)
        while ContinuousClock.now < deadline {
            if try await readOrientation() == orientation { return }
            try await Task.sleep(for: .milliseconds(150))
        }
        throw DeviceError.timedOut("the screen to rotate (the app in front may not allow that orientation)")
    }

    @discardableResult
    func readOrientation() async throws -> DeviceOrientation {
        let output = try await adb.shell("dumpsys window displays | grep -m1 mCurrentRotation", timeout: .seconds(10)).output
        let orientation = AndroidParsing.orientation(rotation: AndroidParsing.displayRotation(output) ?? 0)
        let changed = state.withLock { state -> Bool in
            defer { state.orientation = orientation }
            return state.orientation != orientation
        }
        if changed { orientationChanges.send(orientation) }
        return orientation
    }

    /// Android rotates by itself (auto-rotate, apps that fix their orientation), so the
    /// orientation is read again every second while the session is open.
    private func startWatchingOrientation() {
        let task = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(1))
                guard let self else { return }
                _ = try? await self.readOrientation()
            }
        }
        state.withLock { $0.orientationTask = task }
    }

    // MARK: Touch

    public func sendTouch(_ phase: TouchPhase, at point: CGPoint) async throws {
        try await sendTouches([TouchPoint(finger: 0, phase: phase, location: point)])
    }

    public func sendTouches(_ touches: [TouchPoint]) async throws {
        guard let controller else { throw DeviceError.unsupported("touch input without the emulator's gRPC port") }
        let events = state.withLock { state -> [EmulatorController.Touch] in
            touches.map { touch in
                let identifier: Int
                if let existing = state.fingers[touch.finger] {
                    identifier = existing
                } else {
                    identifier = state.nextIdentifier
                    state.nextIdentifier += 1
                    state.fingers[touch.finger] = identifier
                }
                let lifted = touch.phase == .ended || touch.phase == .cancelled
                if lifted { state.fingers[touch.finger] = nil }
                let (x, y) = pixels(touch.location)
                return EmulatorController.Touch(x: x, y: y, identifier: identifier, pressure: lifted ? 0 : 1)
            }
        }
        try await controller.sendTouches(events)
    }

    public func tap(at point: CGPoint) async throws {
        if controller != nil {
            try await sendTouch(.began, at: point)
            try await Task.sleep(for: .milliseconds(50))
            try await sendTouch(.ended, at: point)
            return
        }
        let (x, y) = shownPixels(point)
        try await adb.check("input tap \(x) \(y)", operation: "tapping")
    }

    public func longPress(at point: CGPoint, duration: Duration) async throws {
        if controller != nil {
            try await sendTouch(.began, at: point)
            try await Task.sleep(for: duration)
            try await sendTouch(.ended, at: point)
            return
        }
        let (x, y) = shownPixels(point)
        let milliseconds = Int(duration.seconds * 1000)
        try await adb.check("input swipe \(x) \(y) \(x) \(y) \(milliseconds)", operation: "pressing")
    }

    public func swipe(from start: CGPoint, to end: CGPoint, duration: Duration) async throws {
        if controller != nil {
            let stepInterval = Duration.milliseconds(16)
            let steps = max(2, Int(duration / stepInterval))
            try await sendTouch(.began, at: start)
            for step in 1...steps {
                try await Task.sleep(for: stepInterval)
                let progress = Double(step) / Double(steps)
                try await sendTouch(
                    .moved, at: CGPoint(x: start.x + (end.x - start.x) * progress, y: start.y + (end.y - start.y) * progress))
            }
            try await sendTouch(.ended, at: end)
            return
        }
        let (x1, y1) = shownPixels(start)
        let (x2, y2) = shownPixels(end)
        try await adb.check("input swipe \(x1) \(y1) \(x2) \(y2) \(Int(duration.seconds * 1000))", operation: "swiping")
    }

    /// Two fingers moving apart (or together) around `center`, from `startDistance` to
    /// `endDistance` points between them.
    public func pinch(center: CGPoint, from startDistance: Double, to endDistance: Double, duration: Duration) async throws {
        let steps = max(2, Int(duration / .milliseconds(16)))
        func points(_ distance: Double) -> (CGPoint, CGPoint) {
            (CGPoint(x: center.x - distance / 2, y: center.y), CGPoint(x: center.x + distance / 2, y: center.y))
        }
        var (a, b) = points(startDistance)
        try await sendTouches([TouchPoint(finger: 0, phase: .began, location: a), TouchPoint(finger: 1, phase: .began, location: b)])
        for step in 1...steps {
            try await Task.sleep(for: .milliseconds(16))
            (a, b) = points(startDistance + (endDistance - startDistance) * Double(step) / Double(steps))
            try await sendTouches([TouchPoint(finger: 0, phase: .moved, location: a), TouchPoint(finger: 1, phase: .moved, location: b)])
        }
        try await sendTouches([TouchPoint(finger: 0, phase: .ended, location: a), TouchPoint(finger: 1, phase: .ended, location: b)])
    }

    // MARK: Keys

    public func sendKey(_ key: HIDKey, phase: KeyPhase) async throws {
        guard let controller else { throw DeviceError.unsupported("keyboard input without the emulator's gRPC port") }
        try await controller.sendKey(usage: key.rawValue, phase == .down ? .down : .up)
    }

    /// Printable ASCII goes through the emulator's keyboard; other text through `input text`,
    /// which Android also limits to what its virtual keyboard map has.
    public func typeText(_ text: String) async throws {
        let isPrintableASCII = text.unicodeScalars.allSatisfy { $0.value >= 32 && $0.value < 127 }
        if let controller, isPrintableASCII {
            // Long text overruns the emulator's keyboard buffer; send it in pieces.
            var remaining = Substring(text)
            while !remaining.isEmpty {
                let piece = remaining.prefix(64)
                remaining = remaining.dropFirst(piece.count)
                try await controller.sendText(String(piece))
            }
            return
        }
        for line in text.split(separator: "\n", omittingEmptySubsequences: false).enumerated() {
            if line.offset > 0 { try await adb.check("input keyevent 66", operation: "pressing Enter") }
            if !line.element.isEmpty {
                try await adb.check("input text \(AndroidParsing.shellQuoted(AndroidParsing.inputTextArgument(String(line.element))))", operation: "typing")
            }
        }
    }

    public func pressButton(_ button: HardwareButton) async throws {
        guard let key = AndroidKey(button) else { throw DeviceError.unsupported("the \(button.rawValue) button") }
        try await press(key)
    }

    /// The Back key: it goes back in the app, or closes the app on its first screen.
    public func systemBack() async throws {
        try await press(.back)
    }

    /// Hides the keyboard with Back, which closes an input method that is showing before it does
    /// anything else, and checks that it went. Does nothing when no keyboard is up. Throws
    /// `unsupported` when `dumpsys input_method` does not say whether a keyboard shows, since
    /// pressing Back blindly could leave the app.
    public func hideKeyboard() async throws -> KeyboardDismissal {
        guard try await keyboardIsShown() else { return .notShown }
        try await press(.back)
        let deadline = ContinuousClock.now + .seconds(3)
        while ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(200))
            if try await !keyboardIsShown() { return .hidden }
        }
        throw DeviceError.operationFailed("Pressed Back, but the keyboard is still showing.")
    }

    private func keyboardIsShown() async throws -> Bool {
        let output = try await adb.shell(
            "dumpsys input_method | grep -E 'mInputShown|isInputShown|mImeWindowVis'", timeout: .seconds(15)).output
        guard let shown = AndroidParsing.keyboardShown(inInputMethodDump: output) else {
            throw DeviceError.unsupported("telling whether the keyboard is showing on this Android version")
        }
        return shown
    }

    /// Presses one of Android's system keys, including Back and Menu.
    public func press(_ key: AndroidKey) async throws {
        if let controller, let name = AndroidParsing.grpcKeyName(for: key) {
            try await controller.sendKey(named: name)
            return
        }
        try await adb.check("input keyevent \(key.keyCode)", operation: "pressing \(key.rawValue)")
    }

    public func perform(_ action: SystemAction) async throws {
        switch action {
        case .notificationCenter:
            try await adb.check("cmd statusbar expand-notifications", operation: "opening the notification shade")
        case .controlCenter:
            try await adb.check("cmd statusbar expand-settings", operation: "opening Quick Settings")
        case .spotlight, .shake, .toggleMute:
            throw DeviceError.unsupported(action.rawValue)
        }
    }

    // MARK: Accessibility

    public func uiTree() async throws -> UIElement {
        let path = "/data/local/tmp/tether-ui.xml"
        let result = try await adb.shell(
            "dumpsys window displays | grep -m1 mCurrentRotation; uiautomator dump \(path) >/dev/null && cat \(path); rm -f \(path)",
            timeout: .seconds(30))
        guard let xml = AndroidAccessibility.xml(fromDumpOutput: result.output) else {
            throw DeviceError.operationFailed("uiautomator could not read the screen: \(result.failureMessage)")
        }
        let rotation = AndroidParsing.displayRotation(result.output) ?? 0
        let geometry = AndroidAccessibility.Geometry(
            nativePixelSize: pixelSize, scale: scale, orientation: AndroidParsing.orientation(rotation: rotation))
        return try AndroidAccessibility.tree(fromDump: xml, geometry: geometry)
    }

    // MARK: Apps

    public func installedApps() async throws -> [AppInfo] {
        let output = try await adb.check("pm list packages -f --show-versioncode", operation: "listing apps")
        return AndroidParsing.packages(output)
    }

    /// The installed packages that have a process now.
    public func runningApps() async throws -> [String] {
        let output = try await adb.check("ps -A -o NAME", operation: "listing running apps")
        let running = Set(AndroidParsing.runningPackages(fromPS: output))
        let installed = AndroidParsing.packages(try await adb.check("pm list packages", operation: "listing apps"))
        return installed.map(\.bundleID).filter(running.contains).sorted()
    }

    public func foregroundApp() async throws -> AppInfo? {
        let output = try await adb.shell("dumpsys activity activities | grep -E 'ResumedActivity'", timeout: .seconds(15)).output
        guard let package = AndroidParsing.foregroundPackage(output) else { return nil }
        let pid = try? await processID(of: package)
        return AppInfo(bundleID: package, name: package, processID: pid)
    }

    func processID(of package: String) async throws -> Int32? {
        let output = try await adb.shell("pidof \(AndroidParsing.shellQuoted(package))").output
        return output.split(separator: " ").first.flatMap { Int32($0.trimmingCharacters(in: .whitespacesAndNewlines)) }
    }

    /// Starts the package's launcher activity. Arguments are passed as the string-array extra
    /// "tether.arguments"; Android has no command line or environment for apps.
    @discardableResult
    public func launchApp(bundleID: String, options: AppLaunchOptions) async throws -> Int32? {
        let package = AndroidParsing.shellQuoted(bundleID)
        if options.terminateRunning { try await terminateApp(bundleID: bundleID) }
        let resolved = try await adb.shell(
            "cmd package resolve-activity --brief -a android.intent.action.MAIN -c android.intent.category.LAUNCHER \(package)")
        guard let component = AndroidParsing.launchableActivity(resolved.output) else {
            throw DeviceError.operationFailed("\(bundleID) is not installed or has no launcher activity.")
        }
        var command = "am start -W -n \(AndroidParsing.shellQuoted(component))"
        if !options.arguments.isEmpty {
            let joined = options.arguments.map { $0.replacingOccurrences(of: ",", with: "\\,") }.joined(separator: ",")
            command += " --esa tether.arguments \(AndroidParsing.shellQuoted(joined))"
        }
        let output = try await adb.check(command, timeout: .seconds(60), operation: "launching \(bundleID)")
        if output.contains("Error:") {
            throw DeviceError.operationFailed("Failed launching \(bundleID): \(output.trimmingCharacters(in: .whitespacesAndNewlines))")
        }
        return try? await processID(of: bundleID)
    }

    public func terminateApp(bundleID: String) async throws {
        try await adb.check("am force-stop \(AndroidParsing.shellQuoted(bundleID))", operation: "stopping \(bundleID)")
    }

    /// Installs an `.apk` by streaming it to the package manager, without a copy on the device.
    public func installApp(at url: URL) async throws {
        guard url.pathExtension.lowercased() == "apk" else {
            throw DeviceError.unsupported("installing \(url.pathExtension.isEmpty ? "this file" : ".\(url.pathExtension) files") on Android (use an .apk)")
        }
        let data = try Data(contentsOf: url)
        let output = try await adb.exec("cmd package install -r -t -S \(data.count)", input: data, timeout: .seconds(180))
        if let failure = AndroidParsing.installFailure(String(decoding: output, as: UTF8.self)) {
            throw DeviceError.operationFailed("Could not install \(url.lastPathComponent): \(failure)")
        }
    }

    public func uninstallApp(bundleID: String) async throws {
        let output = try await adb.shell("pm uninstall \(AndroidParsing.shellQuoted(bundleID))", timeout: .seconds(60))
        guard output.output.contains("Success") else {
            throw DeviceError.operationFailed("Could not remove \(bundleID): \(output.failureMessage)")
        }
    }

    public func openURL(_ url: URL) async throws {
        try await adb.check(
            "am start -a android.intent.action.VIEW -d \(AndroidParsing.shellQuoted(url.absoluteString))", operation: "opening \(url)")
    }

    // MARK: Logs

    public func logStream(matching filter: LogFilter) -> AsyncThrowingStream<LogEntry, any Error> {
        let (stream, continuation) = AsyncThrowingStream<LogEntry, any Error>.makeStream()
        let pending = Mutex(Data())
        let priority = AndroidParsing.logcatPriority(filter.minimumLevel)
        let opened = Mutex<AdbStream?>(nil)
        let task = Task { [weak self] in
            guard let self else { return }
            do {
                let adbStream = try await adb.open(
                    "exec:logcat -v threadtime -v epoch -T 1 *:\(priority)",
                    onData: { data in
                        let lines = pending.withLock { buffer -> [Substring] in
                            buffer.append(data)
                            guard let last = buffer.lastIndex(of: 0x0A) else { return [] }
                            let text = String(decoding: buffer[buffer.startIndex...last], as: UTF8.self)
                            buffer.removeSubrange(buffer.startIndex...last)
                            return text.split(whereSeparator: \.isNewline)
                        }
                        for line in lines {
                            guard var entry = AndroidParsing.logEntry(line) else { continue }
                            if let pid = entry.processID, let name = self.cachedProcessName(pid) { entry.process = name }
                            if filter.matches(entry) { continuation.yield(entry) }
                        }
                    },
                    onClose: { error in continuation.finish(throwing: error) })
                let cancelled = opened.withLock { slot -> Bool in
                    slot = adbStream
                    return Task.isCancelled
                }
                if cancelled { adbStream.close() }
                await self.refreshProcessNames()
            } catch {
                continuation.finish(throwing: error)
            }
        }
        continuation.onTermination = { _ in
            task.cancel()
            opened.withLock { $0 }?.close()
        }
        return stream
    }

    public func recentLogs(matching filter: LogFilter, last interval: Duration, limit: Int) async throws -> [LogEntry] {
        await refreshProcessNames()
        let priority = AndroidParsing.logcatPriority(filter.minimumLevel)
        let output = try await adb.exec("logcat -d -v threadtime -v epoch -t 20000 *:\(priority)", timeout: .seconds(60))
        let since = Date().addingTimeInterval(-interval.seconds)
        var entries: [LogEntry] = []
        for line in String(decoding: output, as: UTF8.self).split(whereSeparator: \.isNewline) {
            guard var entry = AndroidParsing.logEntry(line), entry.date >= since else { continue }
            if let pid = entry.processID, let name = cachedProcessName(pid) { entry.process = name }
            if filter.matches(entry) { entries.append(entry) }
        }
        return Array(entries.suffix(max(0, limit)))
    }

    /// logcat lines carry a process id; their process is named from `ps`, read now and again.
    func refreshProcessNames() async {
        guard let output = try? await adb.shell("ps -A -o PID,NAME", timeout: .seconds(10)).output else { return }
        var names: [Int32: String] = [:]
        for line in output.split(whereSeparator: \.isNewline).dropFirst() {
            let parts = line.split(separator: " ", maxSplits: 1, omittingEmptySubsequences: true)
            if parts.count == 2, let pid = Int32(parts[0]) { names[pid] = parts[1].trimmingCharacters(in: .whitespaces) }
        }
        state.withLock { $0.processNames = names }
    }

    private func cachedProcessName(_ pid: Int32) -> String? {
        state.withLock { $0.processNames[pid] }
    }

    // MARK: Crash reports

    /// Crashes and "application not responding" reports from Android's DropBox, newest first.
    /// The id is "<tag>@<seconds since 1970>".
    public func diagnosticReports() async throws -> [DiagnosticReport] {
        let output = try await adb.check("dumpsys dropbox", timeout: .seconds(30), operation: "listing crash reports")
        var reports: [DiagnosticReport] = []
        for entry in AndroidParsing.dropboxEntries(output) {
            guard let kind = AndroidParsing.reportKind(dropboxTag: entry.tag) else { continue }
            let seconds = Int(entry.date.timeIntervalSince1970)
            reports.append(
                DiagnosticReport(
                    id: "\(entry.tag)@\(seconds)", kind: kind, name: "\(entry.tag)-\(seconds).txt", processName: entry.tag,
                    date: entry.date))
        }
        return reports.sorted { $0.date > $1.date }
    }

    public func readDiagnosticReport(_ id: DiagnosticReport.ID) async throws -> Data {
        guard let at = id.lastIndex(of: "@"), let seconds = Double(id[id.index(after: at)...]) else {
            throw DeviceError.operationFailed("No crash report \(id).")
        }
        let tag = String(id[..<at])
        let output = try await adb.check(
            "dumpsys dropbox --print \(AndroidParsing.shellQuoted(tag))", timeout: .seconds(30), operation: "reading a crash report")
        for section in output.components(separatedBy: "========================================") {
            if let entry = AndroidParsing.dropboxEntries(section).first,
                Int(entry.date.timeIntervalSince1970) == Int(seconds)
            {
                return Data(section.trimmingCharacters(in: .whitespacesAndNewlines).utf8)
            }
        }
        throw DeviceError.operationFailed("No crash report \(id).")
    }

    // MARK: Settings

    public func settings() async throws -> DeviceSettingsState {
        let output = try await adb.shell("cmd uimode night; settings get system font_scale", timeout: .seconds(15)).output
        let lines = output.split(whereSeparator: \.isNewline)
        let scale = lines.last.flatMap { Double($0.trimmingCharacters(in: .whitespaces)) } ?? 1
        return DeviceSettingsState(
            appearance: AndroidParsing.nightMode(output) ?? .light,
            contentSize: AndroidParsing.contentSize(fontScale: scale),
            simulatedLocation: state.withLock { $0.simulatedLocation })
    }

    /// Up to Android 10 the night mode is locked to callers with MODIFY_DAY_NIGHT_MODE, which
    /// adb's shell user lacks ("Night mode locked, requires MODIFY_DAY_NIGHT_MODE permission").
    private var darkModeIsLocked: Bool { apiLevel > 0 && apiLevel <= 29 }

    public func settingsSupport() async -> DeviceSettingsSupport {
        var support = DeviceSettingsSupport([:], fallbackReason: "Android emulators do not have this setting in Tether yet.")
        support[.appearance] =
            darkModeIsLocked
            ? .unsupported(reason: "Android 10 and earlier let only system apps switch dark mode, so Tether cannot from outside.")
            : .supported
        support[.contentSize] = .supported
        support[.simulatedLocation] =
            controller != nil || console != nil ? .supported : .unsupported(reason: "Neither the emulator's gRPC port nor its console is reachable.")
        return support
    }

    public func apply(_ setting: DeviceSetting) async throws {
        switch setting {
        case .appearance(let appearance):
            if darkModeIsLocked {
                throw DeviceError.unsupported("dark mode on Android 10 and earlier (only system apps may switch it)")
            }
            let output = try await adb.check("cmd uimode night \(appearance == .dark ? "yes" : "no")", operation: "changing the appearance")
            if let now = AndroidParsing.nightMode(output), now != appearance {
                throw DeviceError.operationFailed("Android kept \(now == .dark ? "dark" : "light") mode.")
            }
        case .contentSize(let size):
            try await adb.check("settings put system font_scale \(AndroidParsing.fontScale(for: size))", operation: "changing the text size")
        default:
            throw DeviceError.unsupported("this setting on Android")
        }
    }

    /// The emulator's GPS reports `location`. Nil stops a route; the emulator has no location of
    /// its own to go back to, so the last one stays.
    public func setSimulatedLocation(_ location: GeoLocation?) async throws {
        state.withLock { state in
            state.routeTask?.cancel()
            state.routeTask = nil
            state.simulatedLocation = location
        }
        if let location { try await sendLocation(location) }
    }

    private func sendLocation(_ location: GeoLocation) async throws {
        guard location.isValid else { throw DeviceError.operationFailed("That location is not on Earth.") }
        if let controller {
            try await controller.setGPS(latitude: location.latitude, longitude: location.longitude)
            return
        }
        guard let console else { throw DeviceError.unsupported("simulating a location without the emulator's gRPC port or console") }
        // The console takes longitude first.
        _ = try await console.commandAsync("geo fix \(location.longitude) \(location.latitude)")
    }

    public func playRoute(_ route: [GeoLocation], speed: Double) async throws {
        guard let first = route.first else { return }
        try await sendLocation(first)
        let task = Task { [weak self] in
            var previous = first
            for point in route.dropFirst() {
                let metres = Self.distance(previous, point)
                let steps = max(1, Int(metres / max(speed, 0.1)))
                for step in 1...steps {
                    try? await Task.sleep(for: .seconds(1))
                    guard !Task.isCancelled, let self else { return }
                    let progress = Double(step) / Double(steps)
                    let here = GeoLocation(
                        latitude: previous.latitude + (point.latitude - previous.latitude) * progress,
                        longitude: previous.longitude + (point.longitude - previous.longitude) * progress)
                    try? await self.sendLocation(here)
                    self.state.withLock { $0.simulatedLocation = here }
                }
                previous = point
            }
        }
        state.withLock { state in
            state.routeTask?.cancel()
            state.routeTask = task
            state.simulatedLocation = first
        }
    }

    static func distance(_ a: GeoLocation, _ b: GeoLocation) -> Double {
        let radius = 6_371_000.0
        let dLat = (b.latitude - a.latitude) * .pi / 180
        let dLon = (b.longitude - a.longitude) * .pi / 180
        let h = sin(dLat / 2) * sin(dLat / 2) + cos(a.latitude * .pi / 180) * cos(b.latitude * .pi / 180) * sin(dLon / 2) * sin(dLon / 2)
        return 2 * radius * asin(min(1, sqrt(h)))
    }
}
