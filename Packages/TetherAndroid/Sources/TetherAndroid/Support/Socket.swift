import Darwin
import Foundation
import Synchronization
import TetherCore

/// A blocking TCP connection to a port on this Mac's loopback interface.
///
/// Every protocol here (adb, the emulator console, gRPC) reads on one dedicated thread per
/// connection and writes from any thread under a lock, so blocking calls never tie up Swift's
/// cooperative pool.
final class LoopbackSocket: Sendable {
    private let descriptor: Int32
    private let closed = Mutex(false)
    private let writeLock = Mutex(())

    /// Connects to 127.0.0.1:`port`. Throws when nothing listens there.
    init(port: Int, timeout: Duration = .seconds(5)) throws {
        let fd = Darwin.socket(AF_INET, SOCK_STREAM, 0)
        guard fd >= 0 else { throw DeviceError.operationFailed("Could not create a socket: \(String(cString: strerror(errno))).") }
        var yes: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &yes, socklen_t(MemoryLayout<Int32>.size))
        setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &yes, socklen_t(MemoryLayout<Int32>.size))
        var size: Int32 = 4 << 20
        setsockopt(fd, SOL_SOCKET, SO_RCVBUF, &size, socklen_t(MemoryLayout<Int32>.size))

        var address = sockaddr_in()
        address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        address.sin_family = sa_family_t(AF_INET)
        address.sin_port = in_port_t(UInt16(port).bigEndian)
        address.sin_addr = in_addr(s_addr: inet_addr("127.0.0.1"))

        // Connect without blocking so a stuck listener cannot hold the caller past `timeout`.
        let flags = fcntl(fd, F_GETFL)
        _ = fcntl(fd, F_SETFL, flags | O_NONBLOCK)
        let result = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(fd, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        if result != 0 && errno != EINPROGRESS {
            let message = String(cString: strerror(errno))
            Darwin.close(fd)
            throw DeviceError.operationFailed("Could not connect to port \(port): \(message).")
        }
        if result != 0 {
            var pollDescriptor = pollfd(fd: fd, events: Int16(POLLOUT), revents: 0)
            let milliseconds = Int32(timeout.components.seconds * 1000 + timeout.components.attoseconds / 1_000_000_000_000_000)
            let ready = poll(&pollDescriptor, 1, milliseconds)
            var error: Int32 = 0
            var length = socklen_t(MemoryLayout<Int32>.size)
            getsockopt(fd, SOL_SOCKET, SO_ERROR, &error, &length)
            if ready <= 0 || error != 0 {
                Darwin.close(fd)
                throw ready <= 0
                    ? DeviceError.timedOut("connecting to port \(port)")
                    : DeviceError.operationFailed("Could not connect to port \(port): \(String(cString: strerror(error))).")
            }
        }
        _ = fcntl(fd, F_SETFL, flags & ~O_NONBLOCK)
        descriptor = fd
    }

    deinit {
        close()
    }

    /// True when something accepts connections on 127.0.0.1:`port`.
    static func isListening(port: Int) -> Bool {
        (try? LoopbackSocket(port: port, timeout: .milliseconds(500))) != nil
    }

    static func canBind(port: Int) -> Bool {
        guard let number = UInt16(exactly: port), number != 0 else { return false }
        let socket = Darwin.socket(AF_INET, SOCK_STREAM, 0)
        guard socket >= 0 else { return false }
        defer { Darwin.close(socket) }
        var reuse: Int32 = 1
        guard setsockopt(socket, SOL_SOCKET, SO_REUSEADDR, &reuse, socklen_t(MemoryLayout<Int32>.size)) == 0 else { return false }
        var address = sockaddr_in()
        address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        address.sin_family = sa_family_t(AF_INET)
        address.sin_port = number.bigEndian
        address.sin_addr = in_addr(s_addr: inet_addr("127.0.0.1"))
        return withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.bind(socket, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) == 0
            }
        }
    }

    func write(_ data: Data) throws {
        try writeLock.withLock { _ in
            guard !isClosed else { throw CancellationError() }
            try data.withUnsafeBytes { (buffer: UnsafeRawBufferPointer) in
                guard var pointer = buffer.baseAddress else { return }
                var remaining = buffer.count
                while remaining > 0 {
                    let written = Darwin.send(descriptor, pointer, remaining, 0)
                    if written <= 0 {
                        if written < 0, errno == EINTR { continue }
                        throw DeviceError.operationFailed("The connection to the emulator closed (\(String(cString: strerror(errno)))).")
                    }
                    remaining -= written
                    pointer += written
                }
            }
        }
    }

    /// Reads up to `count` bytes into `buffer`. Returns 0 at the end of the stream.
    func read(into buffer: UnsafeMutableRawPointer, count: Int) throws -> Int {
        while true {
            let received = Darwin.recv(descriptor, buffer, count, 0)
            if received < 0 {
                if errno == EINTR { continue }
                throw DeviceError.operationFailed("The connection to the emulator closed (\(String(cString: strerror(errno)))).")
            }
            return received
        }
    }

    /// Reads exactly `count` bytes, or throws when the stream ends first.
    func readExactly(_ count: Int) throws -> Data {
        var data = Data(count: count)
        var offset = 0
        try data.withUnsafeMutableBytes { (buffer: UnsafeMutableRawBufferPointer) in
            guard let base = buffer.baseAddress else { return }
            while offset < count {
                let received = try read(into: base + offset, count: count - offset)
                if received == 0 { throw DeviceError.operationFailed("The emulator closed the connection.") }
                offset += received
            }
        }
        return data
    }

    /// Sets how long a read may wait; nil waits forever.
    func setReadTimeout(_ timeout: Duration?) {
        var value = timeval()
        if let timeout {
            value.tv_sec = Int(timeout.components.seconds)
            value.tv_usec = Int32(timeout.components.attoseconds / 1_000_000_000_000)
        }
        setsockopt(descriptor, SOL_SOCKET, SO_RCVTIMEO, &value, socklen_t(MemoryLayout<timeval>.size))
    }

    /// Closes the connection; a thread blocked in `read` returns.
    func close() {
        let shouldClose = closed.withLock { closed -> Bool in
            defer { closed = true }
            return !closed
        }
        guard shouldClose else { return }
        Darwin.shutdown(descriptor, SHUT_RDWR)
        _ = writeLock.withLock { _ in Darwin.close(descriptor) }
    }

    var isClosed: Bool { closed.withLock { $0 } }
}

