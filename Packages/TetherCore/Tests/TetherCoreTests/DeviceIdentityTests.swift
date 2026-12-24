import Testing
import TetherCore
import TetherCoreTesting

struct DeviceIdentityTests {
    @Test func closingASessionRetiresItsMirrorCheckButKeepsTheDevice() async throws {
        var phone = FakeBackend.sampleDevices()[0]
        let backend = FakeBackend(devices: [phone])
        let registry = DeviceRegistry(backends: [backend])
        await registry.refresh()
        let registration = try #require(await registry.registeredDevices().first)
        let first = try await registry.session(for: phone.id)
        let current = try #require(await registry.registrationCheck(for: first))
        phone.name = "Renamed"
        backend.setDevices([phone])
        await registry.refresh()
        #expect(current())

        await registry.closeSession(for: phone.id)
        #expect(registration.current())
        #expect(!current())
        let second = try await registry.session(for: phone.id)
        let replacement = try #require(await registry.registrationCheck(for: second))
        #expect(replacement())
        #expect(!current())
        phone.state = .shutdown
        backend.setDevices([phone])
        await registry.refresh()
        #expect(!replacement())
        #expect(registration.current())
    }

    @Test func virtualProofTracksStateWithinOneRegistration() async throws {
        let backend = FakeBackend()
        let registry = DeviceRegistry(backends: [backend])
        var device = FakeBackend.sampleDevices()[0]
        let id = device.id.rawValue
        backend.setDevices([device])
        await registry.refresh()
        let initial = try #require(await registry.registeredDevices().first)
        let booted = try #require(await registry.virtualDeviceCheck(id, state: .booted))
        #expect(booted())
        #expect(await registry.virtualDeviceCheck(id.lowercased(), state: .booted) == nil)
        #expect(await registry.virtualDeviceCheck(device.name, state: .booted) == nil)
        device.name = "Renamed"
        backend.setDevices([device])
        await registry.refresh()
        #expect(booted())

        // A state change during renewal invalidates the proof even if the
        // device returns to the original state before the next check.
        device.state = .shuttingDown
        backend.setDevices([device])
        await registry.refresh()
        #expect(!booted())
        #expect(await registry.virtualDeviceCheck(id, state: .shuttingDown) == nil)
        device.state = .booted
        backend.setDevices([device])
        await registry.refresh()
        #expect(!booted())
        #expect(initial.current())
        let next = try #require(await registry.virtualDeviceCheck(id, state: .booted))
        device.kind = .physical
        backend.setDevices([device])
        await registry.refresh()
        #expect(!next())
        #expect(!initial.current())
        #expect(await registry.virtualDeviceCheck(id, state: .booted) == nil)
    }

    @Test func virtualProofRequiresContinuousByteExactIdentity() async throws {
        let backend = FakeBackend()
        let registry = DeviceRegistry(backends: [backend])
        let original = "CAF\u{C9}"
        let alias = "CAFE\u{301}"
        func row(_ id: String) -> DeviceDescriptor {
            DeviceDescriptor(id: DeviceID(id), name: "Tablet", kind: .emulator, platform: .android,
                             osVersion: "15", modelName: "Tablet", state: .shutdown, backendID: backend.id)
        }
        backend.setDevices([row(original)])
        await registry.refresh()
        let registered = try #require(await registry.registeredDevices().first)
        let check = try #require(await registry.virtualDeviceCheck(original, state: .shutdown))
        #expect(await registry.virtualDeviceCheck(alias, state: .shutdown) == nil)
        backend.setDevices([row(alias)])
        await registry.refresh()
        #expect(!registered.current())
        #expect(!check())
        #expect(await registry.virtualDeviceCheck(original, state: .shutdown) == nil)
        let replacement = try #require(await registry.virtualDeviceCheck(alias, state: .shutdown))
        backend.setDevices([])
        await registry.refresh()
        backend.setDevices([row(alias)])
        await registry.refresh()
        #expect(!replacement())
        #expect(await registry.virtualDeviceCheck(alias, state: .shutdown) != nil)
    }

