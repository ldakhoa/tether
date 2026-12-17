import Foundation
import Synchronization
import TetherCore

/// A small gRPC client over cleartext HTTP/2 ("h2c" with prior knowledge), enough for the
/// emulator's `EmulatorController` service on `-grpc <port>`: unary calls and server streams.
///
/// It encodes request headers as HPACK literals and does not decode response headers (only
/// their END_STREAM flag matters), so a failed call reports that it failed but not gRPC's reason.
/// Flow control windows are opened wide and replenished as data is consumed.
final class GRPCClient: Sendable {
    private struct Call {
        var buffer = Data()
        var received = 0
        var onMessage: @Sendable (Data) -> Void
        var onEnd: @Sendable ((any Error)?) -> Void
    }

    private struct State {
        var nextStreamID: UInt32 = 1
        var calls: [UInt32: Call] = [:]
        var failure: (any Error)?
        var unacknowledged = 0
        var upload = GRPCUploadWindow()
    }

    private enum FrameType: UInt8 {
        case data = 0, headers = 1, priority = 2, resetStream = 3, settings = 4, pushPromise = 5, ping = 6, goAway = 7,
            windowUpdate = 8, continuation = 9
    }

    static let service = "android.emulation.control.EmulatorController"

    private let socket: LoopbackSocket
    private let port: Int
    private let authority: String
    private let state = Mutex(State())
    private let bearerToken: String?

    init(port: Int, bearerToken: String? = nil) throws {
        self.port = port
        socket = try LoopbackSocket(port: port)
        authority = "127.0.0.1:\(port)"
        self.bearerToken = bearerToken
        var preface = Data("PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".utf8)
        // SETTINGS: no server push, a 2 GB stream window, 1 MB frames.
        var settings = Data()
        for (identifier, value) in [(UInt16(0x2), UInt32(0)), (0x4, 0x7FFF_FFFF), (0x5, 1 << 20)] {
            settings.appendBE(identifier)
            settings.appendBE(value)
        }
        preface.append(Self.frame(.settings, flags: 0, stream: 0, payload: settings))
        var increment = Data()
        increment.appendBE(UInt32(0x7FFF_FFFF - 65535))
        preface.append(Self.frame(.windowUpdate, flags: 0, stream: 0, payload: increment))
        try socket.write(preface)
        startReading()
    }

    deinit {
        socket.close()
    }

    func close() {
        socket.close()
    }

    var isClosed: Bool { socket.isClosed || state.withLock { $0.failure != nil } }

    func dedicatedClient() throws -> GRPCClient {
        guard !isClosed else { throw CancellationError() }
        return try GRPCClient(port: port, bearerToken: bearerToken)
    }

    func startUpload(_ method: String, onEnd: @escaping @Sendable () -> Void) throws {
        try state.withLock { state in
            guard state.nextStreamID == 1, state.failure == nil else { throw CancellationError() }
            state.nextStreamID = 3
            state.calls[1] = Call(onMessage: { _ in }, onEnd: { _ in onEnd() })
        }
        let headers = headerBlock(path: "/\(Self.service)/\(method)")
        try socket.write(Self.frame(.headers, flags: 0x4, stream: 1, payload: headers))
    }

    func upload(_ request: Data) throws -> Bool {
        guard request.count <= 16384 - 5 else { throw DeviceError.operationFailed("Audio packet too large.") }
        let allowed = try state.withLock { state in
            guard state.calls[1] != nil else { throw CancellationError() }
            return state.upload.consume(request.count + 5)
        }
        guard allowed else { return false }
        var message = Data([0])
        message.appendBE(UInt32(request.count))
        message.append(request)
        try socket.write(Self.frame(.data, flags: 0, stream: 1, payload: message))
        return true
    }

    func finishUpload() {
        try? socket.write(Self.frame(.data, flags: 0x1, stream: 1, payload: Data()))
        close()
    }

    // MARK: Calls

    /// Calls a unary method of `service` (the emulator controller unless another is named) and
    /// returns the response message.
    func unary(
        _ method: String, _ request: Data = Data(), service: String = GRPCClient.service, timeout: Duration = .seconds(10)
    ) async throws -> Data {
        let result = AsyncResult<Data>()
        let response = Mutex<Data?>(nil)
        let streamID = try start(
            method, request, service: service,
            onMessage: { message in response.withLock { if $0 == nil { $0 = message } } },
            onEnd: { error in
                if let error {
                    result.resolve(.failure(error))
                } else if let message = response.withLock({ $0 }) {
                    result.resolve(.success(message))
                } else {
                    result.resolve(.failure(DeviceError.operationFailed("The emulator's gRPC service refused \(method).")))
                }
            })
        // The call keeps its client until it ends. With a weak reference the optimizer may see the
        // caller's last use before the reply, and a release build then rejects the capture.
        return try await result.value(timeout: timeout, operation: "the emulator to answer \(method)") {
            self.cancel(streamID)
        }
    }

