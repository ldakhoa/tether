import CoreGraphics
import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting

/// A booted simulator with the camera: it records every source and launch, and lists two Mac
/// cameras.
final class CameraFakeSession: CameraFeedSession {
    enum Call: Hashable, Sendable {
        case source(CameraFeedSource?)
        case launch(bundleID: String, options: AppLaunchOptions)
    }

    let device: DeviceDescriptor
    let cameraFeedUnsupportedReason: String?
    var capabilities: DeviceCapabilities { [] }
    private let state = Mutex<(calls: [Call], status: CameraFeedStatus)>(([], CameraFeedStatus()))

    init(device: DeviceDescriptor, unsupportedReason: String? = nil) {
        self.device = device
        self.cameraFeedUnsupportedReason = unsupportedReason
    }

    var calls: [Call] { state.withLock { $0.calls } }
    var cameraFeedStatus: CameraFeedStatus { state.withLock { $0.status } }

    func setCameraFeedSource(_ source: CameraFeedSource?) async throws {
        state.withLock {
            $0.calls.append(.source(source))
            $0.status = CameraFeedStatus(source: source, width: 1440, height: 1920)
        }
    }

    func launchAppWithCamera(bundleID: String, options: AppLaunchOptions) async throws -> Int32? {
        state.withLock { $0.calls.append(.launch(bundleID: bundleID, options: options)) }
        return 77
    }

    func cameraFeedPreview() -> CGImage? { nil }

    func macCameras() async -> [MacCamera] {
        [MacCamera(id: "0x1", name: "Built-in Camera"), MacCamera(id: "0x2", name: "Studio Display Camera")]
    }
}

/// The fake backend, with the booted iPhone replaced by a `CameraFakeSession`.
final class CameraBackend: DeviceBackend {
    let inner: FakeBackend
    let session: CameraFakeSession

    init(_ inner: FakeBackend, unsupportedReason: String? = nil) {
        self.inner = inner
        session = CameraFakeSession(device: FakeBackend.sampleDevices(backendID: inner.id)[0], unsupportedReason: unsupportedReason)
    }

    var id: String { inner.id }
    var displayName: String { inner.displayName }
    func devices() async throws -> [DeviceDescriptor] { try await inner.devices() }
    func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { inner.deviceChanges() }
    func openSession(for id: DeviceID) async throws -> any DeviceSession {
        id == session.device.id ? session : try await inner.openSession(for: id)
    }
}

/// `set_camera_feed` through the real server and the `FfiSessionHost` bridge.
@Suite("Camera tool")
struct CameraToolTests {
    struct Setup {
        var fixture: Fixture
        var session: CameraFakeSession
    }

    func setup(approvals: [ScriptedApprovals.Answer] = [.decide(.allowOnce)], unsupportedReason: String? = nil) -> Setup {
        let holder = Mutex<CameraBackend?>(nil)
        let fixture = Fixture(
            approvals: approvals,
            registryBackends: { fake in
                let backend = CameraBackend(fake, unsupportedReason: unsupportedReason)
                holder.withLock { $0 = backend }
                return [backend]
            })
        return Setup(fixture: fixture, session: holder.withLock { $0 }!.session)
    }

    /// An image file that exists; the fake does not read it.
    private func imageFile() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appending(path: "camera-tool-\(UUID().uuidString.prefix(6)).png")
        try Data("not a picture".utf8).write(to: url)
        return url
    }

    @Test func anImageIsShownAndTheAppLaunchedWithTheCamera() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        let image = try imageFile()
        defer { try? FileManager.default.removeItem(at: image) }

        let result = try await client.call(
            "set_camera_feed", ["source": "image", "path": .string(image.path), "bundle_id": "com.example.Notes"])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("shows \(image.lastPathComponent), 1440×1920 portrait"), "\(result.text)")
        #expect(result.text.contains("Launched com.example.Notes (process 77) with the camera."), "\(result.text)")
        #expect(
            setup.session.calls == [
                .source(.image(image)),
                .launch(bundleID: "com.example.Notes", options: AppLaunchOptions(terminateRunning: true)),
            ])
        #expect(setup.fixture.approvals.requests.isEmpty)

        let off = try await client.call("set_camera_feed", ["source": "off"])
        #expect(!off.isError, "\(off.text)")
        #expect(setup.session.calls.last == .source(nil))
    }

    @Test func aMacCameraIsFoundByNameAfterAsking() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        let result = try await client.call("set_camera_feed", ["source": "mac_camera", "mac_camera": "studio display"])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("shows Studio Display Camera"), "\(result.text)")
        #expect(setup.session.calls == [.source(.macCamera(id: "0x2"))])
        #expect(setup.fixture.approvals.requests.count == 1)
    }

    @Test func anUnknownMacCameraNamesTheOnesThereAre() async throws {
        let setup = setup()
        let client = try await setup.fixture.started()
        defer { client.close() }
        let result = try await client.call("set_camera_feed", ["source": "mac_camera", "mac_camera": "Webcam 9000"])
        #expect(result.isError)
        #expect(
            result.text == "This Mac has no camera named Webcam 9000; its cameras are Built-in Camera, Studio Display Camera.",
            "\(result.text)")
        #expect(setup.session.calls.isEmpty)
    }

    @Test func aDeviceWithoutTheCameraSaysWhy() async throws {
        let reason = "Tether’s simulator camera library is missing from this build."
        let setup = setup(unsupportedReason: reason)
        let client = try await setup.fixture.started()
        defer { client.close() }
        for result in [
            try await client.call("set_camera_feed", ["source": "off"]),
            try await client.call("get_camera_feed", [:]),
        ] {
            #expect(result.isError)
            #expect(result.text.contains(reason), "\(result.text)")
        }
        #expect(setup.session.calls.isEmpty)
    }
}
