import CoreGraphics
import Foundation
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting

/// The watch controls and a foldable's posture through the real server, with the Swift
/// `FakeSession` behind the `FfiSessionHost` adapter.
@Suite("Watch and foldable tools")
struct WatchAndFoldToolTests {
    private static let watch = DeviceDescriptor(
        id: "FAKE-WATCH", name: "Fake Watch", kind: .simulator, platform: .watchOS, osVersion: "10.2",
        modelName: "Apple Watch Ultra 2 (49mm)", modelIdentifier: "Watch7,5", state: .booted, backendID: "fake"
    )

    private func watchSession(_ fixture: Fixture) async throws -> FakeSession {
        _ = try await fixture.registry.session(for: "FAKE-WATCH")
        return try #require(fixture.backend.fakeSession(for: "FAKE-WATCH"))
    }

    @Test func watchButtonsAndTheCrownReachTheDevice() async throws {
        let fixture = Fixture()
        fixture.backend.setDevices(FakeBackend.sampleDevices() + [Self.watch])
        let client = try await fixture.started()
        defer { client.close() }

        let names = try await client.request("tools/list")["tools"]?.array.compactMap { $0["name"]?.string } ?? []
        #expect(names.contains("rotate_crown"))

        let side = try await client.call("press_button", ["device": "FAKE-WATCH", "button": "side", "hold_ms": 2000])
        #expect(side.text == "Held the side button for 2000 ms.", "\(side.text)")
        let action = try await client.call("press_button", ["device": "FAKE-WATCH", "button": "action"])
        #expect(action.text == "Pressed the action button.", "\(action.text)")
        let crown = try await client.call("rotate_crown", ["device": "FAKE-WATCH", "amount": 100])
        #expect(crown.text == "Turned the Digital Crown by 100 over 300 ms.", "\(crown.text)")

        let events = try await watchSession(fixture).events
        #expect(events == [.heldButton(.side, .milliseconds(2000)), .button(.action), .crown(100, .milliseconds(300))])
    }

    @Test func aPhoneHasNoCrown() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }

        let names = try await client.request("tools/list")["tools"]?.array.compactMap { $0["name"]?.string } ?? []
        #expect(!names.contains("rotate_crown"))
        let result = try await client.call("rotate_crown", ["amount": 10])
        #expect(result.isError)
        #expect(result.text == "This device has no Digital Crown.", "\(result.text)")
    }

    @Test func aFoldableReportsItsPostureAndDisplay() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let phone = try await fixture.phone()
        let cover = ActiveDisplay(id: 1, name: "Cover", info: DisplayInfo(pixelSize: CGSize(width: 1398, height: 2034), scale: 3))
        phone.makeFoldable(PostureState(posture: .closed, settable: [], unsupportedReason: "Posture is read-only here"), display: cover)

        let result = try await client.call("get_device_settings")
        #expect(result.text.contains("\nposture: closed (cannot be changed: Posture is read-only here.)"), "\(result.text)")
        #expect(result.text.contains("\ndisplay: Cover (screen 1), 466x678 points at 3x"), "\(result.text)")
    }

    @Test func anAgentFoldsAFoldableThroughTheSettingsTool() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let phone = try await fixture.phone()
        let cover = ActiveDisplay(id: 1, name: "Cover", info: DisplayInfo(pixelSize: CGSize(width: 1398, height: 2034), scale: 3))
        phone.makeFoldable(
            PostureState(posture: .closed, settable: [.closed, .halfOpen, .open], hingeAngle: 0, angleSettable: true),
            display: cover
        )

        let settings = try await client.call("get_device_settings")
        #expect(settings.text.contains("\nhinge_angle: 0° (0 closed to 180 flat; can be set)"), "\(settings.text)")

        let open = try await client.call("set_device_setting", ["setting": "posture", "value": "open"])
        #expect(!open.isError, "\(open.text)")
        #expect(open.text.contains("posture: open"), "\(open.text)")
        #expect(open.text.contains("hinge_angle: 180°"), "\(open.text)")
        let angle = try await client.call("set_device_setting", ["setting": "hinge_angle", "value": 90])
        #expect(angle.text.contains("posture: half_open"), "\(angle.text)")

        let events = phone.events.filter { if case .fold = $0 { true } else { false } }
        #expect(events == [.fold(.posture(.open)), .fold(.hingeAngle(90))])
    }

    @Test func aReadOnlyFoldableRefusesWithItsReason() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let phone = try await fixture.phone()
        let cover = ActiveDisplay(id: 1, name: "Cover", info: DisplayInfo(pixelSize: CGSize(width: 1398, height: 2034), scale: 3))
        phone.makeFoldable(PostureState(posture: .closed, unsupportedReason: "No hinge control here"), display: cover)

        let result = try await client.call("set_device_setting", ["setting": "posture", "value": "open"])
        #expect(result.isError)
        #expect(result.text.hasSuffix("cannot set posture to open: No hinge control here."), "\(result.text)")
        #expect(!phone.events.contains { if case .fold = $0 { true } else { false } })
    }
}
