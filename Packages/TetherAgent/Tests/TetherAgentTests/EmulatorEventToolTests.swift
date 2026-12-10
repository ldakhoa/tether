import Foundation
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting

/// incoming_call, incoming_sms and the fingerprint touch through the core and its Swift bridge to
/// the device.
@Suite struct EmulatorEventToolTests {
    @Test func aCallAndAMessageReachTheEmulatorsSession() async throws {
        let emulator = DeviceDescriptor(
            id: "Test_Pixel", name: "Test Pixel", kind: .emulator, platform: .android, osVersion: "16",
            modelName: "Pixel 9", state: .booted, backendID: "android")
        let android = FakeBackend(id: "android", displayName: "Android", devices: [emulator])
        let fixture = Fixture(registryBackends: { [$0, android] })
        let client = try await fixture.started()
        defer { client.close() }

        let calls: [(String, JSON)] = [
            ("incoming_call", ["device": "Test Pixel", "action": "ring", "number": "5550100"]),
            ("incoming_call", ["device": "Test Pixel", "action": "end", "number": "5550100"]),
            ("incoming_sms", ["device": "Test Pixel", "number": "+15550100", "text": "Code 123456\nBye 😀"]),
            ("system_action", ["device": "Test Pixel", "action": "touch_fingerprint", "finger": 3]),
        ]
        for (tool, arguments) in calls {
            let result = try await client.call(tool, arguments)
            #expect(!result.isError, "\(result.text)")
        }
        let session = try #require(android.fakeSession(for: "Test_Pixel"))
        #expect(session.events.filter {
            if case .emulatorEvent = $0 { true } else { false }
        } == [
            .emulatorEvent(.incomingCall(number: "5550100")),
            .emulatorEvent(.endCall(number: "5550100")),
            .emulatorEvent(.incomingSMS(number: "+15550100", text: "Code 123456\nBye 😀")),
            .emulatorEvent(.fingerprintTouch(finger: 3)),
        ])
        #expect(fixture.approvals.requests.isEmpty)

        let simulator = try await client.call(
            "incoming_call", ["device": "FAKE-IPHONE", "action": "ring", "number": "5550100"])
        #expect(simulator.isError)
        #expect(simulator.text.contains("only an Android emulator"), "\(simulator.text)")
    }
}
