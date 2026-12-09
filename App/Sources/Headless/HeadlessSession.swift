import AppKit
import Foundation
import TetherCore

/// The live side of `tether headless`: the terminal (or the log file), the signals, the app's
/// log for `--verbose`, and the streams that feed `HeadlessController`.
///
/// `tether headless` replaces itself with the app's executable (exec), so this process owns the
/// terminal it was started from: Control-C reaches it directly and quits it as Quit does, and
/// lines typed into the terminal are its stdin.
@MainActor
final class HeadlessSession {
    private(set) static var current: HeadlessSession?

    let controller: HeadlessController
    private let options: HeadlessOptions
    private let output: FileHandle?
    private var signalSources: [any DispatchSourceSignal] = []
    private var tasks: [Task<Void, Never>] = []
    private var logStream: Process?
    private var terminationObserver: (any NSObjectProtocol)?

    /// Starts the run when the app was launched headless. Call once, after `AppModel.start()`.
    static func startIfHeadless(model: AppModel, options: LaunchOptions = .current) {
        guard current == nil, let headless = options.headless else { return }
        let session = HeadlessSession(model: model, options: headless)
        current = session
        session.start(model: model)
    }

    private init(model: AppModel, options: HeadlessOptions) {
        self.options = options
        output = Self.openOutput(options)
        let output = output
        let json = options.json
        let notifications = options.postsNotifications
        let notifier = model.handoffNotifier
        controller = HeadlessController(
            options: options,
            dependencies: HeadlessController.Dependencies(
                approvals: model.approvals,
                handoffs: model.handoffs,
                handoffNotifier: notifications ? notifier : nil,
                approvalNotifications: notifications ? model.environment.handoffNotifications as? any ApprovalNotificationCenter : nil,
                notificationsAllowed: { await notifier.ensurePermission() == .allowed },
                deviceName: { [weak devices = model.devices] id in devices?.device(id)?.name },
                devices: { [weak devices = model.devices] in devices?.devices ?? [] },
                serverStatus: { [weak server = model.server] in server?.statusText ?? "" },
                socketPath: model.environment.serverAddress?.path(percentEncoded: false),
                defaultSocketPath: Tether.identity.mcpSocketURL().path(percentEncoded: false),
                emit: { event in Self.write(event.line(json: json), to: output) },
                quit: { HeadlessSession.terminate() },
                failed: { HeadlessSession.exitStatus = 3 },
                startRemoteBrowser: { [weak remote = model.remote] options in
                    guard let remote else { throw RemoteRefusal("Tether is quitting.") }
                    return try await remote.startBrowserAccessForThisRun(network: options.network, extraHosts: options.allowedHosts)
                }
            )
        )
    }

    private func start(model: AppModel) {
        controller.attach()
        handleSignals()
        terminationObserver = NotificationCenter.default.addObserver(
            forName: NSApplication.willTerminateNotification, object: nil, queue: .main
        ) { _ in
            MainActor.assumeIsolated { HeadlessSession.current?.stop() }
            // A run that failed exits with its status, not the 0 that terminating gives.
            let status = HeadlessSession.exitStatus
            if status != 0 { exit(status) }
        }
        let controller = controller
        let registry = model.environment.registry
        let server = model.environment.agentServer
        tasks.append(Task { @MainActor in
            for await list in registry.deviceUpdates() { controller.devicesChanged(list) }
        })
        tasks.append(Task { @MainActor in
            for await activity in server.activity() { controller.activity(activity) }
        })
        tasks.append(Task { @MainActor in
            for await status in server.statusUpdates() { controller.serverChanged(status) }
        })
        if options.hasTerminal { readTerminal() }
        if options.verbose { streamLog() }
    }

    /// Set when the run ends in failure; the process exits with it.
    nonisolated(unsafe) static var exitStatus: Int32 = 0

    /// Quits as Quit Tether does. Not from inside a main-queue job (a task on the main actor, a
    /// signal source): `terminate` waits for `prepareToQuit`, whose answer comes on the main
    /// queue, and would wait forever. A run-loop block runs outside the queue.
    nonisolated static func terminate() {
        RunLoop.main.perform(inModes: [.common]) {
            MainActor.assumeIsolated { NSApp.terminate(nil) }
        }
        CFRunLoopWakeUp(CFRunLoopGetMain())
    }