    enum SessionChange: CaseIterable, Sendable {
        case bytes, kind, backend, absentAndBack, rename
    }

    @Test(arguments: SessionChange.allCases)
    func cachedSessionRequiresContinuousRegistration(_ change: SessionChange) async throws {
        let first: DeviceID = "CAF\u{C9}"
        let next: DeviceID = change == .bytes ? "CAFE\u{301}" : first
        func row(_ id: DeviceID, _ backend: String) -> DeviceDescriptor {
            DeviceDescriptor(id: id, name: "Phone", kind: .simulator, platform: .iOS,
                             osVersion: "26.3", modelName: "Phone", state: .booted, backendID: backend)
        }
        let left = FakeBackend(id: "left", devices: [row(first, "left")])
        let right = FakeBackend(id: "right", devices: [])
        let registry = DeviceRegistry(backends: [left, right])
        await registry.refresh()
        let registration = try #require(await registry.registeredDevices().first)
        let old = try #require(try await registry.session(for: first) as? FakeSession)

        var device = row(next, change == .backend ? "right" : "left")
        if change == .kind { device.kind = .physical }
        if change == .rename { device.name = "Renamed" }
        if change == .absentAndBack {
            left.setDevices([])
            await registry.refresh()
        }
        left.setDevices(change == .backend ? [] : [device])
        if change == .backend { right.setDevices([device]) }
        await registry.refresh()

        if change == .rename {
            let same = try await registry.session(for: next)
            #expect(same === old)
            #expect(registration.current())
            #expect(!old.isInvalidated)
        } else {
            #expect(!registration.current())
            #expect(await registry.openedSession(for: next) == nil)
            let fresh = try #require(try await registry.session(for: next) as? FakeSession)
            #expect(old.isInvalidated)
            #expect(fresh !== old)
            #expect(fresh.device.id.rawValue.utf8.elementsEqual(next.rawValue.utf8))
            #expect(fresh.device.kind == device.kind)
            #expect(fresh.device.backendID == device.backendID)
            await #expect(throws: DeviceError.self) { try await registry.shutdown(first, requiring: registration.token) }
            if change == .bytes {
                #expect(await registry.openedSession(for: first) == nil)
                await #expect(throws: DeviceError.self) { try await registry.session(for: first) }
                await registry.closeSession(for: first)
                await #expect(throws: DeviceError.self) { try await registry.boot(first) }
                #expect(left.bootOptions.isEmpty)
            }
            #expect(!fresh.isInvalidated)
            #expect(try await registry.resolve(next.rawValue).isBooted)
        }
        await registry.closeSession(for: next)
    }

    @Test(.timeLimit(.minutes(1)))
    func bootedReplacementRetiresAnOpenStillInFlight() async throws {
        let backend = PendingBackend()
        let registry = DeviceRegistry(backends: [backend])
        let id: DeviceID = "FAKE-IPHONE"
        await registry.refresh()
        let opening = Task { try await registry.session(for: id) }
        for await _ in backend.opening.stream {}
        defer { backend.resume.continuation.finish() }
        let old = try #require(backend.source.fakeSession(for: id))
        var replacement = old.device
        replacement.kind = .physical
        backend.source.setDevices([replacement])
        await registry.refresh()
        backend.resume.continuation.finish()
        await #expect(throws: DeviceError.self) { try await opening.value }
        #expect(await registry.openedSession(for: id) == nil)
        let fresh = try #require(try await registry.session(for: id) as? FakeSession)
        #expect(old.isInvalidated)
        #expect(fresh !== old)
        #expect(fresh.device.kind == .physical)
        #expect(!fresh.isInvalidated)
        await registry.closeSession(for: id)
    }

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

private final class PendingBackend: DeviceBackend, DeviceLifecycleObserver {
    let id = "left"
    let displayName = "Left"
    let source = FakeBackend(id: "left")
    let opening = AsyncStream<Void>.makeStream()
    let closing = AsyncStream<Void>.makeStream()
    let resume = AsyncStream<Void>.makeStream()

