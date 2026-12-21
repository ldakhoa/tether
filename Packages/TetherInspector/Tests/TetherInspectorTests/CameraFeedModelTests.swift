import Foundation
import Observation
import Testing
import TetherCore
import TetherCoreTesting

@testable import TetherInspector
@testable import TetherInspectorTesting

@MainActor
@Suite("Camera feed model")
struct CameraFeedModelTests {
    private let app = AppInfo(bundleID: "com.example.Notes", name: "Notes")

    private func make(unsupportedReason: String? = nil, cameras: [MacCamera]? = nil) -> (CameraFeedModel, FakeCameraFeedSession) {
        let base = makeFakeSession()
        let session = cameras.map { FakeCameraFeedSession(base: base, unsupportedReason: unsupportedReason, cameras: $0) }
            ?? FakeCameraFeedSession(base: base, unsupportedReason: unsupportedReason)
        let model = CameraFeedModel(session: session)
        model.now = { Date(timeIntervalSince1970: 0) }
        return (model, session)
    }

    @Test func anImageIsShownAndCanBeTurnedOff() async throws {
        let (model, session) = make()
        #expect(model.choice == .off)
        #expect(model.sourceTitle == "Off")
        #expect(model.preview == nil)

        let red = URL(filePath: "/tmp/red.PNG")
        await model.useFile(red)
        #expect(model.choice == .image)
        #expect(model.sourceTitle == "red.PNG")
        #expect(model.status.width == 1080 && model.status.height == 1920)
        #expect(model.preview != nil)
        #expect(model.problemText == nil)

        let clip = URL(filePath: "/tmp/clip.mov")
        await model.useFile(clip)
        #expect(model.choice == .video)

        await model.turnOff()
        #expect(model.choice == .off)
        #expect(model.preview == nil)
        #expect(session.calls == [.setSource(.image(red)), .setSource(.video(clip)), .setSource(nil)])
    }

    @Test func placeholderFramesAndPreviewMirroringFollowTheSession() async {
        let (model, session) = make()
        await model.usePlaceholder()
        #expect(model.choice == .placeholder)
        #expect(model.preview != nil)
        for mode in CameraMirrorMode.allCases {
            await model.setMirrorMode(mode)
            #expect(model.status.mirrorMode == mode)
        }
        await model.turnOff()
        #expect(model.choice == .off)
        #expect(model.preview == nil)
        #expect(session.calls == [.setPlaceholder, .setMirrorMode(.auto), .setMirrorMode(.on), .setMirrorMode(.off), .setSource(nil)])
    }

    @Test func aFileThatIsNeitherIsRefusedWithoutTouchingTheDevice() async {
        let (model, session) = make()
        await model.useFile(URL(filePath: "/tmp/notes.txt"))
        #expect(model.problemText == "Tether can’t show notes.txt: choose an image or a video.")
        #expect(session.calls.isEmpty)
    }

    @Test func aMacCameraDefaultsToTheFirstAndCanBeSwitched() async {
        let (model, session) = make()
        await model.useMacCamera()
        #expect(model.choice == .macCamera)
        #expect(model.macCameraID == "built-in")
        #expect(model.sourceTitle == "Built-in Camera")

        await model.useMacCamera(id: "desk")
        #expect(model.sourceTitle == "Desk Camera")
        #expect(session.calls == [.setSource(.macCamera(id: "built-in")), .setSource(.macCamera(id: "desk"))])
    }

    @Test func aMacWithoutCamerasSaysSo() async {
        let (model, session) = make(cameras: [])
        await model.useMacCamera()
        #expect(model.problemText == "This Mac has no camera Tether can use.")
        #expect(session.calls.isEmpty)
    }

    @Test func aFailedChangeKeepsTheSourceAndShowsWhy() async {
        let (model, session) = make()
        await model.useFile(URL(filePath: "/tmp/red.png"))
        session.failSettingSource("The video has no picture.")
        await model.useFile(URL(filePath: "/tmp/empty.mov"))
        #expect(model.choice == .image)
        #expect(model.problemText == "The video has no picture.")

        // A source that stops on its own reports why through the status.
        session.failSettingSource(nil)
        await model.useFile(URL(filePath: "/tmp/red.png"))
        #expect(model.problemText == nil)
        session.reportProblem("The camera was disconnected.")
        model.refresh()
        #expect(model.problemText == "The camera was disconnected.")
    }

    @Test func launchingQuitsTheAppAndStartsItWithTheCamera() async {
        let (model, session) = make()
        await model.launch(app)
        #expect(session.calls == [.launch(bundleID: "com.example.Notes", options: AppLaunchOptions(terminateRunning: true))])
        guard case .succeeded(let message) = model.launchStatus else {
            Issue.record("expected a confirmation, got \(String(describing: model.launchStatus))")
            return
        }
        #expect(message.hasPrefix("Launched Notes with the camera · "))

        session.failLaunching("Notes is not installed.")
        await model.launch(app)
        #expect(model.launchStatus == .failed("Notes is not installed."))
        model.dismissLaunchStatus()
        #expect(model.launchStatus == nil)
    }

    @Test func physicalDevicesAndOtherSimulatorsSayWhyNot() async {
        let physical = FakeSession(device: FakeBackend.sampleDevices()[2])
        #expect(CameraFeedModel(session: physical).unsupportedReason == "The camera can be fed on simulators only.")

        let plain = CameraFeedModel(session: makeFakeSession())
        #expect(plain.unsupportedReason?.hasPrefix("Tether can’t give") == true)

        let (watch, session) = make(unsupportedReason: "The simulator camera works on iPhone and iPad simulators only.")
        #expect(watch.unsupportedReason == "The simulator camera works on iPhone and iPad simulators only.")
        await watch.launch(app)
        #expect(session.calls.isEmpty)
    }

    @Test(.timeLimit(.minutes(1)))
    func watchingListsTheCamerasAndFollowsTheSession() async throws {
        let (model, session) = make()
        // Observe the model itself. On a busy main actor a polling deadline can pass
        // before the watch task gets its first turn.
        async let _: Void = model.watch(every: .milliseconds(10))
        let cameras = Observations { model.cameras.map(\.id) }
        let ids = await cameras.first { @Sendable in !$0.isEmpty }
        #expect(ids == ["built-in", "desk"])
        #expect(model.choice == .off)

        // A change made elsewhere, e.g. by an agent, shows up in the card.
        try await session.setCameraFeedSource(.video(URL(filePath: "/tmp/clip.mp4")))
        let choices = Observations { model.choice }
        let choice = await choices.first { @Sendable in $0 != .off }
        #expect(choice == .video)
        #expect(model.sourceTitle == "clip.mp4")
    }
}