    private func stop() {
        controller.stopped()
        tasks.forEach { $0.cancel() }
        tasks = []
        // Only the `log stream` this run started.
        if let logStream, logStream.isRunning { logStream.terminate() }
        logStream = nil
    }

    // MARK: Output

    /// Stdout with a terminal; the log file without one (`--detached`).
    private static func openOutput(_ options: HeadlessOptions) -> FileHandle? {
        guard !options.hasTerminal else { return FileHandle.standardOutput }
        let url = HeadlessOptions.logURL()
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        if !FileManager.default.fileExists(atPath: url.path(percentEncoded: false)) {
            FileManager.default.createFile(atPath: url.path(percentEncoded: false), contents: nil)
        }
        guard let handle = try? FileHandle(forWritingTo: url) else { return nil }
        _ = try? handle.seekToEnd()
        return handle
    }

    private static func write(_ line: String, to output: FileHandle?) {
        // A closed terminal or a full disk must not take the app down with it.
        try? output?.write(contentsOf: Data((line + "\n").utf8))
    }

    // MARK: Signals

    /// Control-C, `kill` and a closed terminal quit the app as Quit does, so `prepareToQuit` runs.
    private func handleSignals() {
        // Writing to a terminal that went away must not kill the process.
        signal(SIGPIPE, SIG_IGN)
        // Run in the background (`tether headless > tether.log &`), reading the terminal would
        // stop the whole app, server and all. Ignored, the read fails and only typing ends.
        signal(SIGTTIN, SIG_IGN)
        signal(SIGTTOU, SIG_IGN)
        for number in [SIGINT, SIGTERM, SIGHUP] {
            signal(number, SIG_IGN)
            let source = DispatchSource.makeSignalSource(signal: number, queue: .main)
            source.setEventHandler { HeadlessSession.terminate() }
            source.resume()
            signalSources.append(source)
        }
    }

    // MARK: Input

    /// Reads typed lines on a thread of its own; `readLine` blocks.
    private func readTerminal() {
        let thread = Thread {
            while let line = readLine(strippingNewline: true) {
                Task { @MainActor in HeadlessSession.current?.controller.handle(line: line) }
            }
        }
        thread.name = "Headless input"
        thread.start()
    }

    // MARK: Verbose

    /// The app's own log, as `log stream` shows it, one event per line.
    private func streamLog() {
        let process = Process()
        process.executableURL = URL(filePath: "/usr/bin/log")
        process.arguments = [
            "stream", "--style", "compact", "--level", "info",
            "--process", String(ProcessInfo.processInfo.processIdentifier),
        ]
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        let json = options.json
        let output = output
        let buffer = LineBuffer()
        pipe.fileHandleForReading.readabilityHandler = { handle in
            let data = handle.availableData
            guard !data.isEmpty else {
                handle.readabilityHandler = nil
                return
            }
            for line in buffer.append(data) where !Self.isHeader(line) {
                let event = HeadlessEvent(kind: .log, message: line)
                Task { @MainActor in Self.write(event.line(json: json), to: output) }
            }
        }
        do {
            try process.run()
            logStream = process
        } catch {
            Self.write(HeadlessEvent(kind: .error, message: "--verbose: could not read the app's log: \(error.localizedDescription)").line(json: json), to: output)
        }
    }

    /// `log stream`'s own first lines, which are not log events.
    nonisolated static func isHeader(_ line: String) -> Bool {
        line.hasPrefix("Filtering the log data") || line.hasPrefix("Timestamp ") || line.isEmpty
    }
}

/// Splits bytes from a pipe into lines, keeping a partial last line for the next read.
final class LineBuffer: @unchecked Sendable {
    private let lock = NSLock()
    private var pending = Data()

    func append(_ data: Data) -> [String] {
        lock.lock()
        defer { lock.unlock() }
        pending.append(data)
        var lines: [String] = []
        while let index = pending.firstIndex(of: 0x0A) {
            let line = pending[pending.startIndex..<index]
            lines.append(String(decoding: line, as: UTF8.self))
            pending.removeSubrange(pending.startIndex...index)
        }
        return lines
    }
}