/// Starts `body` on its own thread, for a blocking read loop.
func startReaderThread(name: String, _ body: @escaping @Sendable () -> Void) {
    let thread = Thread { body() }
    thread.name = name
    thread.qualityOfService = .userInteractive
    thread.start()
}

/// Runs blocking work on a Dispatch queue so it never ties up a thread of Swift's cooperative pool.
func runBlocking<T: Sendable>(_ body: @escaping @Sendable () throws -> T) async throws -> T {
    try await withCheckedThrowingContinuation { continuation in
        DispatchQueue.global(qos: .userInitiated).async {
            continuation.resume(with: Result { try body() })
        }
    }
}

extension Duration {
    var seconds: Double {
        Double(components.seconds) + Double(components.attoseconds) / 1e18
    }
}

/// Little-endian and big-endian integer helpers for the wire formats.
extension Data {
    mutating func appendLE<T: FixedWidthInteger>(_ value: T) {
        Swift.withUnsafeBytes(of: value.littleEndian) { append(contentsOf: $0) }
    }

    mutating func appendBE<T: FixedWidthInteger>(_ value: T) {
        Swift.withUnsafeBytes(of: value.bigEndian) { append(contentsOf: $0) }
    }

    func readLE<T: FixedWidthInteger>(_ type: T.Type, at offset: Int) -> T {
        var value: T = 0
        Swift.withUnsafeMutableBytes(of: &value) { target in
            let start = index(startIndex, offsetBy: offset)
            copyBytes(to: target.bindMemory(to: UInt8.self), from: start..<index(start, offsetBy: MemoryLayout<T>.size))
        }
        return T(littleEndian: value)
    }

    func readBE<T: FixedWidthInteger>(_ type: T.Type, at offset: Int) -> T {
        var value: T = 0
        Swift.withUnsafeMutableBytes(of: &value) { target in
            let start = index(startIndex, offsetBy: offset)
            copyBytes(to: target.bindMemory(to: UInt8.self), from: start..<index(start, offsetBy: MemoryLayout<T>.size))
        }
        return T(bigEndian: value)
    }
}