    /// Starts a server-streaming call. `onMessage` runs on the reader thread for each response
    /// message; `onEnd` runs once. Returns the stream id, for `cancel`.
    @discardableResult
    func start(
        _ method: String,
        _ request: Data,
        service: String = GRPCClient.service,
        onMessage: @escaping @Sendable (Data) -> Void,
        onEnd: @escaping @Sendable ((any Error)?) -> Void
    ) throws -> UInt32 {
        let streamID = try state.withLock { state -> UInt32 in
            if let failure = state.failure { throw failure }
            defer { state.nextStreamID += 2 }
            state.calls[state.nextStreamID] = Call(onMessage: onMessage, onEnd: onEnd)
            return state.nextStreamID
        }
        var frames = Self.frame(.headers, flags: 0x4, stream: streamID, payload: headerBlock(path: "/\(service)/\(method)"))
        var message = Data([0])
        message.appendBE(UInt32(request.count))
        message.append(request)
        var offset = 0
        repeat {
            let end = min(message.count, offset + 16384)
            frames.append(Self.frame(.data, flags: end == message.count ? 0x1 : 0, stream: streamID, payload: message.subdata(in: offset..<end)))
            offset = end
        } while offset < message.count
        do {
            try socket.write(frames)
        } catch {
            state.withLock { _ = $0.calls.removeValue(forKey: streamID) }
            throw error
        }
        return streamID
    }

    /// Stops a call: the server stops sending, and `onEnd` runs with a cancellation error.
    func cancel(_ streamID: UInt32) {
        var code = Data()
        code.appendBE(UInt32(0x8))  // CANCEL
        try? socket.write(Self.frame(.resetStream, flags: 0, stream: streamID, payload: code))
        end(streamID, error: CancellationError())
    }

    private func end(_ streamID: UInt32, error: (any Error)?) {
        guard let call = state.withLock({ $0.calls.removeValue(forKey: streamID) }) else { return }
        call.onEnd(error)
    }

    // MARK: Framing

    private static func frame(_ type: FrameType, flags: UInt8, stream: UInt32, payload: Data) -> Data {
        var data = Data(capacity: 9 + payload.count)
        let length = UInt32(payload.count)
        data.append(UInt8(length >> 16 & 0xFF))
        data.append(UInt8(length >> 8 & 0xFF))
        data.append(UInt8(length & 0xFF))
        data.append(type.rawValue)
        data.append(flags)
        data.appendBE(stream & 0x7FFF_FFFF)
        data.append(payload)
        return data
    }

    /// HPACK: indexed `:method POST` and `:scheme http`, the rest as literals without indexing.
    private func headerBlock(path: String) -> Data {
        var block = Data([0x83, 0x86])
        func literal(indexedName index: UInt8, _ value: String) {
            block.append(index)  // 0000xxxx: literal without indexing, name from the static table (index < 15)
            appendString(value)
        }
        func literal(_ name: String, _ value: String) {
            block.append(0x00)
            appendString(name)
            appendString(value)
        }
        func appendString(_ string: String) {
            let bytes = Array(string.utf8)
            // 7-bit prefix integer, no Huffman.
            if bytes.count < 127 {
                block.append(UInt8(bytes.count))
            } else {
                block.append(127)
                var remaining = bytes.count - 127
                while remaining >= 128 {
                    block.append(UInt8(remaining & 0x7F) | 0x80)
                    remaining >>= 7
                }
                block.append(UInt8(remaining))
            }
            block.append(contentsOf: bytes)
        }
        literal(indexedName: 0x04, path)
        literal(indexedName: 0x01, authority)
        literal("content-type", "application/grpc")
        literal("te", "trailers")
        if let bearerToken { literal("authorization", "Bearer \(bearerToken)") }
        return block
    }

    // MARK: Reading

    private func startReading() {
        startReaderThread(name: "dev.tether.android.grpc") { [self] in
            var header = [UInt8](repeating: 0, count: 9)
            do {
                while true {
                    try readFully(&header, count: 9)
                    let length = Int(header[0]) << 16 | Int(header[1]) << 8 | Int(header[2])
                    let type = header[3]
                    let flags = header[4]
                    let streamID = (UInt32(header[5]) << 24 | UInt32(header[6]) << 16 | UInt32(header[7]) << 8 | UInt32(header[8])) & 0x7FFF_FFFF
                    let payload = length > 0 ? try socket.readExactly(length) : Data()
                    try handle(type: type, flags: flags, streamID: streamID, payload: payload)
                }
            } catch {
                let failure = socket.isClosed ? DeviceError.operationFailed("The gRPC connection was closed.") : error
                let calls = state.withLock { state -> [Call] in
                    state.failure = failure
                    defer { state.calls.removeAll() }
                    return Array(state.calls.values)
                }
                for call in calls { call.onEnd(failure) }
            }
        }
    }

