import Foundation
import Network
import Testing
import TetherRemoteKit
@testable import TetherRemoteHost

/// A single connection on the private loopback listener, with a new test-only
/// relay identity for each pair. The sender can bypass RemoteChannel's normal
/// splitting to exercise Network.framework's actual receive limit.
private struct ChannelPair: Sendable {
    let sender: RemoteChannel
    let reader: RemoteChannel

    static func open(_ framing: RemoteChannel.Framing) async throws -> Self {
        let queue = DispatchQueue(label: "dev.tether.tests.channel")
        let token = UUID().uuidString
        let parameters = framing == .webSocket
            ? BrowserAccess.webSocketParameters(token: token, queue: queue)
            : BrowserAccess.loopbackParameters()
        let listener = try NWListener(using: parameters)
        let (connections, accepted) = AsyncStream.makeStream(of: NWConnection.self)
        listener.newConnectionHandler = { connection in accepted.yield(connection) }
        defer {
            accepted.finish()
            listener.cancel()
        }
        try await BrowserAccess.start(listener, queue: queue) { message in Issue.record("\(message)") }
        let port = try #require(listener.port)
        let client = BrowserAccess.loopbackParameters()
        let endpoint: NWEndpoint
        if framing == .webSocket {
            let options = NWProtocolWebSocket.Options(.version13)
            options.setAdditionalHeaders([(WebSocketUpstream.tokenHeader, token)])
            options.maximumMessageSize = 2 * RemoteChannel.maxWebSocketMessage
            client.defaultProtocolStack.applicationProtocols.insert(options, at: 0)
            endpoint = .url(try #require(URL(string: "ws://127.0.0.1:\(port)/ws")))
        } else {
            endpoint = .hostPort(host: "127.0.0.1", port: port)
        }
        let sender = RemoteChannel(connection: RemoteChannel.outgoing(to: endpoint, using: client), framing: framing)
        let guardTask = Task {
            try await Task.sleep(for: .seconds(8))
            accepted.finish()
        }
        defer { guardTask.cancel() }
        async let ready: Void = sender.start(timeout: .seconds(5))
        var iterator = connections.makeAsyncIterator()
        guard let connection = await iterator.next() else {
            sender.close()
            throw TestFailure("no incoming connection")
        }
        let reader = RemoteChannel(connection: connection, framing: framing)
        do {
            try await reader.start(timeout: .seconds(5))
            try await ready
            return Self(sender: sender, reader: reader)
        } catch {
            reader.close()
            sender.close()
            throw error
        }
    }

    func close() {
        reader.close()
        sender.close()
    }

    func sendUnsplit(_ data: Data) {
        let binary = NWProtocolWebSocket.Metadata(opcode: .binary)
        let context = NWConnection.ContentContext(identifier: "test", metadata: [binary])
        sender.connection.send(content: data, contentContext: context, isComplete: true, completion: .idempotent)
    }

    func readDeadline() -> Task<Void, any Error> {
        Task {
            try await Task.sleep(for: .seconds(10))
            Issue.record("reading from a channel took too long")
            close()
        }
    }
}

struct RemoteChannelTests {
    @Test func webSocketAcceptsExactlyOneMiBAndKeepsSplitWritesInOrder() async throws {
        let pair = try await ChannelPair.open(.webSocket)
        defer { pair.close() }
        let deadline = pair.readDeadline()
        defer { deadline.cancel() }
        let limit = RemoteChannel.maxWebSocketMessage
        #expect(limit == BrowserAccess.maxIncomingMessage)
        #expect(limit == 1_048_576)
        let message = Data(repeating: 31, count: limit)
        var incoming = pair.reader.incoming().makeAsyncIterator()
        pair.sendUnsplit(message)
        let exact = try await incoming.next()
        #expect(exact?.count == limit)
        #expect(exact == message)
        pair.sender.send(message + Data([32]))
        let first = try await incoming.next()
        let last = try await incoming.next()
        #expect(first == message)
        #expect(last == Data([32]))
    }

