import Darwin
import Foundation
import Synchronization

/// Why connecting to a probe's socket failed.
enum ProbeConnectFailure: Error, Equatable {
    /// No socket file at the path.
    case missing
    /// Nothing accepted: the process is gone, or its listen queue is full because iOS suspended it.
    case refused
    case timedOut
    case pathTooLong
    case system(Int32)
}

/// One connection to a probe's Unix-domain socket. Requests carry ids, so several may be in
/// flight; the probe answers them in order, one at a time.
final class ProbeConnection: Sendable {
    let path: String
    private let fd: Int32
    private let queue: DispatchQueue
    private let state: Mutex<State>

    private struct State {
        var nextID: UInt64 = 1
        var reader: ProbeFrameReader
        var pending: [UInt64: CheckedContinuation<ProbeResponse, any Error>] = [:]
        var closed = false
        var source: (any DispatchSourceRead)?
    }

    private init(path: String, fd: Int32, maximumFrameLength: Int) {
        self.path = path
        self.fd = fd
        queue = DispatchQueue(label: "dev.tether.viewprobe.connection")
        state = Mutex(State(reader: ProbeFrameReader(maximumBodyLength: maximumFrameLength)))
    }

    /// Connects to the socket at `path`. Throws `ProbeConnectFailure`.
    static func open(path: String, timeout: Duration, maximumFrameLength: Int, expectedPID: Int32? = nil) async throws -> ProbeConnection {
        let fd = try await Task.detached { try connectSocket(path: path, timeout: timeout) }.value
        if let expectedPID {
            var peer: pid_t = 0
            var length = socklen_t(MemoryLayout<pid_t>.size)
            guard expectedPID > 0, getsockopt(fd, SOL_LOCAL, LOCAL_PEERPID, &peer, &length) == 0, peer == expectedPID else {
                Darwin.close(fd)
                throw ProbeConnectFailure.refused
            }
        }
        let connection = ProbeConnection(path: path, fd: fd, maximumFrameLength: maximumFrameLength)
        connection.startReading()
        return connection
    }

