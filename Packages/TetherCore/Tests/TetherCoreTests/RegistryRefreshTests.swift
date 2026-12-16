import Foundation
import Testing
import TetherCore

private actor Inventory: DeviceBackend {
    nonisolated let id: String
    nonisolated var displayName: String { id }
    nonisolated let events = AsyncStream<[DeviceDescriptor]>.makeStream()
    private(set) var calls = 0
    private(set) var booted = false
    private var held = false
    private var pending: [CheckedContinuation<Void, Never>] = []
    private var fails = false

    init(_ id: String) { self.id = id }

    nonisolated func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { events.stream }
    nonisolated func device(_ running: Bool) -> DeviceDescriptor {
        DeviceDescriptor(id: DeviceID(id), name: id, kind: .simulator, platform: .iOS,
                         osVersion: "26", modelName: "Phone", state: running ? .booted : .shutdown, backendID: id)
    }

    func hold() { held = true }
    func fail() { fails = true }
    func release() {
        held = false
        for waiter in pending { waiter.resume() }
        pending.removeAll()
    }

    func devices() async throws -> [DeviceDescriptor] {
        calls += 1
        if fails { throw DeviceError.operationFailed("unavailable") }
        let snapshot = device(booted)
        if held { await withCheckedContinuation { pending.append($0) } }
        return [snapshot]
    }

    func boot(_ id: DeviceID) { booted = true }
    func openSession(for id: DeviceID) async throws -> any DeviceSession { throw DeviceError.unsupported("sessions") }
}

@Suite struct RegistryRefreshTests {
    /// Only bound the time to unlock a failed test. No assertions depend on a speed threshold.
    private func reached(_ predicate: () async -> Bool) async -> Bool {
        let deadline = ContinuousClock.now + .seconds(3)
        while ContinuousClock.now < deadline {
            if await predicate() { return true }
            try? await Task.sleep(for: .milliseconds(5))
        }
        return false
    }

    @Test func independentBackendsOverlapAndKeepTheirDeclaredOrder() async {
        let first = Inventory("first")
        let second = Inventory("second")
        let registry = DeviceRegistry(backends: [first, second])
        await first.hold()
        let scan = Task { await registry.refresh() }
        let overlap = await reached { await registry.devices() == [second.device(false)] }
        #expect(overlap)
        await first.release()
        let expected = [first.device(false), second.device(false)]
        #expect(await scan.value == expected)

        await first.fail()
        #expect(await registry.refresh() == expected)
        #expect(await first.calls == 2)
        #expect(await second.calls == 2)
    }

    @Test func simultaneousClientsShareOnlyTheCurrentScan() async {
        let source = Inventory("source")
        let registry = DeviceRegistry(backends: [source])
        await source.hold()
        let readers = (0..<8).map { _ in Task { await registry.refresh() } }
        let started = await reached { await source.calls > 0 }
        #expect(started)
        await source.release()
        for reader in readers {
            #expect(await reader.value == [source.device(false)])
        }
        #expect(await source.calls == 1)
        await registry.refresh()
        #expect(await source.calls == 2)
    }

    @Test func aChangeDuringDiscoveryWinsOverASlowerResponse() async {
        let source = Inventory("source")
        let registry = DeviceRegistry(backends: [source])
        await registry.start()
        await source.hold()
        let scan = Task { await registry.refresh() }
        let started = await reached { await source.calls > 0 }
        #expect(started)
        source.events.continuation.yield([source.device(true)])
        let observed = await reached { await registry.devices() == [source.device(true)] }
        #expect(observed)
        await source.release()
        #expect(await scan.value == [source.device(true)])
    }

    @Test func bootDoesNotReuseAListFromBeforeTheDeviceStarted() async throws {
        let source = Inventory("source")
        let registry = DeviceRegistry(backends: [source])
        await registry.refresh()
        await source.hold()
        let scan = Task { await registry.refresh() }
        let started = await reached { await source.calls == 2 }
        #expect(started)
        let boot = Task { try await registry.boot(DeviceID(source.id)) }
        let changed = await reached { await source.booted }
        #expect(changed)
        await source.release()
        _ = await scan.value
        try await boot.value
        #expect(await registry.devices() == [source.device(true)])
        #expect(await source.calls == 3)
    }
}
