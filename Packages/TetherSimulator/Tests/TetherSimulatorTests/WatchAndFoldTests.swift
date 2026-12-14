import Foundation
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

    @Test func theReasonThePostureCannotBeSetIsOneSentence() {
        let reason = SimulatorSession.postureUnsupportedReason
        #expect(reason.hasSuffix("."))
        #expect(reason.contains("hinge"))
    }

    @Test func aScreenTheGuestTurnedOffIsBlackEverywhere() {
        let properties: [IOSurfacePropertyKey: any Sendable] = [
            .width: 120, .height: 200, .bytesPerElement: 4, .pixelFormat: UInt32(0x4247_5241),  // 'BGRA'
        ]
        guard let surface = IOSurface(properties: properties) else {
            Issue.record("could not make a surface")
            return
        }
        #expect(!TSBSurfaceShowsContent(surface))
        // One lit status-bar-sized strip is enough.
        surface.lock(options: [], seed: nil)
        let row = surface.baseAddress + 10 * surface.bytesPerRow
        memset(row, 0xC0, surface.bytesPerRow * 12)
        surface.unlock(options: [], seed: nil)
        #expect(TSBSurfaceShowsContent(surface))
    }

    @Test func aStandInIsAStillCopyOfThePictureWithItsTags() throws {
        let surface = try #require(IOSurface(properties: [
            .width: 120, .height: 200, .bytesPerElement: 4, .pixelFormat: UInt32(0x4247_5241),
        ]))
        let ref = unsafeBitCast(surface, to: IOSurfaceRef.self)
        IOSurfaceSetValue(ref, "IOSurfaceColorPrimaries" as CFString, "P3_D65" as CFString)
        surface.lock(options: [], seed: nil)
        memset(surface.baseAddress, 0xC0, surface.bytesPerRow * surface.height)
        surface.unlock(options: [], seed: nil)

        let copy = try #require(SimulatorDisplay.copy(of: surface))
        #expect(copy !== surface)
        #expect(copy.width == 120 && copy.height == 200 && copy.pixelFormat == surface.pixelFormat)
        #expect(TSBSurfaceShowsContent(copy))
        let tag = IOSurfaceCopyValue(unsafeBitCast(copy, to: IOSurfaceRef.self), "IOSurfaceColorPrimaries" as CFString)
        #expect(tag as? String == "P3_D65")

        // The guest blanks the screen it turns off; the copy keeps the picture.
        surface.lock(options: [], seed: nil)
        memset(surface.baseAddress, 0, surface.bytesPerRow * surface.height)
        surface.unlock(options: [], seed: nil)
        #expect(!TSBSurfaceShowsContent(surface))
        #expect(TSBSurfaceShowsContent(copy))
    }

    @Test func aScreenOpenedDuringAFoldPublishesItsFirstLitPictureWithoutANewSeed() throws {
        let surface = try #require(IOSurface(properties: [
            .width: 120, .height: 200, .bytesPerElement: 4, .pixelFormat: UInt32(0x4247_5241),
        ]))
        let info = DisplayInfo(pixelSize: CGSize(width: 120, height: 200), scale: 1)
        var state = SimulatorDisplay.State(surface: surface, seed: surface.seed, info: info)
        #expect(state.frameIfReady(surfaceChanged: false) == nil)

        surface.lock(options: [], seed: nil)
        memset(surface.baseAddress, 0xC0, surface.bytesPerRow * surface.height)
        surface.unlock(options: [], seed: nil)
        // Registration can sample the seed after the draw, before any callback is installed.
        state.seed = surface.seed
        #expect(state.frameIfReady(surfaceChanged: false)?.sequence == 0)
        #expect(state.frameIfReady(surfaceChanged: false) == nil)

        surface.lock(options: [], seed: nil)
        memset(surface.baseAddress, 0x80, surface.bytesPerRow)
        surface.unlock(options: [], seed: nil)
        #expect(state.frameIfReady(surfaceChanged: false)?.sequence == 1)
    }

    @Test func withTheHingeServiceEveryPresetAndAngleCanBeSet() {
        let state = SimulatorSession.postureState(screenName: "primary", hingeAngle: nil, canSetHinge: true)
        #expect(state.posture == .closed)
        #expect(state.hingeAngle == 0)
        #expect(state.settable == [.closed, .halfOpen, .open])
        #expect(state.angleSettable)
        #expect(state.unsupportedReason == nil)
    }

    @Test func withoutItThePostureIsReadOnlyWithTheReason() {
        let state = SimulatorSession.postureState(screenName: "primary-1", hingeAngle: nil, canSetHinge: false)
        #expect(state.posture == .open)
        #expect(state.hingeAngle == nil)
        #expect(state.settable.isEmpty)
        #expect(!state.angleSettable)
        #expect(state.unsupportedReason == SimulatorSession.postureUnsupportedReason)
    }

    @Test func theAngleSetCountsWhileTheLitScreenAgrees() {
        let partly = SimulatorSession.postureState(screenName: "primary-1", hingeAngle: 130, canSetHinge: true)
        #expect(partly.posture == .halfOpen)
        #expect(partly.hingeAngle == 130)
        // The cover is lit although the hinge was opened: the guest did not follow, so the
        // angle is not trusted.
        let disagreeing = SimulatorSession.postureState(screenName: "primary", hingeAngle: 130, canSetHinge: true)
        #expect(disagreeing.posture == .closed)
        #expect(disagreeing.hingeAngle == 0)
        let closedButInnerLit = SimulatorSession.postureState(screenName: "primary-1", hingeAngle: 0, canSetHinge: true)
        #expect(closedButInnerLit.posture == .open)
        #expect(closedButInnerLit.hingeAngle == nil)
        // Between the angles where the screen shown changes, either screen agrees.
        let ajarOnTheCover = SimulatorSession.postureState(screenName: "primary", hingeAngle: 30, canSetHinge: true)
        #expect(ajarOnTheCover.posture == .halfOpen)
        #expect(ajarOnTheCover.hingeAngle == 30)
        let ajarOnTheInner = SimulatorSession.postureState(screenName: "primary-1", hingeAngle: 30, canSetHinge: true)
        #expect(ajarOnTheInner.hingeAngle == 30)
    }

    @Test func theScreenShownChangesAtDeviceHubsAnglesAndHoldsBetweenThem() {
        #expect(DevicePosture.showsInnerDisplay(hingeAngle: 40, showingInner: false))
        #expect(!DevicePosture.showsInnerDisplay(hingeAngle: 39, showingInner: false))
        #expect(DevicePosture.showsInnerDisplay(hingeAngle: 21, showingInner: true))
        #expect(!DevicePosture.showsInnerDisplay(hingeAngle: 20, showingInner: true))
        #expect(!DevicePosture.showsInnerDisplay(hingeAngle: 0, showingInner: true))
        #expect(DevicePosture.showsInnerDisplay(hingeAngle: 180, showingInner: false))
    }

    /// The hinge sent eases to the angle asked for as Device Hub's does: critically damped,
    /// most of the way within a few tenths of a second, there within about a second, and never
    /// past it.
    @Test func theHingeSentEasesToTheAngleAskedFor() {
        var ease = SimulatorSession.HingeEase(value: 0, target: 180, velocity: 0)
        var values: [Double] = []
        for _ in 0..<90 {
            ease.step(1.0 / 60)
            values.append(ease.value)
        }
        #expect(zip(values, values.dropFirst()).allSatisfy { $0 <= $1 })
        #expect(values.allSatisfy { $0 <= 180 })
        // After 0.2 s (one smoothing time) about 60 % of the way, as SmoothDamp goes.
        #expect(abs(values[11] - 180 * 0.594) < 6)
        #expect(ease.isSettled)
        #expect(ease.value == 180)
    }
}