    private static func connectSocket(path: String, timeout: Duration) throws -> Int32 {
        var address = sockaddr_un()
        let bytes = Array(path.utf8)
        guard bytes.count < MemoryLayout.size(ofValue: address.sun_path) else { throw ProbeConnectFailure.pathTooLong }
        address.sun_family = sa_family_t(AF_UNIX)
        address.sun_len = UInt8(MemoryLayout<sockaddr_un>.size)
        withUnsafeMutableBytes(of: &address.sun_path) { raw in
            raw.copyBytes(from: bytes)
            raw[bytes.count] = 0
        }
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { throw ProbeConnectFailure.system(errno) }
        var one: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))
        _ = fcntl(fd, F_SETFD, FD_CLOEXEC)
        _ = fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK)
        let result = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) }
        }
        if result == 0 { return fd }
        let error = errno
        switch error {
        case EINPROGRESS, EAGAIN:
            var descriptor = pollfd(fd: fd, events: Int16(POLLOUT), revents: 0)
            let milliseconds = Int32(clamping: Int64(timeout.seconds * 1000))
            let ready = poll(&descriptor, 1, max(milliseconds, 1))
            var socketError: Int32 = 0
            var length = socklen_t(MemoryLayout<Int32>.size)
            if ready == 1, getsockopt(fd, SOL_SOCKET, SO_ERROR, &socketError, &length) == 0, socketError == 0 { return fd }
            Darwin.close(fd)
            throw ready == 1 ? ProbeConnectFailure.refused : ProbeConnectFailure.timedOut
        case ENOENT:
            Darwin.close(fd)
            throw ProbeConnectFailure.missing
        case ECONNREFUSED, ENOTSOCK:
            // Nothing accepts there (ENOTSOCK: a file that is not a socket took its place).
            Darwin.close(fd)
            throw ProbeConnectFailure.refused
        default:
            Darwin.close(fd)
            throw ProbeConnectFailure.system(error)
        }
    }

    var isClosed: Bool { state.withLock { $0.closed } }

    private func startReading() {
        let source = DispatchSource.makeReadSource(fileDescriptor: fd, queue: queue)
        let fd = fd
        source.setEventHandler { [weak self] in self?.readAvailable() }
        source.setCancelHandler { Darwin.close(fd) }
        state.withLock { $0.source = source }
        source.resume()
    }

    private func readAvailable() {
        var chunk = [UInt8](repeating: 0, count: 64 * 1024)
        while true {
            let count = chunk.withUnsafeMutableBytes { Darwin.read(fd, $0.baseAddress, $0.count) }
            if count > 0 {
                consume(Data(chunk[0..<count]))
                if isClosed { return }
            } else if count == 0 {
                close(with: ViewProbeError.disconnected)
                return
            } else if errno == EINTR {
                continue
            } else if errno == EAGAIN || errno == EWOULDBLOCK {
                return
            } else {
                close(with: ViewProbeError.disconnected)
                return
            }
        }
    }

    private func consume(_ data: Data) {
        var delivered: [(CheckedContinuation<ProbeResponse, any Error>, Result<ProbeResponse, any Error>)] = []
        var failure: (any Error)?
        state.withLock { state in
            state.reader.append(data)
            do {
                while let frame = try state.reader.next() {
                    let response = try ProbeResponse(frame: frame)
                    if let continuation = state.pending.removeValue(forKey: response.id) {
                        delivered.append((continuation, .success(response)))
                    } else if response.id == 0, let error = response.error {
                        // The probe refused the connection as a whole (too many connections, a bad
                        // frame): it closes it after this.
                        failure = ViewProbeClient.map(error, operation: "the request", appName: "The app")
                    }
                    // A late answer to a request that already timed out is dropped.
                }
            } catch let error as ProbeFrameError {
                if case .tooLarge(let size, let limit) = error {
                    failure = ViewProbeError.frameTooLarge(size, limit: limit)
                } else {
                    failure = ViewProbeError.malformedResponse("a broken frame (\(error))")
                }
            } catch {
                failure = error
            }
        }
        for (continuation, result) in delivered { continuation.resume(with: result) }
        if let failure { close(with: failure) }
    }

    /// Sends one request and returns its response (which may carry the probe's error).
    func request(_ method: String, params: [String: ProbeJSON] = [:], timeout: Duration, operation: String) async throws
        -> ProbeResponse
    {
        let id = state.withLock { state in
            defer { state.nextID += 1 }
            return state.nextID
        }
        let frame = try ProbeRequest(id: id, method: method, params: params).frame().encoded()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<ProbeResponse, any Error>) in
                let closed = state.withLock { state in
                    if !state.closed { state.pending[id] = continuation }
                    return state.closed
                }
                if closed {
                    continuation.resume(throwing: ViewProbeError.disconnected)
                    return
                }
                if Task.isCancelled {
                    fail(id, with: CancellationError())
                    return
                }
                queue.asyncAfter(deadline: .now() + timeout.seconds) { [weak self] in
                    self?.fail(id, with: ViewProbeError.timedOut(operation))
                }
                queue.async { [weak self] in
                    guard let self else { return }
                    if !self.writeAll(frame, timeout: timeout) { self.close(with: ViewProbeError.disconnected) }
                }
            }
        } onCancel: {
            fail(id, with: CancellationError())
        }
    }

    /// Writes on the connection's queue; waits for room when the socket buffer is full.
    private func writeAll(_ data: Data, timeout: Duration) -> Bool {
        data.withUnsafeBytes { raw in
            var offset = 0
            while offset < raw.count {
                let count = Darwin.send(fd, raw.baseAddress! + offset, raw.count - offset, MSG_NOSIGNAL)
                if count > 0 {
                    offset += count
                } else if count < 0 && errno == EINTR {
                    continue
                } else if count < 0 && (errno == EAGAIN || errno == EWOULDBLOCK) {
                    var descriptor = pollfd(fd: fd, events: Int16(POLLOUT), revents: 0)
                    if poll(&descriptor, 1, Int32(clamping: Int64(timeout.seconds * 1000))) != 1 { return false }
                } else {
                    return false
                }
            }
            return true
        }
    }

    private func fail(_ id: UInt64, with error: any Error) {
        let continuation = state.withLock { $0.pending.removeValue(forKey: id) }
        continuation?.resume(throwing: error)
    }

    /// Closes the connection and fails every request in flight with `error`.
    func close(with error: any Error = ViewProbeError.disconnected) {
        let (waiting, source) = state.withLock { state -> ([CheckedContinuation<ProbeResponse, any Error>], (any DispatchSourceRead)?) in
            if state.closed { return ([], nil) }
            state.closed = true
            defer {
                state.pending.removeAll()
                state.source = nil
            }
            return (Array(state.pending.values), state.source)
        }
        source?.cancel()
        for continuation in waiting { continuation.resume(throwing: error) }
    }

    deinit {
        state.withLock { $0.source }?.cancel()
    }
}

extension Duration {
    var seconds: Double {
        let (seconds, attoseconds) = components
        return Double(seconds) + Double(attoseconds) / 1e18
    }
}
