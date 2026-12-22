import Foundation
import Synchronization
import Testing
@testable import TetherCore
import TetherCoreTesting

/// How much runs on a Mac: every running simulator and emulator counts, whoever started it, and a
/// start has its place before it begins.
@Suite struct DeviceCapacityTests {
    private static let gigabyte: UInt64 = 1 << 30

    private static func device(
        _ id: String, _ kind: DeviceKind = .simulator, _ state: DeviceState = .shutdown, slim: Bool = false, version: String = "27.0"
    ) -> DeviceDescriptor {
        DeviceDescriptor(
            id: DeviceID(id), name: "Test \(id)", kind: kind, platform: kind == .emulator ? .android : .iOS,
            osVersion: version, modelName: "Test", state: state, backendID: "test", isSlim: slim)
    }

    private static func limits(_ change: (inout CapacitySettings) -> Void) -> CapacitySettings {
        var settings = CapacitySettings()
        change(&settings)
        return settings
    }

    /// Boots end when the test says so.
    private final class GatedBackend: DeviceBackend {
        let id = "test"
        let displayName = "Test"
        struct State {
            var devices: [DeviceDescriptor]
            var boots: [DeviceID: CheckedContinuation<Void, any Error>] = [:]
            var options: [DeviceID: BootOptions] = [:]
            var shutDown: [DeviceID] = []
        }
        let state: Mutex<State>

        init(_ devices: [DeviceDescriptor]) { state = Mutex(State(devices: devices)) }

        func devices() async throws -> [DeviceDescriptor] { state.withLock { $0.devices } }
        func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { AsyncStream { $0.finish() } }
        func openSession(for id: DeviceID) async throws -> any DeviceSession { throw DeviceError.unsupported("sessions") }

        func boot(_ id: DeviceID, options: BootOptions) async throws {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
                state.withLock {
                    $0.options[id] = options
                    $0.boots[id] = continuation
                }
            }
        }

        func shutdown(_ id: DeviceID) async throws {
            state.withLock { $0.shutDown.append(id) }
            set(id, .shutdown)
        }

        func set(_ id: DeviceID, _ new: DeviceState) {
            state.withLock { state in
                for index in state.devices.indices where state.devices[index].id == id { state.devices[index].state = new }
            }
        }

        func began(_ id: DeviceID) async throws {
            for _ in 0..<5000 {
                if state.withLock({ $0.boots[id] != nil }) { return }
                try await Task.sleep(for: .milliseconds(1))
            }
            Issue.record("\(id) did not start")
        }

