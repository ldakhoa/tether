import CoreGraphics
import Testing
import TetherCore
@testable import Tether

/// The mirror's crown input and what it shows of a foldable.
struct CrownScrollTests {
    @Test func aWheelNotchTurnsAboutOneRow() {
        #expect(CrownScroll.turn(deltaY: -1, precise: false) == .crown(CrownScroll.unitsPerRow, CrownScroll.turnDuration))
        #expect(CrownScroll.turn(deltaY: 2, precise: false) == .crown(-2 * CrownScroll.unitsPerRow, CrownScroll.turnDuration))
    }

    @Test func trackpadTravelOfOneRowTurnsOneRowAtAnyZoom() {
        for scale: CGFloat in [0.5, 1, 2] {
            let rowOfTravel = CrownScroll.turn(deltaY: -CGFloat(CrownScroll.rowHeight) * scale, precise: true, scale: scale)
            #expect(rowOfTravel == .crown(CrownScroll.unitsPerRow, CrownScroll.turnDuration))
        }
        guard case .crown(let small, _)? = CrownScroll.turn(deltaY: -3, precise: true) else {
            Issue.record("A small scroll should still turn the crown")
            return
        }
        #expect(small > 0 && small < CrownScroll.unitsPerRow)
    }

    @Test func noTurnForNoScroll() {
        #expect(CrownScroll.turn(deltaY: 0, precise: true) == nil)
        #expect(CrownScroll.turn(deltaY: .nan, precise: false) == nil)
        #expect(CrownScroll.turn(deltaY: 5, precise: true, scale: 0) == nil)
    }

    @Test func everyTurnTakesTimeSoTheGuestFeelsIt() {
        #expect(CrownScroll.turnDuration > .zero)
        #expect(CrownScroll.keyTurn(up: true) == .crown(CrownScroll.unitsPerRow, CrownScroll.keyTurnDuration))
        #expect(CrownScroll.keyTurn(up: false) == .crown(-CrownScroll.unitsPerRow, CrownScroll.keyTurnDuration))
    }

    @Test func turnsThatPileUpGoOutAsOne() {
        let events: [InputEvent] = [
            .crown(10, .milliseconds(64)),
            .crown(5, .milliseconds(64)),
            .crown(33, .milliseconds(150)),
            .button(.home),
            .crown(-4, .milliseconds(64)),
        ]
        #expect(InputCoalescer.coalesce(events) == [
            .crown(48, .milliseconds(150)),
            .button(.home),
            .crown(-4, .milliseconds(64)),
        ])
    }
}

struct FoldableMirrorTests {
    private let device = DeviceDescriptor(
        id: "DUO", name: "TetherTest-Duo", kind: .simulator, platform: .iOS, osVersion: "27.1",
        modelName: "iPhone Duo", state: .booted, backendID: "simulator")

    @Test func theSubtitleNamesTheDisplayShown() {
        #expect(device.titleSubtitle(showing: "Cover") == "iOS 27.1 · Cover")
        #expect(device.titleSubtitle(showing: "Inner") == "iOS 27.1 · Inner")
        #expect(device.titleSubtitle(showing: nil) == "iOS 27.1")
        #expect(device.titleSubtitle(showing: "") == "iOS 27.1")
    }

    @Test func thePostureControlSaysWhyItCannotChange() {
        let closed = PostureBarState(state: PostureState(posture: .closed, unsupportedReason: "No hinge control."), display: "Cover")
        #expect(!closed.isEnabled)
        #expect(closed.help == "Closed, showing the Cover display. The posture can’t be changed here: No hinge control.")
        let open = PostureBarState(state: PostureState(posture: .open), display: nil)
        #expect(open.help == "Open. The posture can’t be changed here: \(PostureBarState.defaultReason)")
        let settable = PostureBarState(state: PostureState(posture: .halfOpen, settable: [.open, .closed]), display: "Inner")
        #expect(settable.isEnabled)
        #expect(settable.help == "Partially Open, showing the Inner display. Click to fold or unfold.")
        // In the bar each pose has a button: the current one says the state, the others their name.
        #expect(settable.help(for: .halfOpen) == "Partially Open, showing the Inner display.")
        #expect(settable.help(for: .open) == "Open")
        #expect(closed.help(for: .open) == closed.help)
        let withAngle = PostureBarState(
            state: PostureState(posture: .halfOpen, settable: Set(DevicePosture.presets), hingeAngle: 130, angleSettable: true), display: "Inner")
        // Where the hinge takes any angle, every pose says how to reach it.
        #expect(withAngle.help(for: .halfOpen) == "Partially Open, 130°, showing the Inner display. Hold Option to set the hinge angle.")
        #expect(withAngle.help(for: .open) == "Open. Hold Option to set the hinge angle.")
    }

    @Test func everyPostureHasASymbolAndATitle() {
        let symbols = Set(DevicePosture.allCases.map { PostureBarState.symbol($0, foldAxis: .vertical) })
        let titles = Set(DevicePosture.allCases.map(PostureBarState.title))
        #expect(symbols.count == DevicePosture.allCases.count)
        #expect(titles.count == DevicePosture.allCases.count)
    }
}