/// What Tether sends to set the hinge: Xcode's own vendor-defined report.
struct HingeReportTests {
    @Test(arguments: [0.0, 90.0, 130.0, 180.0])
    func theReportNamesTheHingeSliderAndTheAngle(degrees: Double) throws {
        let summary = TSBHingeMessageSummary(degrees)
        #expect(summary["messageType"] as? String == "IndigoVendorDefinedEvent")
        #expect(summary["featureIdentifier"] as? String == "com.apple.coredevice.feature.remote.hid.vendordefined")
        #expect((summary["usagePage"] as? NSNumber)?.intValue == 0xFF61)
        #expect((summary["usage"] as? NSNumber)?.intValue == 0x5B)
        #expect((summary["version"] as? NSNumber)?.intValue == 0)
        let report = try #require(summary["report"] as? [String: Any])
        #expect(report["provider"] as? String == "com.apple.Virtualization.VirtualMachines")
        #expect(report["source"] as? String == "hinge-slider-control")
        #expect(report["type"] as? String == "range")
        #expect((report["value"] as? NSNumber)?.doubleValue == degrees)
    }

    @Test func anglesOutsideTheHingesTravelAreClamped() {
        let high = TSBHingeMessageSummary(400)["report"] as? [String: Any]
        let low = TSBHingeMessageSummary(-20)["report"] as? [String: Any]
        #expect((high?["value"] as? NSNumber)?.doubleValue == 180)
        #expect((low?["value"] as? NSNumber)?.doubleValue == 0)
    }

