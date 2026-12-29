import CoreGraphics
import TetherCore
import Testing

@Suite struct PersonInputTests {
    @Test func countsEachDeviceOnItsOwnAndLeavesMovesOut() {
        let input = PersonInput()
        let touch = { (phase: TouchPhase) in TouchPoint(phase: phase, location: CGPoint(x: 1, y: 2)) }
        #expect(input.count(for: "A") == 0)
        input.note([touch(.began)], on: "A")
        input.note([touch(.moved)], on: "A")
        input.note([touch(.ended)], on: "A")
        input.note("B")
        #expect(input.count(for: "A") == 2)
        #expect(input.count(for: "B") == 1)
    }
}