        func finish(_ id: DeviceID, throwing error: (any Error)? = nil) {
            if error == nil { set(id, .booted) }
            let boot = state.withLock { $0.boots.removeValue(forKey: id) }
            if let error { boot?.resume(throwing: error) } else { boot?.resume() }
        }
    }

    private static func failure(_ body: () async throws -> Void) async -> DeviceError? {
        do {
            try await body()
            return nil
        } catch {
            return error as? DeviceError
        }
    }

    @Test func twoStartsCannotBothTakeTheLastPlace() async throws {
        let backend = GatedBackend([Self.device("A"), Self.device("B"), Self.device("P", .emulator)])
        let registry = DeviceRegistry(backends: [backend], limits: Self.limits { $0.simulators = 1 })
        await registry.refresh()
        let first = Task { try await registry.boot("A") }
        try await backend.began("A")
        #expect(registry.capacity.snapshot().ios == .init(running: 0, starting: 1, limit: 1, next: .ios))
        #expect(await Self.failure { try await registry.boot("B") } == .operationFailed(StartLimit.ios.refusal))
        #expect(StartLimit.ios.refusal.hasPrefix("ios_limit: "))
        // The other platform has places of its own.
        let emulator = Task { try await registry.boot("P") }
        try await backend.began("P")
        backend.finish("P")
        try await emulator.value

        // A failed start gives its place back.
        backend.finish("A", throwing: DeviceError.operationFailed("It did not start."))
        #expect(await Self.failure { try await first.value } == .operationFailed("It did not start."))
        let second = Task { try await registry.boot("B") }
        try await backend.began("B")
        backend.finish("B")
        try await second.value
        #expect(registry.capacity.snapshot().ios == .init(running: 1, starting: 0, limit: 1, next: .ios))
        #expect(await Self.failure { try await registry.boot("A") } == .operationFailed(StartLimit.ios.refusal))
        #expect(backend.state.withLock { $0.shutDown }.isEmpty)
    }

    @Test func aDeviceStartedElsewhereOrNotOfferedCounts() async throws {
        let backend = GatedBackend([Self.device("Hidden", .simulator, .booted), Self.device("A"), Self.device("B", .simulator, .booting)])
        let registry = DeviceRegistry(
            backends: [backend], offer: DeviceOffer(devices: ["A", "B"]), limits: Self.limits { $0.running = 2 })
        await registry.refresh()
        #expect(await registry.devices().count == 2)
        #expect(registry.capacity.snapshot().ios.running == 2)
        #expect(await Self.failure { try await registry.boot("A") } == .operationFailed(StartLimit.running.refusal))
        // It ended somewhere else as well.
        backend.set("Hidden", .shutdown)
        await registry.refresh()
        #expect(registry.capacity.limit(starting: "A") == nil)
    }

    @Test func aLowerLimitStopsNothingAndShowsWhatIsOver() {
        let capacity = DeviceCapacity(settings: Self.limits { $0.simulators = 1; $0.running = 1 })
        capacity.update([Self.device("A", .simulator, .booted), Self.device("B", .simulator, .booted), Self.device("C")])
        #expect(capacity.snapshot().ios.isOverLimit)
        #expect(capacity.snapshot().isOverLimit)
        // One that runs may start again, as a restart does.
        #expect(capacity.limit(starting: "a") == nil)
        #expect(capacity.limit(starting: "C") == .ios)
    }

    @Test func aRestartKeepsItsPlaceWhileTheDeviceIsOff() {
        let capacity = DeviceCapacity(settings: Self.limits { $0.simulators = 1 })
        let token = UUID()
        capacity.update([Self.device("A", .simulator, .booted), Self.device("B")])
        #expect(capacity.take("A", token: token) == nil)
        capacity.update([Self.device("A"), Self.device("B")])
        #expect(capacity.take("B", token: UUID()) == .ios)
        // Another holder of the place does not free it.
        let other = UUID()
        #expect(capacity.take("A", token: other) == nil)
        capacity.giveBack("A", token: token)
        #expect(capacity.take("B", token: UUID()) == .ios)
        capacity.giveBack("A", token: other)
        #expect(capacity.take("B", token: UUID()) == nil)
    }

    @Test func theMemoryBudgetCountsWhatRunsAndStarts() {
        let settings = Self.limits {
            $0.memory = .init(ios: 2 * Self.gigabyte, slim: Self.gigabyte, android: 4 * Self.gigabyte)
            $0.reservedMemory = 11 * Self.gigabyte
        }
        let capacity = DeviceCapacity(settings: settings, memoryBytes: 16 * Self.gigabyte)
        capacity.update([
            Self.device("A", .simulator, .booted, slim: true), Self.device("B"), Self.device("C"), Self.device("P", .emulator),
        ])
        #expect(capacity.snapshot().memoryBudget == 5 * Self.gigabyte)
        #expect(capacity.limit(starting: "P") == nil)
        #expect(capacity.take("B", token: UUID()) == nil)
        #expect(capacity.snapshot().estimatedMemory == 3 * Self.gigabyte)
        #expect(capacity.limit(starting: "P") == .memory)
        #expect(capacity.take("C", slim: true, token: UUID()) == nil)
        // The slim one may not become a full one: that takes more than is left.
        #expect(capacity.limit(starting: "A", slim: true) == nil)
        #expect(capacity.limit(starting: "A", slim: false) == nil)
        #expect(capacity.take("A", slim: false, token: UUID()) == nil)
        #expect(capacity.take("C", slim: false, token: UUID()) == .memory)
    }

    @Test func aReserveLargerThanTheMemoryAllowsNoStart() {
        let capacity = DeviceCapacity(settings: Self.limits { $0.reservedMemory = .max }, memoryBytes: 8 * Self.gigabyte)
        capacity.update([Self.device("A")])
        #expect(capacity.limit(starting: "A") == .memory)
        #expect(capacity.snapshot().memoryBudget == 0)
    }

    @Test func weightsFollowTheWayADeviceStarts() {
        let settings = Self.limits { $0.weights = .init(ios: 4, slim: 1, android: 6) }
        let capacity = DeviceCapacity(settings: settings, slimByDefault: true)
        capacity.update([
            Self.device("A"), Self.device("Old", version: "17.0"), Self.device("Full", .simulator, .booted),
            Self.device("P", .emulator),
        ])
        #expect(capacity.weight(of: "A") == 1)
        #expect(capacity.weight(of: "Old") == 4)
        #expect(capacity.weight(of: "Full") == 4)
        #expect(capacity.weight(of: "P") == 6)
        #expect(capacity.weight(of: "missing") == nil)
    }

    @Test func aStartThatRunsOutOfItsTimeIsShutDown() async throws {
        let backend = GatedBackend([Self.device("A"), Self.device("B", .simulator, .booting)])
        let registry = DeviceRegistry(
            backends: [backend], limits: Self.limits { $0.simulators = 2 }, timeouts: StartTimeouts(ios: 60))
        await registry.refresh()
        let start = Task { try await registry.boot("A") }
        try await backend.began("A")
        #expect(backend.state.withLock { $0.options["A"]?.timeouts } == StartTimeouts(ios: 60))
        backend.set("A", .booting)
        backend.finish("A", throwing: DeviceError.timedOut("Test A to start"))
        #expect(await Self.failure { try await start.value } == .timedOut("Test A to start"))
        #expect(backend.state.withLock { $0.shutDown } == ["A"])
        #expect(registry.capacity.snapshot().ios == .init(running: 1, starting: 0, limit: 2, next: nil))

        // Someone else is starting this one: waiting for it in vain does not end their start.
        let joined = Task { try await registry.boot("B") }
        try await backend.began("B")
        backend.finish("B", throwing: DeviceError.timedOut("Test B to start"))
        #expect(await Self.failure { try await joined.value } == .timedOut("Test B to start"))
        #expect(backend.state.withLock { $0.shutDown } == ["A"])
    }

    @Test func withoutATimeSetAFailedStartIsLeftAsItIs() async throws {
        let backend = GatedBackend([Self.device("A")])
        let registry = DeviceRegistry(backends: [backend])
        await registry.refresh()
        // Nobody but the registry decides the times.
        var options = BootOptions()
        options.timeouts = StartTimeouts(ios: 1)
        let start = Task { [options] in try await registry.boot("A", options: options) }
        try await backend.began("A")
        #expect(backend.state.withLock { $0.options["A"]?.timeouts } == nil)
        backend.finish("A", throwing: DeviceError.timedOut("Test A to start"))
        #expect(await Self.failure { try await start.value } == .timedOut("Test A to start"))
        #expect(backend.state.withLock { $0.shutDown }.isEmpty)
    }

    @Test func noDeviceIsCreatedPastTheNumberThatMayExist() async throws {
        let backend = FakeBackend(devices: [Self.device("A"), Self.device("P", .emulator)], catalog: FakeBackend.sampleCatalogWithAndroid)
        let registry = DeviceRegistry(backends: [backend], limits: Self.limits { $0.existingSimulators = 2; $0.existingEmulators = 1 })
        await registry.refresh()
        let make = { try await registry.createDevice(
            backendID: "fake", name: "Test New", templateID: "fake.iphone-17", runtimeID: "fake.ios-27-0") }
        _ = try await make()
        guard case .operationFailed(let sentence)? = await Self.failure({ _ = try await make() }) else {
            Issue.record("Created a third simulator")
            return
        }
        #expect(sentence.contains("Nothing was created"))
        #expect(await registry.devices().count { $0.kind == .simulator } == 2)
        #expect(await Self.failure {
            _ = try await registry.createDevice(
                backendID: "fake", name: "Test Pixel", templateID: "pixel-9",
                runtimeID: "system-images/android-36/google_apis/arm64-v8a/")
        } != nil)
    }
}