    func availability() async -> BackendAvailability { .available }
    func devices() async throws -> [DeviceDescriptor] { try await source.devices() }
    func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { source.deviceChanges() }
    actor OperationGate {
        private var entered = false
        let started = AsyncStream<Void>.makeStream()
        let finish = AsyncStream<Void>.makeStream()
        let fails: Bool
        init(fails: Bool) { self.fails = fails }

        func wait() async throws {
            guard !entered else { return }
            entered = true
            started.continuation.finish()
            for await _ in finish.stream {}
            if fails { throw DeviceError.operationFailed("Backend operation failed") }
        }
    }

    let shutdownGate: OperationGate?
    let bootGate: OperationGate?
    init(shutdownGate: OperationGate? = nil, bootGate: OperationGate? = nil) {
        self.shutdownGate = shutdownGate
        self.bootGate = bootGate
    }

    func boot(_ id: DeviceID) async throws {
        try await bootGate?.wait()
        try await source.boot(id)
    }

    func shutdown(_ id: DeviceID) async throws {
        try await shutdownGate?.wait()
        try await source.shutdown(id)
    }

    func deleteDevice(_ id: DeviceID) async throws { try await source.deleteDevice(id) }

    func openSession(for id: DeviceID) async throws -> any DeviceSession {
        let session = try await source.openSession(for: id)
        opening.continuation.finish()
        for await _ in resume.stream {}
        return session
    }

    func devicesChanged(_ devices: [DeviceDescriptor], closing id: DeviceID?) {
        if id == "FAKE-IPHONE" { closing.continuation.finish() }
    }
}

extension DeviceIdentityTests {
    enum Change: CaseIterable, Sendable {
        case replacementBackend, reappearingID, temporaryCollision, unrelatedRemoval
    }

    @Test(.timeLimit(.minutes(1)), arguments: Change.allCases)
    func shutdownRequiresContinuousOwnershipDuringClose(_ change: Change) async throws {
        let left = PendingBackend()
        let right = FakeBackend(id: "right", devices: [])
        let registry = DeviceRegistry(backends: [left, right])
        await registry.refresh()
        await registry.observeLifecycle(left)
        let opening = Task { try await registry.session(for: "FAKE-IPHONE") }
        for await _ in left.opening.stream {}
        let shutdown = Task { try await registry.shutdown("FAKE-IPHONE") }
        for await _ in left.closing.stream {}
        let originals = FakeBackend.sampleDevices(backendID: "left")
        switch change {
        case .replacementBackend:
            left.source.setDevices([])
            right.setDevices(FakeBackend.sampleDevices(backendID: "right"))
        case .reappearingID:
            left.source.setDevices([])
            await registry.refresh()
            left.source.setDevices(originals)
        case .temporaryCollision:
            right.setDevices(FakeBackend.sampleDevices(backendID: "right"))
            await registry.refresh()
            right.setDevices([])
        case .unrelatedRemoval:
            left.source.setDevices(originals.filter { $0.id == "FAKE-IPHONE" })
        }
        await registry.refresh()
        left.resume.continuation.finish()
        await #expect(throws: DeviceError.self) { try await opening.value }
        if change == .unrelatedRemoval {
            try await shutdown.value
            #expect(try await registry.resolve("FAKE-IPHONE").state == .shutdown)
            return
        }
        await #expect(throws: DeviceError.self) { try await shutdown.value }
        #expect(try await registry.resolve("FAKE-IPHONE").isBooted)
    }
}

extension DeviceIdentityTests {
    @Test(.timeLimit(.minutes(1)), arguments: [true, false])
    func shutdownExcludesOtherWorkUntilTheBackendReturns(fails: Bool) async throws {
        let gate = PendingBackend.OperationGate(fails: fails)
        let backend = PendingBackend(shutdownGate: gate)
        backend.resume.continuation.finish()
        let registry = DeviceRegistry(backends: [backend])
        let id: DeviceID = "FAKE-IPHONE"
        await registry.refresh()
        let old = try #require(try await registry.session(for: id) as? FakeSession)
        let shutdown = Task { try await registry.shutdown(id) }
        for await _ in gate.started.stream {}
        defer { gate.finish.continuation.finish() }
        #expect(old.isInvalidated)
        try await registry.boot("FAKE-IPAD")
        _ = try await registry.session(for: "FAKE-IPAD")
        await #expect(throws: DeviceError.self) { try await registry.session(for: id) }
        await #expect(throws: DeviceError.self) { try await registry.boot(id) }
        await #expect(throws: DeviceError.self) { try await registry.deleteDevice(id) }
        let busy = DeviceError.operationFailed("Device maintenance is in progress. Wait for it to finish.")
        await #expect(throws: busy) { try await registry.cloneSimulator(id, name: "Copy") }
        await #expect(throws: busy) { try await registry.duplicateDevice(id, name: "Copy") }
        gate.finish.continuation.finish()
        if fails {
            await #expect(throws: DeviceError.self) { try await shutdown.value }
            #expect(try await registry.resolve(id.rawValue).isBooted)
        } else {
            try await shutdown.value
            #expect(try await registry.resolve(id.rawValue).state == .shutdown)
            try await registry.boot(id)
        }
        _ = try await registry.session(for: id)
        await registry.closeSession(for: id)
        await registry.closeSession(for: "FAKE-IPAD")
    }

