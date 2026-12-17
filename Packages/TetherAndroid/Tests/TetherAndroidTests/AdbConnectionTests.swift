import Foundation
import Synchronization
import Testing
@testable import TetherAndroid

struct AdbConnectionTests {
    /// Deliver the reader's final message while send() is still on the stack,
    /// then report the writer's failure. No emulator timing dependency.
    private final class Socket: AdbSocket {
        let send = Mutex<(@Sendable (AdbMessage) throws -> Void)?>(nil)
        let isClosed = false
        func close() {}
        func readExactly(_ count: Int) throws -> Data { throw CancellationError() }
        func write(_ data: Data) throws {
            let (message, _) = try AdbMessage.header(data.prefix(24))
            try send.withLock { $0 }?(message)
        }
    }

    @Test(arguments: [AdbMessage.open, AdbMessage.write])
    func closeAndFailedSendCompleteOnce(command: UInt32) async throws {
        let socket = Socket()
        let connection = AdbConnection(socket: socket, maxPayload: 4096, banner: "")
        let closes = Mutex(0)
        socket.send.withLock { callback in
            callback = { [weak connection] message in
                let failed = message.command == command
                connection?.handle(AdbMessage(
                    command: failed ? AdbMessage.close : AdbMessage.okay,
                    arg0: 7, arg1: message.arg0, payload: Data()
                ))
                if failed { throw CancellationError() }
            }
        }
        await #expect(throws: (any Error).self) {
            let stream = try await connection.open("shell:test", onData: { _ in }, onClose: { _ in
                closes.withLock { $0 += 1 }
            })
            try await stream.write(Data([42]))
        }
        #expect(closes.withLock { $0 } == 1)
    }

    @Test func overlappingWriteCannotReplaceThePendingWaiter() async throws {
        let socket = Socket()
        let connection = AdbConnection(socket: socket, maxPayload: 4096, banner: "")
        let (writes, sent) = AsyncStream<Void>.makeStream()
        let ack = AdbMessage(command: AdbMessage.okay, arg0: 7, arg1: 1, payload: Data())
        socket.send.withLock { callback in
            callback = { [weak connection] message in
                if message.command == AdbMessage.open { connection?.handle(ack) }
                if message.command == AdbMessage.write { sent.yield(()) }
            }
        }
        let stream = try await connection.open("shell:test", onData: { _ in }, onClose: { _ in })
        defer { stream.close() }
        async let first: Void = stream.write(Data([1]))
        var iterator = writes.makeAsyncIterator()
        _ = await iterator.next()
        await #expect(throws: (any Error).self) { try await stream.write(Data([2])) }
        connection.handle(ack)
        try await first
        sent.finish()
        #expect(await iterator.next() == nil)
    }

    @Test func failedOpenBeforeReaderCloseDoesNotNotifyTwice() async {
        let socket = Socket()
        let connection = AdbConnection(socket: socket, maxPayload: 4096, banner: "")
        let closes = Mutex(0)
        socket.send.withLock { $0 = { _ in throw CancellationError() } }
        await #expect(throws: CancellationError.self) {
            try await connection.open("shell:test", onData: { _ in }, onClose: { _ in
                closes.withLock { $0 += 1 }
            })
        }
        connection.handle(AdbMessage(command: AdbMessage.close, arg0: 7, arg1: 1, payload: Data()))
        #expect(closes.withLock { $0 } == 1)
    }
}
