import Foundation
import OSLog
import Synchronization
import TetherCore

/// Which way Tether reads an emulator's screen, for the session's diagnostics. The fast reader
/// runs `TetherAndroidAgent.dex` on the device and answers in tens of milliseconds; the fallback,
/// `uiautomator dump`, takes about two seconds a read.
enum AndroidUIReaderStatus: Sendable, Equatable {
    /// The fast reader is set up but has not read yet.
    case ready
    /// The last read came from the fast reader.
    case agent
    /// The fast reader failed on the last read, for this reason, and `uiautomator dump` answered.
    case fellBack(String)
    /// The fast reader is not used, for this reason; every read is a `uiautomator dump`.
    case off(String)

    var summary: String {
        switch self {
        case .ready: "On-device reader (\(AndroidAgentLibrary.fileName))"
        case .agent: "On-device reader (\(AndroidAgentLibrary.fileName))"
        case .fellBack(let reason): "uiautomator dump (the on-device reader failed: \(reason))"
        case .off(let reason): "uiautomator dump (\(reason))"
        }
    }
}

/// Warnings about the screen reader, in the unified log and on standard error, where the person
/// who started `tether serve` sees them.
enum AndroidUIReaderLog {
    private static let logger = Logger(subsystem: Tether.identity.loggerSubsystem, category: "AndroidUIReader")
    private static let warnedMissing = Atomic<Bool>(false)

    static func warn(_ message: String) {
        logger.warning("\(message, privacy: .public)")
        FileHandle.standardError.write(Data("warning: \(message)\n".utf8))
    }

    /// Once per process: every emulator session would say the same.
    static func missingAgent() {
        guard !warnedMissing.exchange(true, ordering: .relaxed) else { return }
        warn(
            "\(AndroidAgentLibrary.fileName) was not found beside the executable or in the app, so Android emulator "
                + "screens are read with uiautomator dump (about 2 s a read). Set TETHER_ANDROID_AGENT_DEX to its path.")
    }
}

/// A successful input request can precede both the next frame and the accessibility
/// update. Only a subsequent fast UI read needs to wait. A tap in empty space must
/// also finish if Android has no new frame to send.
struct AndroidTouchResponse: Sendable {
    let ended: ContinuousClock.Instant
    let frame: UInt64?

    func delay(at now: ContinuousClock.Instant, frame current: UInt64?) -> Duration {
        // A ripple can begin before the click handler has run. Allow a few display
        // intervals for view updates even when the first frame arrives immediately.
        let limit: Duration = frame == nil || (current != nil && current != frame)
            ? .milliseconds(50) : .milliseconds(120)
        return max(.zero, ended + limit - now)
    }
}

