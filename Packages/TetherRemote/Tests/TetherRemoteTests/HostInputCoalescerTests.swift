import Foundation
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
        let consumer = Task { await queue.run { collector.yield($0) } }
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
}
