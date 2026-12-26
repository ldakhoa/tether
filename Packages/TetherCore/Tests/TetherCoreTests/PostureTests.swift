import CoreGraphics
import Testing
import TetherCore
import TetherCoreTesting

/// Postures, hinge angles and folding a fake foldable.
@Suite struct PostureTests {
    @Test func thePresetsAreXcodesPoses() {
        #expect(DevicePosture.presets == [.closed, .halfOpen, .open])
        #expect(DevicePosture.presets.map(\.presetAngle) == [0, 130, 180])
        #expect(DevicePosture.unknown.presetAngle == nil)
    }

    @Test func anAngleReadsAsAPosture() {
        #expect(DevicePosture(hingeAngle: 0) == .closed)
        #expect(DevicePosture(hingeAngle: 5) == .closed)
        #expect(DevicePosture(hingeAngle: 6) == .halfOpen)
        #expect(DevicePosture(hingeAngle: 130) == .halfOpen)
        #expect(DevicePosture(hingeAngle: 175) == .open)
        #expect(DevicePosture(hingeAngle: 180) == .open)
        // Each preset reads back as itself.
        for posture in DevicePosture.presets {
            #expect(DevicePosture(hingeAngle: posture.presetAngle!) == posture)
        }
    }

    @Test func requestedAnglesStayOnTheHinge() {
        #expect(FoldRequest.hingeAngle(-20).angle == 0)
        #expect(FoldRequest.hingeAngle(250).angle == 180)
        #expect(FoldRequest.hingeAngle(90).angle == 90)
        #expect(FoldRequest.posture(.halfOpen).angle == 130)
        #expect(FoldRequest.posture(.unknown).angle == nil)
    }

    @Test func aFakeFoldableFoldsWhereItSaysItCan() async throws {
        let device = DeviceDescriptor(id: "DUO", name: "Duo", kind: .simulator, platform: .iOS, osVersion: "27.1",
                                      modelName: "iPhone Duo", state: .booted, backendID: "fake")
        let session = FakeSession(device: device)
        let cover = ActiveDisplay(id: 1, name: "Cover", info: DisplayInfo(pixelSize: CGSize(width: 1398, height: 2034), scale: 3))
        session.makeFoldable(PostureState(posture: .closed, settable: Set(DevicePosture.presets), hingeAngle: 0, angleSettable: true),
                             display: cover)
        try await session.fold(.posture(.open))
        var state = try await session.postureState()
        #expect(state.posture == .open && state.hingeAngle == 180)
        try await session.fold(.hingeAngle(60))
        state = try await session.postureState()
        #expect(state.posture == .halfOpen && state.hingeAngle == 60)
        #expect(session.events.filter { if case .fold = $0 { true } else { false } } == [.fold(.posture(.open)), .fold(.hingeAngle(60))])

        let readOnly = FakeSession(device: device)
        readOnly.makeFoldable(PostureState(posture: .closed, unsupportedReason: "No hinge here."), display: cover)
        await #expect(throws: DeviceError.self) { try await readOnly.fold(.posture(.open)) }
        #expect(try await readOnly.postureState().posture == .closed)
    }

    @Test func aFakeIPhoneDuoChangesScreensAsItFolds() async throws {
        let backend = FakeBackend(id: "fake", devices: [FakeBackend.sampleFoldable()], foldDuration: .zero)
        let session = try #require(try await backend.openSession(for: "FAKE-IPHONE-DUO") as? FakeSession)
        #expect(session.capabilities.contains(.foldable))
        let cover = session.fakeDisplay
        #expect(session.shownDisplay === cover)
        #expect(cover.info.pointSize == CGSize(width: 466, height: 678))
        #expect(session.orientation == .portrait)
        #expect(try await session.postureState().posture == .closed)

        var displays = session.activeDisplayUpdates().makeAsyncIterator()
        var orientations = session.orientationUpdates().makeAsyncIterator()
        #expect(await displays.next()?.name == "Cover")
        #expect(await orientations.next() == .portrait)

        // Opening past 40° shows the inner screen, whose picture is turned a quarter turn.
        try await session.fold(.posture(.open))
        #expect(await displays.next()?.name == "Inner")
        #expect(await orientations.next() == .landscapeRight)
        let inner = session.shownDisplay
        #expect(inner !== cover && inner.picture == .twoPanesSideways)
        #expect(inner.info.pointSize == CGSize(width: 669, height: 951))
        #expect(session.display === inner)
        #expect(session.orientation == .landscapeRight)
        #expect(try await session.postureState().hingeAngle == 180)

        // Between 20° and 40° the screen shown stays; below 20° it is the cover again.
        try await session.fold(.hingeAngle(30))
        #expect(session.shownDisplay === inner)
        try await session.fold(.posture(.closed))
        #expect(session.shownDisplay === cover)
        #expect(session.orientation == .portrait)
        #expect(try await session.postureState().posture == .closed)
    }

    @Test func turningAnOpenDuoKeepsTheInnerScreensQuarterTurn() async throws {
        let session = FakeSession.iPhoneDuo(device: FakeBackend.sampleFoldable(), foldDuration: .zero)
        try await session.fold(.posture(.open))
        // Asked to show its picture upright, the device is held a quarter turn anticlockwise.
        try await session.setOrientation(.portrait)
        #expect(session.orientation == .portrait)
        try await session.fold(.posture(.closed))
        #expect(session.orientation == .landscapeLeft)
    }
}
