import Foundation
import Synchronization
import TetherCore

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
    private let idleTime: Duration
    private let timeout: Duration
    private var installed = false
    private var channel: Channel?
    private var expiry: Task<Void, Never>?
    private var closed = false
    private var busy = false
    private var queue: [CheckedContinuation<Void, Never>] = []

    init(dexURL: URL?, idleTime: Duration = .milliseconds(1800), timeout: Duration = .seconds(3)) {
        self.dexURL = dexURL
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
        await acquire()
        defer { advance() }
        try checkActive()
        expiry?.cancel()
        await disconnect()
        try checkActive()
        if dexURL != nil { try await checkAvailability(adb) }
        return try await adb.shell(command, timeout: timeout)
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
                    let xml = try await channel.read(timeout: timeout)
                    try checkActive()
                    let result = try AndroidAccessibility.tree(fromDump: xml, geometry: geometry)
                    guard !result.children.isEmpty else { throw DeviceError.operationFailed("Empty Android hierarchy.") }
                    expiry = Task { [weak self, idleTime] in
                        do { try await Task.sleep(for: idleTime) } catch { return }
                        await self?.expire()
                    }
                    return result
                }
            } catch {
                // A missing or incompatible agent, a broken stream, or invalid XML must never
                // become a partial result. Drop that stream before starting uiautomator.
                await disconnect()
                installed = false
                try checkActive()
                try await checkAvailability(adb)
            }
        }
        return try await dump(over: adb, geometry: geometry)
    }

    private func checkActive() throws {
        try Task.checkCancellation()
        if closed { throw DeviceError.operationFailed("Android UI reader disconnected.") }
    }

    private func advance() {
        if queue.isEmpty { busy = false } else { queue.removeFirst().resume() }
    }

    private func checkAvailability(_ adb: any AdbTransport) async throws {
        let result = try? await adb.shell(
            "dumpsys accessibility | grep -i -m1 '^ *Ui *Automation\\['", timeout: .seconds(2))
        try checkActive()
        if let result, !result.output.isEmpty {
            throw DeviceError.operationFailed("Another tool is using Android UiAutomation. Retry when it finishes.")
        }
    }

    private func dump(over adb: any AdbTransport, geometry: AndroidAccessibility.Geometry) async throws -> UIElement {
        // A dump interrupted on another stream must not supply this call's XML.
        let path = "/data/local/tmp/tether-ui-\(UUID().uuidString).xml"
        let result = try await adb.shell(
            "dumpsys window displays | grep -m1 mCurrentRotation; uiautomator dump \(path) >/dev/null && cat \(path); rm -f \(path)",
            timeout: .seconds(30))
        try checkActive()
        guard let xml = AndroidAccessibility.xml(fromDumpOutput: result.output) else {
            throw DeviceError.operationFailed("uiautomator could not read the screen: \(result.failureMessage)")
        }
        var current = geometry
        if let rotation = AndroidParsing.displayRotation(result.output) {
            current.orientation = AndroidParsing.orientation(rotation: rotation)
        }
        return try AndroidAccessibility.tree(fromDump: xml, geometry: current)
    }

    private func expire() async {
        guard !Task.isCancelled, !busy else { return }
        busy = true
        defer { advance() }
        await disconnect()
    }

    private func disconnect() async {
        let current = channel
        channel = nil
        await current?.close()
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
                "exec:\(command)", onData: { replies.receive($0) }, onClose: { _ in replies.finish() })
            return Self(stream: stream, replies: replies)
        }

        func read(timeout: Duration) async throws -> Data {
            let pending = try replies.begin()
            try await stream.write(Data("R".utf8))
            return try await pending.value(timeout: timeout, operation: "reading the Android UI") { stream.close() }
        }

        func close() async {
            defer { stream.close() }
            guard !replies.isClosed else { return }
            try? await stream.write(Data("Q".utf8))
            _ = try? await replies.finished.value(timeout: .milliseconds(600), operation: "releasing Android UiAutomation")
        }
    }

    /// The adb callback may split either the four-byte big-endian length or the UTF-8 payload.
    /// There is at most one outstanding request and unsolicited bytes invalidate the stream.
    private final class Replies: Sendable {
        private struct State {
            var closed = false
            var pending: AsyncResult<Data>?
            var buffer = Data()
        }

        private let state = Mutex(State())
        let finished = AsyncResult<Void>()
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

        func finish() {
            let pending = state.withLock { state -> AsyncResult<Data>? in
                state.closed = true
                defer { state.pending = nil }
                return state.pending
            }
            pending?.resolve(.failure(DeviceError.operationFailed("Android UI reader disconnected.")))
            finished.resolve(.success(()))
        }
    }
}