    private func readFully(_ buffer: inout [UInt8], count: Int) throws {
        var offset = 0
        try buffer.withUnsafeMutableBytes { raw in
            while offset < count {
                let received = try socket.read(into: raw.baseAddress! + offset, count: count - offset)
                if received == 0 { throw DeviceError.operationFailed("The emulator closed the gRPC connection.") }
                offset += received
            }
        }
    }

    private func handle(type: UInt8, flags: UInt8, streamID: UInt32, payload: Data) throws {
        switch FrameType(rawValue: type) {
        case .data:
            var body = payload
            if flags & 0x8 != 0, let padding = payload.first {
                body = payload.subdata(in: payload.startIndex + 1..<payload.endIndex - Int(padding))
            }
            deliver(body, streamID: streamID, frameLength: payload.count)
            if flags & 0x1 != 0 { end(streamID, error: nil) }
        case .headers, .continuation:
            if flags & 0x1 != 0 { end(streamID, error: nil) }
        case .resetStream:
            end(streamID, error: DeviceError.operationFailed("The emulator's gRPC service ended the call."))
        case .settings:
            if flags & 0x1 == 0 {
                for offset in stride(from: 0, to: payload.count - 5, by: 6) where payload.readBE(UInt16.self, at: offset) == 4 {
                    let size = payload.readBE(UInt32.self, at: offset + 2)
                    guard size <= Int32.max else { throw DeviceError.operationFailed("Invalid gRPC stream window.") }
                    state.withLock { $0.upload.resize(Int(size)) }
                }
                try socket.write(Self.frame(.settings, flags: 0x1, stream: 0, payload: Data()))
            }
        case .windowUpdate:
            if payload.count == 4, streamID <= 1 {
                let credit = payload.readBE(UInt32.self, at: 0) & 0x7fff_ffff
                state.withLock { $0.upload.update(streamID: streamID, credit: Int(credit)) }
            }
        case .ping:
            if flags & 0x1 == 0 { try socket.write(Self.frame(.ping, flags: 0x1, stream: 0, payload: payload)) }
        case .goAway:
            throw DeviceError.operationFailed("The emulator's gRPC service closed the connection.")
        default:
            break
        }
    }

    private func deliver(_ body: Data, streamID: UInt32, frameLength: Int) {
        let (messages, onMessage, connectionCredit, streamCredit) = state.withLock {
            state -> ([Data], (@Sendable (Data) -> Void)?, Int, Int) in
            state.unacknowledged += frameLength
            let connectionCredit = state.unacknowledged >= 4 << 20 ? state.unacknowledged : 0
            if connectionCredit > 0 { state.unacknowledged = 0 }
            guard var call = state.calls[streamID] else { return ([], nil, connectionCredit, 0) }
            call.received += frameLength
            let streamCredit = call.received >= 4 << 20 ? call.received : 0
            if streamCredit > 0 { call.received = 0 }
            call.buffer.append(body)
            var messages: [Data] = []
            var offset = call.buffer.startIndex
            while call.buffer.endIndex - offset >= 5 {
                let length = Int(call.buffer.readBE(UInt32.self, at: offset - call.buffer.startIndex + 1))
                guard call.buffer.endIndex - offset >= 5 + length else {
                    // Reserve once for multi-megabyte frames so subsequent HTTP/2 chunks append in place.
                    if call.buffer.count < 5 + length {
                        call.buffer.reserveCapacity(5 + length)
                    }
                    break
                }
                let start = offset + 5
                let end = start + length
                if offset == call.buffer.startIndex && end == call.buffer.endIndex {
                    // Single complete frame occupying the entire buffer: pass zero-copy slice and
                    // replace the buffer cleanly without duplicating the payload.
                    let payloadSlice = call.buffer[start..<end]
                    messages.append(payloadSlice)
                    offset = end
                    call.buffer = Data()
                    break
                }
                messages.append(call.buffer.subdata(in: start..<end))
                offset = end
            }
            if offset != call.buffer.startIndex && !call.buffer.isEmpty {
                if offset == call.buffer.endIndex {
                    call.buffer.removeAll(keepingCapacity: true)
                } else {
                    call.buffer = call.buffer.subdata(in: offset..<call.buffer.endIndex)
                }
            }
            state.calls[streamID] = call
            return (messages, call.onMessage, connectionCredit, streamCredit)
        }
        // Give back what was consumed, in batches, for the connection and for the stream.
        var frames = Data()
        for (stream, credit) in [(UInt32(0), connectionCredit), (streamID, streamCredit)] where credit > 0 {
            var increment = Data()
            increment.appendBE(UInt32(credit))
            frames.append(Self.frame(.windowUpdate, flags: 0, stream: stream, payload: increment))
        }
        if !frames.isEmpty { try? socket.write(frames) }
        if let onMessage {
            for message in messages { onMessage(message) }
        }
    }
}