    @Test func webSocketRefusesOneByteOverAndAnotherConnectionStillWorks() async throws {
        let oversized = try await ChannelPair.open(.webSocket)
        defer { oversized.close() }
        let other = try await ChannelPair.open(.webSocket)
        defer { other.close() }
        let deadline = oversized.readDeadline()
        let otherDeadline = other.readDeadline()
        defer {
            deadline.cancel()
            otherDeadline.cancel()
        }
        var incoming = oversized.reader.incoming().makeAsyncIterator()
        var sibling = other.reader.incoming().makeAsyncIterator()
        other.sender.send(Data([1]))
        let first = try await sibling.next()
        #expect(first == Data([1]))
        oversized.sendUnsplit(Data(repeating: 0, count: BrowserAccess.maxIncomingMessage + 1))
        do {
            let bytes = try await incoming.next()
            #expect(bytes == nil, "oversized message delivered \(bytes?.count ?? 0) bytes")
        } catch ChannelError.failed {
            // The WebSocket parser may fail the connection or report its end.
        }
        other.sender.send(Data([2]))
        let second = try await sibling.next()
        #expect(second == Data([2]))
    }

    @Test func streamDeliversTheLastBytesBeforeEOF() async throws {
        let pair = try await ChannelPair.open(.stream)
        defer { pair.close() }
        let deadline = pair.readDeadline()
        defer { deadline.cancel() }
        let bytes = Data(repeating: 7, count: 512 * 1024 + 1)
        pair.sender.connection.send(content: bytes, contentContext: .finalMessage, isComplete: true, completion: .idempotent)
        var received = Data()
        for try await chunk in pair.reader.incoming() {
            #expect(!chunk.isEmpty)
            received.append(chunk)
        }
        #expect(received == bytes)
    }

    @Test func webSocketSkipsEmptyMessagesAndStopsAtText() async throws {
        let pair = try await ChannelPair.open(.webSocket)
        defer { pair.close() }
        let deadline = pair.readDeadline()
        defer { deadline.cancel() }
        pair.sendUnsplit(Data())
        pair.sender.send(Data([17]))
        let text = NWProtocolWebSocket.Metadata(opcode: .text)
        let context = NWConnection.ContentContext(identifier: "text", metadata: [text])
        pair.sender.connection.send(content: Data("text".utf8), contentContext: context, isComplete: true, completion: .idempotent)
        var iterator = pair.reader.incoming().makeAsyncIterator()
        let first = try await iterator.next()
        #expect(first == Data([17]))
        await #expect(throws: ChannelError.failed("The peer sent a text message; the protocol is binary.")) {
            _ = try await iterator.next()
        }
    }

    @Test(arguments: [RemoteChannel.Framing.webSocket, .stream])
    func cancelledReaderStopsReceiving(_ framing: RemoteChannel.Framing) async throws {
        let pair = try await ChannelPair.open(framing)
        defer { pair.close() }
        let deadline = pair.readDeadline()
        defer { deadline.cancel() }
        let task = Task {
            for try await _ in pair.reader.incoming() {
                Issue.record("received data from an idle sender")
            }
        }
        try await Task.sleep(for: .milliseconds(50))
        task.cancel()
        _ = await task.result
        try await eventually("cancellation to close the underlying reader", timeout: .seconds(1)) {
            pair.reader.isClosed
        }
    }

    @Test(arguments: [RemoteChannel.Framing.webSocket, .stream])
    func slowReaderHoldsBackTheWriterAndResumesInOrder(_ framing: RemoteChannel.Framing) async throws {
        let pair = try await ChannelPair.open(framing)
        defer { pair.close() }
        let deadline = pair.readDeadline()
        defer { deadline.cancel() }
        let incoming = pair.reader.incoming()
        let size = RemoteChannel.maxWebSocketMessage
        let count = 24
        for value in 0..<count {
            pair.sender.send(Data(repeating: UInt8(value), count: size))
        }
        try await Task.sleep(for: .milliseconds(500))
        #expect(pair.sender.queuedBytes > 0, "an idle consumer left the transport draining into memory")
        var offset = 0
        for try await chunk in incoming {
            var remainder = chunk[...]
            while !remainder.isEmpty {
                let length = min(size - offset % size, remainder.count)
                let expected = UInt8(offset / size)
                #expect(remainder.prefix(length) == Data(repeating: expected, count: length))
                remainder = remainder.dropFirst(length)
                offset += length
            }
            if offset >= count * size { break }
        }
        #expect(offset == count * size)
        try await eventually("all pending writes to drain") { pair.sender.queuedBytes == 0 }
    }
}
