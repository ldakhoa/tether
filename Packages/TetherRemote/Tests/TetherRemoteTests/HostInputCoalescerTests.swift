import Foundation
import Synchronization
import Testing
@testable import TetherRemoteHost

struct HostInputCoalescerTests {
    private func touch(_ finger: UInt8, _ phase: RemoteTouchPhase, _ x: Float) -> RemoteTouch {
        RemoteTouch(finger: finger, phase: phase, x: x, y: 0.5)
    }

    private func move(_ x: Float, device: String = "A", fingers: [UInt8] = [0]) -> ClientMessage {
        .touches(deviceId: device, touches: fingers.map { touch($0, .moved, x) })
    }

    private func foldableMove(_ x: Float, stream: UInt32 = 1, revision: UInt32 = 1) -> ClientMessage {
        .foldableTouches(streamId: stream, displayRevision: revision, touches: [touch(0, .moved, x)])
    }

    @Test func consecutiveMovesCollapseToTheNewest() {
        #expect(HostInputCoalescer.coalesce([move(0.1), move(0.2), move(0.3)]) == [move(0.3)])
        #expect(HostInputCoalescer.coalesce([foldableMove(0.1), foldableMove(0.2)]) == [foldableMove(0.2)])
        let pinch = [move(0.1, fingers: [0, 1]), move(0.2, fingers: [1, 0])]
        #expect(HostInputCoalescer.coalesce(pinch) == [pinch[1]], "the same fingers in another order")
    }

