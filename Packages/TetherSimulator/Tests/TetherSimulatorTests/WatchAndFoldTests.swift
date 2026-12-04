import Testing
import TetherCore
import TetherSimulatorBridge

@testable import TetherSimulator

/// The pure pieces behind the watch controls and the foldable display choice.
struct CrownTurnTests {
    @Test func aTurnIsCutIntoStepsSixteenMillisecondsApart() throws {
        let turn = try #require(CrownTurn(amount: 100, duration: .milliseconds(300)))
        #expect(turn.steps == 18)
        #expect(abs(turn.step - 100.0 / 18) < 1e-9)
        #expect(turn.interval == .milliseconds(300) / 17)
    }

    @Test func noStepIsSmallerThanOneUnit() throws {
        let turn = try #require(CrownTurn(amount: -5, duration: .milliseconds(300)))
        #expect(turn.steps == 5)
        #expect(turn.step == -1)
    }

    @Test func aTurnWithoutTimeIsOneStep() throws {
        let turn = try #require(CrownTurn(amount: 30, duration: .zero))
        #expect(turn == CrownTurn(amount: 30, duration: .milliseconds(10)))
        #expect(turn.steps == 1)
        #expect(turn.step == 30)
        #expect(turn.interval == .zero)
    }

    @Test func nothingToTurn() {
        #expect(CrownTurn(amount: 0, duration: .milliseconds(300)) == nil)
        #expect(CrownTurn(amount: .nan, duration: .milliseconds(300)) == nil)
        #expect(CrownTurn(amount: .infinity, duration: .milliseconds(300)) == nil)
    }
}

struct WatchButtonTests {
    @Test func aWatchHasTheCrownSideAndActionButtonsButNoVolume() {
        let buttons = SimulatorSession.buttons(for: .watchOS)
        #expect(buttons == [.home, .lock, .siri, .appSwitcher, .side, .action])
        #expect(SimulatorSession.platformsWithButtons.contains(.watchOS))
        #expect(!SimulatorSession.buttons(for: .iOS).contains(.side))
        #expect(!SimulatorSession.buttons(for: .iOS).contains(.action))
    }

    @Test(arguments: [
        ("Apple Watch Ultra 2 (49mm)", DevicePlatform.watchOS, true),
        ("Apple Watch Series 9 (45mm)", .watchOS, false),
        ("Apple Watch SE (44mm) (2nd generation)", .watchOS, false),
        ("iPhone Ultra", .iOS, false),
    ])
    func onlyAnUltraHasTheActionButton(model: String, platform: DevicePlatform, expected: Bool) {
        let device = DeviceDescriptor(
            id: "W", name: "TetherTest-Watch", kind: .simulator, platform: platform, osVersion: "10.2", modelName: model,
            state: .booted, backendID: "simulator")
        #expect(SimulatorSession.hasActionButton(device) == expected)
    }

    @Test func theCapabilityBitsFollowLocation() {
        #expect(DeviceCapabilities.location.rawValue == 1 << 14)
        #expect(DeviceCapabilities.foldable.rawValue == 1 << 15)
        #expect(DeviceCapabilities.digitalCrown.rawValue == 1 << 16)
        #expect(DeviceCapabilities.actionButton.rawValue == 1 << 17)
    }
}

struct FoldableDisplayTests {
    @Test func theLitScreenWinsWhicheverItIs() {
        // Closed: the cover (1, "primary") is lit and the inner (3) is dark.
        #expect(TSBScreenRank(1, true, true) < TSBScreenRank(3, false, false))
        // Open: the inner display is lit.
        #expect(TSBScreenRank(3, false, true) < TSBScreenRank(1, true, false))
        // Both lit for a moment mid-fold: the lower ID.
        #expect(TSBScreenRank(1, true, true) < TSBScreenRank(3, false, true))
        // Neither lit: "primary".
        #expect(TSBScreenRank(1, true, false) < TSBScreenRank(3, false, false))
    }

    @Test func theScreenNameSaysThePostureAndTheDisplayName() {
        #expect(SimulatorSession.posture(screenName: "primary") == .closed)
        #expect(SimulatorSession.posture(screenName: "primary-1") == .open)
        #expect(SimulatorSession.posture(screenName: nil) == .unknown)
        #expect(SimulatorSession.displayName(screenName: "primary", screenID: 1) == "Cover")
        #expect(SimulatorSession.displayName(screenName: "primary-1", screenID: 3) == "Inner")
        #expect(SimulatorSession.displayName(screenName: "tv", screenID: 2) == "Display 2")
    }

    @Test func theReasonPostureIsReadOnlyIsOneSentence() {
        let reason = SimulatorSession.postureUnsupportedReason
        #expect(reason.hasSuffix("."))
        #expect(reason.contains("fold or unfold"))
    }
}