/// Owns just the adb stream, never a cached UI. Android allows only one UiAutomation client.
/// Release it between bursts, even if the emulator remains mirrored.
actor AndroidHierarchyReader {
    private let dexURL: URL?
    nonisolated var isEnabled: Bool { dexURL != nil }
    private let currentStatus: Mutex<AndroidUIReaderStatus>
    /// Which reader served the last read, or why the fast one is off.
    nonisolated var status: AndroidUIReaderStatus { currentStatus.withLock { $0 } }
    private var warnedFallback = false
    private let idleTime: Duration
    private let timeout: Duration
    private var installed = false
    private var channel: Channel?
    private var expiry: Task<Void, Never>?
    private var closed = false
    private var busy = false
    private var queue: [CheckedContinuation<Void, Never>] = []

    /// - Parameter offReason: why there is no `dexURL`, for the diagnostics.
    init(
        dexURL: URL?, offReason: String = "the on-device reader is not used here",
        idleTime: Duration = .milliseconds(1800), timeout: Duration = .seconds(3)
    ) {
        self.dexURL = dexURL
        self.currentStatus = Mutex(dexURL == nil ? .off(offReason) : .ready)
        self.idleTime = idleTime
        self.timeout = timeout
    }

    /// Keep the entire request, including a possible fallback dump, serialized across suspension
    /// points. Two callers must never receive each other's replies or compete for UiAutomation.
    private func acquire() async {
        if busy {
            await withCheckedContinuation { queue.append($0) }
        } else {
            busy = true
        }
    }

    /// The lock screen check uses its own uiautomator dump. Release the reader
    /// first and keep other reads queued until that dump has finished.
    func runUiAutomator(_ command: String, over adb: any AdbTransport, timeout: Duration) async throws -> ShellResult {
        try await withUiAutomation(over: adb) { try await adb.shell(command, timeout: timeout) }
    }

    /// Runs `body`, which starts a UiAutomation client of its own, with the reader released and
    /// other reads waiting until it has finished.
    func withUiAutomation<Value: Sendable>(
        over adb: any AdbTransport, _ body: @Sendable () async throws -> Value
    ) async throws -> Value {
        await acquire()
        defer { advance() }
        try checkActive()
        expiry?.cancel()
        let released = await disconnect()
        try checkActive()
        guard released else {
            throw DeviceError.operationFailed("Could not confirm that the Android UI reader stopped. Check the screen before continuing.")
        }
        if dexURL != nil { try await checkAvailability(adb, required: true) }
        return try await body()
    }

    func tree(over adb: any AdbTransport, geometry: AndroidAccessibility.Geometry) async throws -> UIElement {
        await acquire()
        defer { advance() }
        try checkActive()
        expiry?.cancel()
        if let dexURL {
            if channel == nil {
                try await checkAvailability(adb)
            }
            do {
                if channel == nil {
                    if !installed {
                        try await AndroidAgentClient.deployIfNeeded(dexURL: dexURL, over: adb)
                        installed = true
                    }
                    try checkActive()
                    channel = try await Channel.open(over: adb)
                }
                try checkActive()
                if let channel {
                    let xml = try await channel.request(.hierarchy, timeout: timeout)
                    try checkActive()
                    let result = try AndroidAccessibility.tree(fromDump: xml, geometry: geometry)
                    guard !result.children.isEmpty else { throw DeviceError.operationFailed("Empty Android hierarchy.") }
                    currentStatus.withLock { $0 = .agent }
                    scheduleExpiry()
                    return result
                }
            } catch {
                // A missing or incompatible agent, a broken stream, or invalid XML must never
                // become a partial result. Drop that stream before starting uiautomator.
                await disconnect()
                installed = false
                try checkActive()
                try await checkAvailability(adb)
                let reason = (error as? LocalizedError)?.errorDescription ?? String(describing: error)
                currentStatus.withLock { $0 = .fellBack(reason) }
                if !warnedFallback {
                    warnedFallback = true
                    AndroidUIReaderLog.warn(
                        "The on-device Android UI reader failed (\(reason)); reading the screen with uiautomator dump "
                            + "instead, which takes about 2 s. It is tried again on the next read.")
                }
            }
        }
        return try await dump(over: adb, geometry: geometry)
    }

    /// The touch map behind accessibility hit testing: the active window's nodes and the windows
    /// above it. The warm reader answers it on its own UiAutomation connection, so the next read
    /// needs no reconnect. When the reader is off, another client holds UiAutomation, or the
    /// request fails (an agent too old to know it, a broken stream, a reply `decode` rejects),
    /// the reader lets go and `fallback`, which starts a client of its own, answers instead.
    func touchMap<Value: Sendable>(
        over adb: any AdbTransport, decode: @Sendable (Data) throws -> Value,
        fallback: @Sendable () async throws -> Value
    ) async throws -> Value {
        await acquire()
        defer { advance() }
        try checkActive()
        expiry?.cancel()
        if let dexURL {
            do {
                if channel == nil {
                    try await checkAvailability(adb)
                    if !installed {
                        try await AndroidAgentClient.deployIfNeeded(dexURL: dexURL, over: adb)
                        installed = true
                    }
                    try checkActive()
                    channel = try await Channel.open(over: adb)
                }
                try checkActive()
                if let channel {
                    let reply = try await channel.request(.touchMap, timeout: timeout)
                    try checkActive()
                    let value = try decode(reply)
                    scheduleExpiry()
                    return value
                }
            } catch {
                // Nothing of a failed request is used. The stream is closed before another
                // client starts, so no late bytes can reach a later request.
                await disconnect()
                installed = false
                try checkActive()
            }
        }
        await disconnect()
        try checkActive()
        return try await fallback()
    }

    private func scheduleExpiry() {
        expiry = Task { [weak self, idleTime] in
            do { try await Task.sleep(for: idleTime) } catch { return }
            await self?.expire()
        }
    }

    private func checkActive() throws {
        try Task.checkCancellation()
        if closed { throw DeviceError.operationFailed("Android UI reader disconnected.") }
    }

    private func advance() {
        if queue.isEmpty { busy = false } else { queue.removeFirst().resume() }
    }

    private func checkAvailability(_ adb: any AdbTransport, required: Bool = false) async throws {
        // Keep the report on the device. A failed dumpsys piped to grep otherwise looks like
        // a successful check with no other client. Refuse a handoff on an unknown report.
        let check = #"""
        report=$(dumpsys accessibility)
        status=$?
        printf '%s\n' "$report" | grep -iq '^ *Ui *Automation\['
        case $? in
            0) echo busy ;;
            1)
                [ "$status" = 0 ] || exit 2
                printf '%s\n' "$report" | grep -Eiq '^[[:space:]]*(accessibility manager \(dumpsys accessibility\)|user state\[)' || exit 2
                echo free ;;
            *) exit 2 ;;
        esac
        """#
        let result = try? await adb.shell(check, timeout: .seconds(2))
        try checkActive()
        if result?.output == "busy\n" {
            throw DeviceError.operationFailed("Another tool is using Android UiAutomation. Retry when it finishes.")
        }
        if required {
            guard let result, result.succeeded, result.standardError.isEmpty, result.output == "free\n" else {
                throw DeviceError.operationFailed("Could not check whether Android UiAutomation is available.")
            }
        }
    }

    private func dump(over adb: any AdbTransport, geometry: AndroidAccessibility.Geometry) async throws -> UIElement {
        let dump = try await AndroidAccessibility.dump(over: adb)
        try checkActive()
        var current = geometry
        current.orientation = AndroidParsing.orientation(rotation: dump.rotation)
        return try AndroidAccessibility.tree(fromDump: dump.xml, geometry: current)
    }

    private func expire() async {
        guard !Task.isCancelled, !busy else { return }
        busy = true
        defer { advance() }
        await disconnect()
    }

    @discardableResult
    private func disconnect() async -> Bool {
        guard let current = channel else { return true }
        channel = nil
        return await current.close()
    }

    func close() async {
        closed = true
        expiry?.cancel()
        await disconnect()
    }

    private struct Channel: Sendable {
        let stream: any AdbStreamHandle
        let replies: Replies

        static func open(over adb: any AdbTransport) async throws -> Self {
            let replies = Replies()
            let command = "CLASSPATH=\(AndroidAgentClient.remoteDexPath) app_process / dev.tether.agent.HierarchyReader"
            let stream = try await adb.open(
                "exec:\(command)", onData: { replies.receive($0) }, onClose: { replies.finish($0) })
            return Self(stream: stream, replies: replies)
        }

        /// What the agent's HierarchyReader is asked for: one byte on the stream.
        enum Request: UInt8 {
            /// The active window as `uiautomator dump` XML.
            case hierarchy = 0x52  // R
            /// The touch map, the JSON that `TouchMap` prints.
            case touchMap = 0x54  // T

            var operation: String {
                switch self {
                case .hierarchy: "reading the Android UI"
                case .touchMap: "checking the Android touch target"
                }
            }
        }

        func request(_ request: Request, timeout: Duration) async throws -> Data {
            let pending = try replies.begin()
            try await stream.write(Data([request.rawValue]))
            return try await pending.value(timeout: timeout, operation: request.operation) { stream.close() }
        }

        /// Closing the local stream also calls onClose. Take the result before doing that.
        func close() async -> Bool {
            defer { stream.close() }
            do {
                if !replies.isClosed { try await stream.write(Data("Q".utf8)) }
                return try await replies.finished.value(timeout: .milliseconds(600), operation: "releasing Android UiAutomation")
            } catch {
                return false
            }
        }
    }

    /// The adb callback may split either the four-byte big-endian length or the UTF-8 payload
    /// (XML for a hierarchy, JSON for a touch map).
    /// There is at most one outstanding request and unsolicited bytes invalidate the stream.
    private final class Replies: Sendable {
        private struct State {
            var closed = false
            var pending: AsyncResult<Data>?
            var buffer = Data()
        }

        private let state = Mutex(State())
        let finished = AsyncResult<Bool>()
        var isClosed: Bool { state.withLock { $0.closed } }

        func begin() throws -> AsyncResult<Data> {
            try state.withLock { state in
                guard !state.closed, state.pending == nil else { throw DeviceError.operationFailed("Android UI reader disconnected.") }
                let pending = AsyncResult<Data>()
                state.pending = pending
                return pending
            }
        }

        func receive(_ data: Data) {
            state.withLock { state in
                guard !state.closed, let pending = state.pending else {
                    state.closed = true
                    return
                }
                state.buffer.append(data)
                guard state.buffer.count >= 4 else { return }
                let length = state.buffer.prefix(4).reduce(0) { ($0 << 8) | Int($1) }
                guard (1...4_194_304).contains(length), state.buffer.count <= length + 4 else {
                    state.closed = true
                    state.pending = nil
                    pending.resolve(.failure(DeviceError.operationFailed("Invalid Android hierarchy size.")))
                    return
                }
                guard state.buffer.count == length + 4 else { return }
                let xml = Data(state.buffer.dropFirst(4))
                state.buffer.removeAll(keepingCapacity: true)
                state.pending = nil
                pending.resolve(.success(xml))
            }
        }

        func finish(_ error: (any Error)?) {
            let (pending, clean) = state.withLock { state in
                defer { state.closed = true; state.pending = nil }
                return (state.pending, !state.closed && state.pending == nil && error == nil)
            }
            pending?.resolve(.failure(DeviceError.operationFailed("Android UI reader disconnected.")))
            finished.resolve(.success(clean))
        }
    }
}
