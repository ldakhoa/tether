import CoreGraphics
import Synchronization
import Testing
import TetherCore
@testable import Tether

struct InputPipelineTests {
    @Test func coalescingDropsOnlyMovesFollowedByMoves() {
        let events: [InputEvent] = [
            .touch(.began, CGPoint(x: 0, y: 0)),
            .touch(.moved, CGPoint(x: 1, y: 1)),
            .touch(.moved, CGPoint(x: 2, y: 2)),
            .touch(.moved, CGPoint(x: 3, y: 3)),
            .key(.space, .down),
            .touch(.moved, CGPoint(x: 4, y: 4)),
            .touch(.ended, CGPoint(x: 4, y: 4)),
        ]
        #expect(InputCoalescer.coalesce(events) == [
            .touch(.began, CGPoint(x: 0, y: 0)),
            .touch(.moved, CGPoint(x: 3, y: 3)),
            .key(.space, .down),
            .touch(.moved, CGPoint(x: 4, y: 4)),
            .touch(.ended, CGPoint(x: 4, y: 4)),
        ])
    }

    @Test func coalescingDropsMultiTouchMovesOfTheSameFingers() {
        func pair(_ phase: TouchPhase, _ x: CGFloat) -> InputEvent {
            .touches([
                TouchPoint(finger: 0, phase: phase, location: CGPoint(x: x, y: 0)),
                TouchPoint(finger: 1, phase: phase, location: CGPoint(x: x + 50, y: 0)),
            ])
        }
        let events: [InputEvent] = [pair(.began, 0), pair(.moved, 1), pair(.moved, 2), pair(.moved, 3), pair(.ended, 3)]
        #expect(InputCoalescer.coalesce(events) == [pair(.began, 0), pair(.moved, 3), pair(.ended, 3)])
        // A one-finger move between them is not the same gesture's newer position.
        let mixed: [InputEvent] = [pair(.moved, 1), .touch(.moved, CGPoint(x: 9, y: 9)), pair(.moved, 2)]
        #expect(InputCoalescer.coalesce(mixed) == mixed)
        let changed: [InputEvent] = [
            pair(.moved, 1), .touches([TouchPoint(finger: 1, phase: .moved, location: .zero)]),
            pair(.moved, 2), pair(.cancelled, 2), pair(.began, 3),
        ]
        #expect(InputCoalescer.coalesce(changed) == changed)
    }

    @Test(.timeLimit(.minutes(1)))
    func aMoveCanStillBeReplacedWhileThePressIsInFlight() async {
        let (deliveries, delivered) = AsyncStream<InputEvent>.makeStream()
        let (gate, resume) = AsyncStream<Void>.makeStream()
        let pipeline = InputPipeline { event in
            delivered.yield(event)
            if event == .back || event == .touch(.began, .zero) {
                for await _ in gate { break }
            }
            if case .touch(.ended, _) = event { delivered.finish() }
        }
        defer { pipeline.stop() }
        var events = deliveries.makeAsyncIterator()
        // Queue a press and move together while a previous event is being handled.
        pipeline.send(.back)
        #expect(await events.next() == .back)
        pipeline.send(.touch(.began, .zero))
        pipeline.send(.touch(.moved, CGPoint(x: 1, y: 1)))
        resume.yield()
        #expect(await events.next() == .touch(.began, .zero))

        let latest = CGPoint(x: 2, y: 2)
        pipeline.send(.touch(.moved, latest))
        pipeline.send(.touch(.ended, latest))
        resume.finish()
        #expect(await events.next() == .touch(.moved, latest))
        #expect(await events.next() == .touch(.ended, latest))
        #expect(await events.next() == nil)
    }

    @Test func pipelineDeliversInOrderAndOneAtATime() async throws {
        final class Recorder: Sendable {
            let state = Mutex<(events: [InputEvent], inFlight: Int, maxInFlight: Int)>(([], 0, 0))
        }
        let recorder = Recorder()
        let (done, finish) = AsyncStream<Void>.makeStream()
        let pipeline = InputPipeline { event in
            recorder.state.withLock { $0.inFlight += 1; $0.maxInFlight = max($0.maxInFlight, $0.inFlight) }
            try? await Task.sleep(for: .milliseconds(2))
            recorder.state.withLock { $0.events.append(event); $0.inFlight -= 1 }
            if case .touch(.ended, _) = event { finish.yield() }
        }
        pipeline.send(.touch(.began, .zero))
        for step in 1...200 {
            pipeline.send(.touch(.moved, CGPoint(x: step, y: step)))
        }
        pipeline.send(.key(.returnKey, .down))
        pipeline.send(.touch(.ended, CGPoint(x: 200, y: 200)))
        for await _ in done { break }

        let (events, _, maxInFlight) = recorder.state.withLock { $0 }
        #expect(maxInFlight == 1)
        #expect(events.first == .touch(.began, .zero))
        #expect(events.suffix(3) == [
            .touch(.moved, CGPoint(x: 200, y: 200)), .key(.returnKey, .down), .touch(.ended, CGPoint(x: 200, y: 200)),
        ])
        // Moves that piled up behind the slow device were dropped, and the survivors stay ordered.
        let moves = events.compactMap { event -> CGFloat? in
            if case .touch(.moved, let point) = event { point.x } else { nil }
        }
        #expect(moves.count < 200)
        #expect(moves == moves.sorted())
        pipeline.stop()
    }
}
