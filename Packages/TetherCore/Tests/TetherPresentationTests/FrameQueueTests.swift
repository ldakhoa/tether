import Testing

@testable import TetherPresentation

@Suite("Frame queue")
struct FrameQueueTests {
    @Test("A frame waits for its time")
    func waits() {
        var queue = FrameQueue<Int>()
        queue.add(1, at: 10)
        guard case .wait(until: 10) = queue.next(at: 9.99) else { Issue.record("shown early"); return }
        guard case .show(1, time: 10, skipped: 0) = queue.next(at: 10) else { Issue.record("not shown"); return }
        guard case .idle = queue.next(at: 10) else { Issue.record("shown twice"); return }
    }

    @Test("Of several frames that are due only the newest is shown, and later ones keep waiting")
    func skips() {
        var queue = FrameQueue<Int>()
        for number in 1...4 { queue.add(number, at: Double(number)) }
        guard case .show(3, time: 3, skipped: 2) = queue.next(at: 3.5) else { Issue.record("wrong frame"); return }
        guard case .wait(until: 4) = queue.next(at: 3.5) else { Issue.record("lost the frame that was not due"); return }
    }

    @Test("Frames that would come after a newer one go")
    func ordered() {
        var queue = FrameQueue<Int>()
        for (number, time) in [(1, 1.0), (2, 2), (3, 3), (4, 2)] { queue.add(number, at: time) }
        #expect(Array(queue.frames) == [1, 2, 4])
        guard case .show(1, time: 1, skipped: 0) = queue.next(at: 1.5) else { Issue.record("wrong frame"); return }
        guard case .show(4, time: 2, skipped: 1) = queue.next(at: 2) else { Issue.record("wrong frame"); return }
        #expect(queue.isEmpty)
    }

    @Test("It never holds more than its capacity: the oldest frame goes")
    func bounded() {
        var queue = FrameQueue<Int>()
        for number in 0..<100 {
            queue.add(number, at: 1000 + Double(number))
            #expect(queue.count <= FrameQueue<Int>.capacity)
        }
        #expect(Array(queue.frames) == Array(94..<100))
        queue.removeAll()
        #expect(queue.isEmpty)
    }
}