    @Test func aLandingOrALiftIsKeptAndEndsTheRunOfMoves() {
        let began = ClientMessage.touches(deviceId: "A", touches: [touch(0, .began, 0)])
        let ended = ClientMessage.touches(deviceId: "A", touches: [touch(0, .ended, 0.5)])
        let messages = [began, move(0.1), move(0.2), ended, move(0.3), move(0.4)]
        #expect(HostInputCoalescer.coalesce(messages) == [began, move(0.2), ended, move(0.4)])

        // A message where one finger moves and another lands is not a move-only message.
        let mixed = ClientMessage.touches(deviceId: "A", touches: [touch(0, .moved, 0.2), touch(1, .began, 0.2)])
        #expect(HostInputCoalescer.coalesce([move(0.1), mixed, move(0.3, fingers: [0, 1])])
            == [move(0.1), mixed, move(0.3, fingers: [0, 1])])
    }

    @Test func differentTargetsOrFingersAreNotMerged() {
        let devices = [move(0.1, device: "A"), move(0.2, device: "B")]
        #expect(HostInputCoalescer.coalesce(devices) == devices)
        let fingers = [move(0.1, fingers: [0]), move(0.2, fingers: [0, 1])]
        #expect(HostInputCoalescer.coalesce(fingers) == fingers)
        let streams = [foldableMove(0.1, stream: 1), foldableMove(0.2, stream: 2)]
        #expect(HostInputCoalescer.coalesce(streams) == streams)
        let revisions = [foldableMove(0.1, revision: 1), foldableMove(0.2, revision: 2)]
        #expect(HostInputCoalescer.coalesce(revisions) == revisions)
        let kinds = [move(0.1), foldableMove(0.2)]
        #expect(HostInputCoalescer.coalesce(kinds) == kinds)
    }

    @Test func otherMessagesKeepTheirOrderAndSeparateMoves() {
        let messages: [ClientMessage] = [
            .button(deviceId: "A", button: .home),
            move(0.1),
            .text(deviceId: "A", text: "hi"),
            move(0.2),
            .screenshot(requestId: 3, deviceId: "A"),
            .stopStream(streamId: 1),
            .text(deviceId: "A", text: "hi"),
        ]
        #expect(HostInputCoalescer.coalesce(messages) == messages)
    }

    @Test func theQueueAppliesInOrderAndDropsWhatComesAfterFinish() async {
        let queue = HostInputQueue()
        let (applied, collector) = AsyncStream<ClientMessage>.makeStream()
        let consumer = Task { await queue.run { message, _ in collector.yield(message) } }
        let began = ClientMessage.touches(deviceId: "A", touches: [touch(0, .began, 0)])
        let ended = ClientMessage.touches(deviceId: "A", touches: [touch(0, .ended, 0)])
        for message in [began, move(0.1), ended] { queue.send(message) }
        var received: [ClientMessage] = []
        for await message in applied {
            received.append(message)
            if message == ended { break }
        }
        // The moves may or may not have piled up; either way the landing and the lift arrive, in order.
        #expect(received.first == began)
        #expect(received.last == ended)
        queue.finish()
        queue.send(move(0.5))
        await consumer.value
    }

    @Test func movesOnlyCoalesceWithinTheOriginalGrant() async throws {
        let queue = HostInputQueue(parallelism: 2)
        let old = SessionAccessGrant(), fresh = SessionAccessGrant()
        queue.send(move(0.1), to: "A", grant: old)
        queue.send(move(0.2), to: "A", grant: old)
        old.revoke()
        queue.send(move(0.3), to: "A", grant: fresh)
        queue.send(move(0.4), to: "A", grant: fresh)
        let applied = Mutex<[ClientMessage]>([])
        let consumer = Task {
            await queue.run { message, grant in
                if grant === old { #expect(!old.isValid) }
                else { #expect(grant === fresh && fresh.isValid) }
                applied.withLock { $0.append(message) }
            }
        }
        defer { queue.finish(); consumer.cancel() }
        let expected = [move(0.2), move(0.4)]
        try await eventually("one move per grant") { applied.withLock { $0 == expected } }
    }

    @Test func differentDevicesCanProgressWhileEachKeepsItsOwnInputOrder() async throws {
        let queue = HostInputQueue(parallelism: 2)
        let gate = AsyncStream<Void>.makeStream()
        let start = ClientMessage.touches(deviceId: "A", touches: [touch(0, .began, 0)])
        let end = ClientMessage.touches(deviceId: "A", touches: [touch(0, .ended, 0.5)])
        let other = move(0.3, device: "B")
        let stop = ClientMessage.stopStream(streamId: 1)
        let applied = Mutex<[ClientMessage]>([])
        let consumer = Task {
            await queue.run { message, _ in
                applied.withLock { $0.append(message) }
                if message == start { for await _ in gate.stream {} }
            }
        }
        defer {
            gate.continuation.finish()
            queue.finish()
            consumer.cancel()
        }
        queue.send(start, to: "A")
        try await eventually("first device busy") { applied.withLock { $0 == [start] } }
        queue.send(move(0.1), to: "A")
        queue.send(other, to: "B")
        queue.send(move(0.2), to: "A")
        queue.send(end, to: "A")
        queue.send(stop, to: "A")
        try await eventually("only B bypassed the blocked touch") { applied.withLock { $0 == [start, other] } }
        gate.continuation.finish()
        let expected = [start, other, move(0.2), end, stop]
        try await eventually("latest position, lift, then stop") { applied.withLock { $0 == expected } }
    }

    @Test func aFullQueueLimitsParallelWorkAndGivesWaitingDevicesATurn() async throws {
        let queue = HostInputQueue(parallelism: 2)
        let first = AsyncStream<Void>.makeStream()
        let second = AsyncStream<Void>.makeStream()
        let applied = Mutex<[ClientMessage]>([])
        let a = move(0.1)
        let b = move(0.2, device: "B")
        let c = move(0.3, device: "C")
        let next = move(0.4)
        let consumer = Task {
            await queue.run { message, _ in
                applied.withLock { $0.append(message) }
                if message == a { for await _ in first.stream {} }
                if message == b { for await _ in second.stream {} }
            }
        }
        defer {
            first.continuation.finish()
            second.continuation.finish()
            queue.finish()
            consumer.cancel()
        }
        queue.send(a, to: "A")
        queue.send(b, to: "B")
        try await eventually("both slots busy") { applied.withLock { $0.count == 2 } }
        queue.send(next, to: "A")
        queue.send(c, to: "C")
        // B remains blocked. A's worker must give C its turn before resuming A.
        first.continuation.finish()
        try await eventually("all queued work completed") { applied.withLock { $0.count == 4 } }
        #expect(applied.withLock { Array($0.suffix(2)) } == [c, next])
    }
}
