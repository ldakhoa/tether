import CoreImage
import Foundation
import Testing
import TetherCore

@testable import TetherSimulator

/// Builds the camera fixture app and the camera library once for the whole run.
private actor CameraLiveFixtures {
    static let shared = CameraLiveFixtures()

    private var built: (app: URL, folder: URL)?

    func build() async throws -> (app: URL, folder: URL) {
        if let built { return built }
        let folder = FileManager.default.temporaryDirectory.appending(path: "tether-camera-live-\(UUID().uuidString.prefix(8))", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let app = try await CameraFixtureApp.build(in: folder)
        if SimulatorCameraLibrary.locate() == nil {
            // Not given one: build it from this checkout, as the app's build does.
            let root = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../../..").standardizedFileURL
            let script = root.appending(path: "Scripts/build-sim-camera.sh")
            let made = try await Subprocess.run(URL(filePath: "/bin/bash"), arguments: [script.path], timeout: .seconds(300))
            guard made.succeeded else { throw DeviceError.operationFailed("Building the camera library failed: \(made.failureMessage)") }
            let library = root.appending(path: "Packages/TetherSimulator/SimCamera/build/\(SimulatorCameraLibrary.fileName)")
            setenv(SimulatorCameraLibrary.pathVariable, library.path, 1)
        }
        let result = (app, folder)
        built = result
        return result
    }
}

/// Writes a PNG of one colour, larger than the frame and landscape, so it is scaled and cut.
private func colorImage(_ color: CIColor, named name: String, in folder: URL) throws -> URL {
    let url = folder.appending(path: name)
    let image = CIImage(color: color).cropped(to: CGRect(x: 0, y: 0, width: 640, height: 480))
    try CIContext().writePNGRepresentation(of: image, to: url, format: .RGBA8, colorSpace: CGColorSpace(name: CGColorSpace.sRGB)!)
    return url
}

/// Runs against the booted simulator in `TETHER_SIM_UDID`: installs the camera fixture, runs it
/// without and with the camera, and removes it again.
///
/// Set `TETHER_CAMERA_SCREENSHOT` to a path to keep a screenshot of the fixture showing the
/// injected image.
@Suite(
    .serialized,
    .enabled(if: LiveSimulator.enabled && LiveSimulator.udid != nil, "set TETHER_SIM_TESTS=1 and TETHER_SIM_UDID to a booted simulator"))
struct CameraLiveTests {
    private let bundleID = CameraFixtureApp.bundleID

    /// Reads what the fixture launched with `token` reports, until `accept` likes it.
    private func state(_ session: SimulatorSession, token: String, seconds: Double = 30, until accept: (CameraFixtureApp.State) -> Bool) async throws -> CameraFixtureApp.State {
        let documents = try await documents(session)
        let file = documents.appending(path: CameraFixtureApp.stateFileName(token: token))
        let deadline = Date().addingTimeInterval(seconds)
        var last: CameraFixtureApp.State?
        while Date() < deadline {
            if let data = try? Data(contentsOf: file), let state = try? JSONDecoder().decode(CameraFixtureApp.State.self, from: data) {
                last = state
                if accept(state) { return state }
            }
            try await Task.sleep(for: .milliseconds(300))
        }
        throw DeviceError.timedOut("the fixture to report what the test waits for; last report: \(last.map { "\($0)" } ?? "none")")
    }

    private func documents(_ session: SimulatorSession) async throws -> URL {
        let container = try await Subprocess.run(
            URL(filePath: "/usr/bin/xcrun"), arguments: ["simctl", "get_app_container", session.device.id.rawValue, bundleID, "data"])
        guard container.succeeded else { throw DeviceError.operationFailed("No container: \(container.failureMessage)") }
        return URL(filePath: container.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)).appending(path: "Documents")
    }

    /// Asks the fixture for photo `number` and returns its report.
    private func photo(_ session: SimulatorSession, number: Int) async throws -> CameraFixtureApp.Photo {
        let documents = try await documents(session)
        try Data().write(to: documents.appending(path: "capture-\(number).request"))
        let file = documents.appending(path: "photo-\(number).json")
        let deadline = Date().addingTimeInterval(20)
        while Date() < deadline {
            if let data = try? Data(contentsOf: file), let photo = try? JSONDecoder().decode(CameraFixtureApp.Photo.self, from: data) { return photo }
            try await Task.sleep(for: .milliseconds(300))
        }
        throw DeviceError.timedOut("the fixture to take photo \(number)")
    }

    private func launch(_ session: SimulatorSession, camera: Bool, _ label: String) async throws -> String {
        let token = "\(label)-\(UUID().uuidString.prefix(6).lowercased())"
        let options = AppLaunchOptions(arguments: ["--token", token], terminateRunning: true)
        if camera {
            try await session.launchAppWithCamera(bundleID: bundleID, options: options)
        } else {
            try await session.launchApp(bundleID: bundleID, options: options)
        }
        return token
    }

    @Test func anAppLaunchedWithTheCameraSeesTheFeedAndOneWithoutSeesNoCamera() async throws {
        let built = try await CameraLiveFixtures.shared.build()
        let session = try await SimulatorBackend().openSimulatorSession(for: DeviceID(try #require(LiveSimulator.udid)))
        func cleanUp() async {
            try? await session.setCameraFeedSource(nil)
            try? await session.terminateApp(bundleID: bundleID)
            try? await session.uninstallApp(bundleID: bundleID)
        }
        await cleanUp()
        defer { try? FileManager.default.removeItem(at: built.folder) }
        do {
            #expect(session.cameraFeedUnsupportedReason == nil)
            try await session.installApp(at: built.app)

            // Without the camera the app behaves as on any simulator: no camera at all.
            let plainToken = try await launch(session, camera: false, "plain")
            let plain = try await state(session, token: plainToken) { _ in true }
            #expect(!plain.cameraFound)
            #expect(plain.discovered == 0)
            #expect(plain.frameCount == 0)

            // An image of a known colour: frames of that colour, portrait, at the phone's size.
            let red = try colorImage(CIColor(red: 1, green: 0, blue: 0), named: "red.png", in: built.folder)
            try await session.setCameraFeedSource(.image(red))
            let token = try await launch(session, camera: true, "image")
            let seeingRed = try await state(session, token: token) { $0.frameCount > 10 && $0.red > 200 }
            #expect(seeingRed.cameraFound)
            #expect(seeingRed.discovered == 2)
            #expect(seeingRed.authorization == 3)
            #expect(seeingRed.running)
            #expect(seeingRed.problem == nil)
            #expect((seeingRed.width, seeingRed.height) == (1080, 1920))
            #expect(seeingRed.green < 40 && seeingRed.blue < 40)

            // Another image while the app runs: the frames change without a relaunch.
            let blue = try colorImage(CIColor(red: 0, green: 0, blue: 1), named: "blue.png", in: built.folder)
            try await session.setCameraFeedSource(.image(blue))
            let seeingBlue = try await state(session, token: token) { $0.blue > 200 && $0.red < 40 }
            #expect(seeingBlue.green < 40)
            #expect(session.cameraFeedStatus.source == .image(blue))
            #expect(session.cameraFeedPreview() != nil)

            // A photo is the image too.
            let photo = try await photo(session, number: 1)
            #expect((photo.width, photo.height) == (1080, 1920))
            #expect(photo.blue > 200 && photo.red < 40 && photo.green < 40)
            #expect(photo.bytes > 1000)

            if let path = ProcessInfo.processInfo.environment["TETHER_CAMERA_SCREENSHOT"], !path.isEmpty {
                let shot = try await Subprocess.run(
                    URL(filePath: "/usr/bin/xcrun"), arguments: ["simctl", "io", session.device.id.rawValue, "screenshot", path])
                #expect(shot.succeeded, "\(shot.failureMessage)")
            }

            // A video: frames keep changing (it fades from black to white and starts again).
            let video = built.folder.appending(path: "ramp.mov")
            try await writeTestVideo(to: video, width: 160, height: 120, count: 45)
            try await session.setCameraFeedSource(.video(video))
            var levels: [Double] = []
            let deadline = Date().addingTimeInterval(15)
            while Date() < deadline, (levels.max() ?? 0) - (levels.min() ?? 0) < 120 || levels.count < 8 {
                let now = try await state(session, token: token) { _ in true }
                levels.append(now.green)
                try await Task.sleep(for: .milliseconds(250))
            }
            #expect((levels.max() ?? 0) - (levels.min() ?? 0) >= 120, "levels seen: \(levels)")

            // Off: the app sees black.
            try await session.setCameraFeedSource(nil)
            let dark = try await state(session, token: token) { $0.red < 10 && $0.green < 10 && $0.blue < 10 }
            #expect(dark.running)
        } catch {
            await cleanUp()
            await session.invalidate()
            throw error
        }
        await cleanUp()
        await session.invalidate()
    }
}
