import Foundation
import Testing
import TetherCore
import TetherCoreTesting

@Suite struct FakeAppActionsTests {
    private let payload = Data(PushPayload.example.utf8)

    @Test func aNewSessionOffersNoActions() async {
        let session = FakeSession(device: FakeBackend.sampleDevices()[0])
        #expect(session.appActions.isEmpty)
        await #expect(throws: DeviceError.self) {
            try await session.sendPushNotification(payload, to: "com.example.Notes")
        }
        await #expect(throws: DeviceError.self) { try await session.resetKeychain() }
        #expect(session.events.isEmpty)
    }

    @Test func theActionsOnOfferAreRecordedAndNothingElseHappens() async throws {
        let session = FakeSession(device: FakeBackend.sampleDevices()[0])
        session.setAppActions([.pushNotifications, .permissions, .keychainReset])

        try await session.sendPushNotification(payload, to: "com.example.Notes")
        try await session.changePermission(.grant, of: .location, for: "com.example.Notes")
        try await session.resetKeychain()
        #expect(session.events == [
            .push(payload, bundleID: "com.example.Notes"),
            .permission(.grant, .location, bundleID: "com.example.Notes"),
            .keychainReset,
        ])
        // The status bar was not offered.
        await #expect(throws: DeviceError.self) { try await session.setStatusBarOverride(.clean) }
    }

    @Test func aPayloadThatCannotBeSentIsRefused() async {
        let session = FakeSession(device: FakeBackend.sampleDevices()[0])
        session.setAppActions(.pushNotifications)
        await #expect(throws: PushPayloadProblem.missingAPS) {
            try await session.sendPushNotification(Data("{}".utf8), to: "com.example.Notes")
        }
        #expect(session.events.isEmpty)
    }

    @Test func theStatusBarKeepsWhatItWasGiven() async throws {
        let session = FakeSession(device: FakeBackend.sampleDevices()[0])
        session.setAppActions(.statusBar)
        #expect(try await session.statusBarOverride() == nil)

        try await session.setStatusBarOverride(.clean)
        #expect(try await session.statusBarOverride() == .clean)

        try await session.setStatusBarOverride(nil)
        #expect(try await session.statusBarOverride() == nil)
        #expect(session.events == [.statusBar(.clean), .statusBar(nil)])
    }

    @Test func preferencesAreNeverOnOffer() {
        let session = FakeSession(device: FakeBackend.sampleDevices()[0])
        session.setAppActions(.all)
        #expect(session.appActions == [.pushNotifications, .permissions, .statusBar, .keychainReset])
    }

    @Test func aBackendGivesTheActionsToItsSimulatorsOnly() async throws {
        let simulator = DeviceDescriptor(
            id: "SIM", name: "Test iPhone", kind: .simulator, platform: .iOS, osVersion: "26.3",
            modelName: "iPhone 17", modelIdentifier: "iPhone18,3", state: .booted, backendID: "fake"
        )
        let phone = DeviceDescriptor(
            id: "PHONE", name: "Test Phone", kind: .physical, platform: .iOS, osVersion: "26.3",
            modelName: "iPhone 17", modelIdentifier: "iPhone18,3", state: .booted, backendID: "fake"
        )
        let backend = FakeBackend(devices: [simulator, phone], simulatorAppActions: [.pushNotifications, .statusBar])
        let simulatorSession = try #require(try await backend.openSession(for: "SIM") as? any AppActionsSession)
        let phoneSession = try #require(try await backend.openSession(for: "PHONE") as? any AppActionsSession)
        #expect(simulatorSession.appActions == [.pushNotifications, .statusBar])
        #expect(phoneSession.appActions.isEmpty)

        let plain = FakeBackend(devices: [simulator])
        #expect(try #require(try await plain.openSession(for: "SIM") as? any AppActionsSession).appActions.isEmpty)
    }
}