    @Test(arguments: [
        (DeviceOrientation.portrait, "portrait"),
        (DeviceOrientation.portraitUpsideDown, "pud"),
        (DeviceOrientation.landscapeLeft, "landscape-left"),
        (DeviceOrientation.landscapeRight, "landscape-right"),
    ])
    func orientationPickerReportMatchesDeviceHubV68Format(orientation: DeviceOrientation, expectedValue: String) throws {
        let value = SimulatorOrientation.pickerValue(for: orientation)
        #expect(value == expectedValue)
        let summary = TSBOrientationPickerMessageSummary(value)
        #expect(summary["messageType"] as? String == "IndigoVendorDefinedEvent")
        #expect(summary["featureIdentifier"] as? String == "com.apple.coredevice.feature.remote.hid.vendordefined")
        #expect((summary["usagePage"] as? NSNumber)?.intValue == 0xFF61)
        #expect((summary["usage"] as? NSNumber)?.intValue == 0x5B)
        #expect((summary["version"] as? NSNumber)?.intValue == 0)
        let report = try #require(summary["report"] as? [String: Any])
        #expect(report["provider"] as? String == "com.apple.Virtualization.VirtualMachines")
        #expect(report["source"] as? String == "orientation-picker-control")
        #expect(report["type"] as? String == "enum")
        #expect(report["value"] as? String == expectedValue)
    }

    @Test func requestsTurnIntoXcodesPresetAngles() {
        #expect(FoldRequest.posture(.closed).angle == 0)
        #expect(FoldRequest.posture(.halfOpen).angle == 130)
        #expect(FoldRequest.posture(.open).angle == 180)
        #expect(FoldRequest.posture(.unknown).angle == nil)
        #expect(FoldRequest.hingeAngle(200).angle == 180)
        #expect(DevicePosture(hingeAngle: 3) == .closed)
        #expect(DevicePosture(hingeAngle: 90) == .halfOpen)
        #expect(DevicePosture(hingeAngle: 176) == .open)
    }

    @Test func theInnerScreensPictureIsAQuarterTurnFromItsPanel() {
        #expect(SimulatorSession.screenTurn(screenName: SimulatorSession.coverScreenName) == .portrait)
        #expect(SimulatorSession.screenTurn(screenName: SimulatorSession.innerScreenName) == .landscapeRight)
        #expect(SimulatorSession.screenTurn(screenName: nil) == .portrait)
        // Touches follow the screen: the cover is the main touchscreen, the inner one goes by ID.
        #expect(SimulatorSession.touchScreenID(screenName: SimulatorSession.coverScreenName, screenID: 1) == 0)
        #expect(SimulatorSession.touchScreenID(screenName: SimulatorSession.innerScreenName, screenID: 3) == 3)
    }

    @Test func foldingClosedNormalizesUpsideDownToPortrait() {
        #expect(SimulatorSession.heldOrientationAfterFold(toScreen: SimulatorSession.coverScreenName, from: .portraitUpsideDown) == .portrait)
        #expect(SimulatorSession.heldOrientationAfterFold(toScreen: SimulatorSession.coverScreenName, from: .portrait) == .portrait)
        #expect(SimulatorSession.heldOrientationAfterFold(toScreen: SimulatorSession.coverScreenName, from: .landscapeLeft) == .landscapeLeft)
        #expect(SimulatorSession.heldOrientationAfterFold(toScreen: SimulatorSession.coverScreenName, from: .landscapeRight) == .landscapeRight)
        #expect(SimulatorSession.heldOrientationAfterFold(toScreen: SimulatorSession.innerScreenName, from: .portraitUpsideDown) == .portraitUpsideDown)
    }

    @Test func aTreeLaidOutForTheTurnedPictureReachesPastThePanel() {
        let panel = CGSize(width: 669, height: 951)
        let upright = UIElement(role: "Application", frame: CGRect(origin: .zero, size: panel), children: [
            UIElement(role: "Group", frame: CGRect(x: 0, y: 0, width: 951, height: 669))
        ])
        let native = UIElement(role: "Application", frame: CGRect(origin: .zero, size: panel), children: [
            UIElement(role: "Button", frame: CGRect(x: 52, y: 417, width: 87, height: 68))
        ])
        #expect(SimulatorOrientation.reaches(upright, beyond: panel))
        #expect(!SimulatorOrientation.reaches(native, beyond: panel))
    }
}
