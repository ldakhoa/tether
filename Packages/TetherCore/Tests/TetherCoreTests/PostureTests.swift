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
}
