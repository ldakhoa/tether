import Testing
@testable import TetherSimulator

@Suite struct SimulatorSplitViewTests {
    @Test func aHalfNeedsConsistentHitsAcrossTheRegion() {
        #expect(SimulatorSession.splitViewOwner([23, 23, 23, 23, 23, 23]) == 23)
        #expect(SimulatorSession.splitViewOwner([0, 23, 0, 23, 0, 23]) == 23)
        #expect(SimulatorSession.splitViewOwner([23, 23, 0, 23, 23, 45]) == nil)
        #expect(SimulatorSession.splitViewOwner([0, 0, 0, 23, 23, 23]) == nil)
        #expect(SimulatorSession.splitViewOwner([23, 0, 0, 23, 0, 0]) == nil)
        #expect(SimulatorSession.splitViewOwner([0, 0, 0, 0, 0, 0]) == nil)
        #expect(SimulatorSession.splitViewOwner([]) == nil)
    }

    @Test func onlyOneCoordinateSpaceCanSupplyTheTwoApps() {
        let left = [Int32](repeating: 23, count: 6)
        let right = [Int32](repeating: 45, count: 6)
        let blank = [Int32](repeating: 0, count: 6)
        let native = SimulatorSession.splitViewOwners(left + blank + left + right)
        #expect(native.0 == 23 && native.1 == 45)
        let ambiguous = SimulatorSession.splitViewOwners(left + right + right + left)
        #expect(ambiguous.0 == nil && ambiguous.1 == nil)
        let incomplete = SimulatorSession.splitViewOwners(left + blank + blank + right)
        #expect(incomplete.1 == nil)
    }
}