    @Test(.timeLimit(.minutes(1)), arguments: [true, false])
    func bootExcludesMaintenanceUntilTheBackendReturns(fails: Bool) async throws {
        let gate = PendingBackend.OperationGate(fails: fails)
        let backend = PendingBackend(bootGate: gate)
        let registry = DeviceRegistry(backends: [backend])
        let id: DeviceID = "FAKE-IPAD"
        await registry.refresh()
        let boot = Task { try await registry.boot(id) }
        for await _ in gate.started.stream {}
        defer { gate.finish.continuation.finish() }
        try await registry.shutdown("FAKE-IPHONE")
        await #expect(throws: DeviceError.self) { try await registry.boot(id) }
        await #expect(throws: DeviceError.self) { try await registry.shutdown(id) }
        await #expect(throws: DeviceError.self) { try await registry.deleteDevice(id) }
        gate.finish.continuation.finish()
        if fails {
            await #expect(throws: DeviceError.self) { try await boot.value }
        } else {
            try await boot.value
            #expect(try await registry.resolve(id.rawValue).isBooted)
        }
        try await registry.shutdown(id)
        #expect(try await registry.resolve(id.rawValue).state == .shutdown)
    }
}

extension DeviceIdentityTests {
    @Test func delayedShutdownRequiresTheSameRegistrationEvenOnTheSameBackend() async throws {
        let backend = FakeBackend()
        let registry = DeviceRegistry(backends: [backend])
        let id: DeviceID = "FAKE-IPHONE"
        await registry.refresh()
        let original = try #require(await registry.registeredDevices().first { $0.device.id == id })
        backend.setDevices([])
        await registry.refresh()
        backend.setDevices(FakeBackend.sampleDevices())
        await registry.refresh()
        let replacement = try #require(await registry.registeredDevices().first { $0.device.id == id })
        #expect(original.token != replacement.token)
        let session = try #require(try await registry.session(for: id) as? FakeSession)
        await #expect(throws: DeviceError.self) { try await registry.shutdown(id, requiring: original.token) }
        #expect(!session.isInvalidated)
        #expect(try await registry.resolve(id.rawValue).isBooted)
        try await registry.shutdown(id, requiring: replacement.token)
        #expect(session.isInvalidated)
        #expect(try await registry.resolve(id.rawValue).state == .shutdown)
    }
}
