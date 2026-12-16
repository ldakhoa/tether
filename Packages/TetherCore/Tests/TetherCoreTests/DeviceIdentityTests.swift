import Testing
import TetherCore
import TetherCoreTesting

struct DeviceIdentityTests {
    @Test func duplicateIDsDoNotChooseTheFirstBackend() async throws {
        let left = FakeBackend(id: "left")
        let right = FakeBackend(id: "right")
        let registry = DeviceRegistry(backends: [left, right])
        await registry.refresh()
        await #expect(throws: DeviceError.self) { try await registry.resolve("fake-ipad") }
        await #expect(throws: DeviceError.self) { try await registry.boot("FAKE-IPAD") }
        #expect(left.bootOptions.isEmpty)
        #expect(right.bootOptions.isEmpty)
        await #expect(throws: DeviceError.self) { try await registry.session(for: "FAKE-IPHONE") }
    }

    @Test func collisionAfterOpenCannotReturnTheOldSession() async throws {
        let left = FakeBackend(id: "left")
        let right = FakeBackend(id: "right", devices: [])
        let registry = DeviceRegistry(backends: [left, right])
        await registry.refresh()
        let old = try #require(try await registry.session(for: "FAKE-IPHONE") as? FakeSession)
        right.setDevices(FakeBackend.sampleDevices(backendID: "right"))
        await registry.refresh()
        await #expect(throws: DeviceError.self) { try await registry.session(for: "FAKE-IPHONE") }
        #expect(await registry.openedSession(for: "FAKE-IPHONE") == nil)
        left.setDevices([])
        await registry.refresh()
        let current = try await registry.session(for: "FAKE-IPHONE")
        #expect(current.device.backendID == "right")
        #expect(old.isInvalidated)
        await registry.closeSession(for: "FAKE-IPHONE")
    }

    @Test func caseCollisionCannotFallBackToAnUnrelatedName() async throws {
        let left = FakeBackend(id: "left")
        let right = FakeBackend(id: "right", devices: [
            DeviceDescriptor(id: "fake-ipad", name: "Tablet", kind: .simulator, platform: .iPadOS,
                             osVersion: "26.3", modelName: "Tablet", state: .shutdown, backendID: "right"),
            DeviceDescriptor(id: "OTHER", name: "FAKE-IPAD", kind: .simulator, platform: .iPadOS,
                             osVersion: "26.3", modelName: "Tablet", state: .shutdown, backendID: "right"),
        ])
        let registry = DeviceRegistry(backends: [left, right])
        let ids = await registry.refresh().map(\.id)
        #expect(!ids.contains("fake-ipad") && !ids.contains("FAKE-IPAD"))
        await #expect(throws: DeviceError.self) { try await registry.resolve("FAKE-IPAD") }
        await #expect(throws: DeviceError.self) { try await registry.boot("fake-ipad") }
        #expect(try await registry.resolve("OTHER").id == "OTHER")
        right.setDevices([])
        await registry.refresh()
        try await registry.boot("FAKE-IPAD")
        #expect(left.bootOptions["FAKE-IPAD"] != nil)
        #expect(right.bootOptions.isEmpty)
    }
}
