import Foundation
import Synchronization
import Testing
@testable import TetherCore
import TetherCoreTesting

/// What the registry says about devices that stopped, and about service tiers.
@Suite struct DeviceStopsTests {
    static let phone: DeviceID = "FAKE-IPHONE"

    private static func simulator(_ state: DeviceState, slim: Bool = false) -> DeviceDescriptor {
        var device = FakeBackend.sampleDevices()[0]
        device.state = state
        device.isSlim = slim
        device.serviceTier = slim ? SimulatorServiceTier(.slim) : nil
        return device
    }

    /// A registry whose backend has listed `device`, and a way to list something else.
    private struct Listed {
        let backend: FakeBackend
        let registry: DeviceRegistry

        init(_ devices: [DeviceDescriptor], stops: DeviceStops = DeviceStops()) async {
            backend = FakeBackend(devices: devices)
            registry = DeviceRegistry(backends: [backend], stops: stops)
            await registry.refresh()
        }

        func list(_ devices: [DeviceDescriptor]) async {
            backend.setDevices(devices)
            await registry.refresh()
        }

        var news: [DeviceNews] { get async { await registry.registeredDevices(newsAfter: 0).news } }
    }

    private static func stopped(_ cause: DeviceStop.Cause) -> DeviceNews {
        .stopped(DeviceStop(id: phone, cause: cause))
    }

    @Test func aDeviceThatIsGoneWithoutShuttingDownStoppedByItself() async {
        let mac = await Listed([Self.simulator(.booted)])
        await mac.list([Self.simulator(.shutdown)])
        #expect(await mac.news == [Self.stopped(.processEnded)])
        // Listed again as it is, it is no second stop.
        await mac.list([Self.simulator(.unavailable)])
        await mac.list([Self.simulator(.shutdown)])
        #expect(await mac.news.count == 1)
        #expect(await mac.registry.registeredDevices(newsAfter: 1).news.isEmpty)
    }

    @Test func aDeviceSeenShuttingDownWasShutDownFromOutside() async {
        let mac = await Listed([Self.simulator(.booted)])
        await mac.list([Self.simulator(.shuttingDown)])
        #expect(await mac.news.isEmpty)
        await mac.list([Self.simulator(.shutdown)])
        #expect(await mac.news == [Self.stopped(.outside)])
    }

    @Test func aRestartedGuestAndAnUnfinishedStartAreNoStop() async {
        let mac = await Listed([Self.simulator(.booted)])
        await mac.list([Self.simulator(.booting)])
        await mac.list([Self.simulator(.booted)])
        #expect(await mac.news.isEmpty)
        let other = await Listed([Self.simulator(.booting)])
        await other.list([Self.simulator(.shutdown)])
        #expect(await other.news.isEmpty)
    }

    @Test func simulatorsMissingAllAtOnceMayStillRun() async {
        let mac = await Listed([Self.simulator(.booted)])
        await mac.list([])
        #expect(await mac.news.isEmpty)
        await mac.list([Self.simulator(.booted)])
        #expect(await mac.news.isEmpty)
        await mac.list([])
        await mac.list([Self.simulator(.shutdown)])
        #expect(await mac.news == [Self.stopped(.processEnded)])
    }

    @Test func aRealDeviceIsOutOfReachWhetherItIsListedOrNot() async {
        var phone = Self.simulator(.booted)
        phone.kind = .physical
        let listed = await Listed([phone])
        phone.state = .unavailable
        await listed.list([phone])
        #expect(await listed.news == [Self.stopped(.disconnected)])
        phone.state = .booted
        let gone = await Listed([phone])
        await gone.list([])
        #expect(await gone.news == [Self.stopped(.disconnected)])
    }

    @Test func aStopTetherWasAskedForSaysByWhom() async throws {
        let mac = await Listed([Self.simulator(.booted)])
        try await mac.registry.shutdown(Self.phone)
        #expect(await mac.news == [Self.stopped(.asked(.person))])
        try await mac.registry.boot(Self.phone)
        try await DeviceStopReason.$current.withValue(.tool) { try await mac.registry.shutdown(Self.phone) }
        #expect(await mac.news.last == Self.stopped(.asked(.tool)))
        #expect(await mac.news.count == 2)
    }

    @Test func aRegistryOverTheSameDevicesKnowsWhatTheOtherOneStopped() async throws {
        let backend = FakeBackend(devices: [Self.simulator(.booted)])
        let app = DeviceRegistry(backends: [backend])
        let fleet = DeviceRegistry(backends: [backend], stops: app.stops)
        let stranger = DeviceRegistry(backends: [backend])
        for registry in [app, fleet, stranger] { await registry.refresh() }
        try await app.shutdown(Self.phone)
        await fleet.refresh()
        await stranger.refresh()
        #expect(await fleet.registeredDevices(newsAfter: 0).news == [Self.stopped(.asked(.person))])
        #expect(await stranger.registeredDevices(newsAfter: 0).news == [Self.stopped(.processEnded)])
        // It runs again, and this time it stops by itself, within the time the last stop settles.
        try await app.boot(Self.phone)
        await fleet.refresh()
        backend.setDevices([Self.simulator(.shutdown)])
        await fleet.refresh()
        #expect(await fleet.registeredDevices(newsAfter: 0).news.last == Self.stopped(.processEnded))
    }

    @Test func aDeletedDeviceWasStoppedEvenWhenItWasTheLastOne() async throws {
        let mac = await Listed([Self.simulator(.booted)])
        try await mac.registry.deleteDevice(Self.phone)
        #expect(await mac.registry.devices().isEmpty)
        #expect(await mac.news == [Self.stopped(.asked(.person)), .deleted(Self.phone, .person)])
    }

    @Test func everyRegistryOverTheSameDevicesTellsOnceWhichRuleDeletedOne() async throws {
        let backend = FakeBackend(devices: [Self.simulator(.shutdown)])
        let first = DeviceRegistry(backends: [backend])
        let second = DeviceRegistry(backends: [backend], stops: first.stops)
        for registry in [first, second] { await registry.refresh() }
        try await DeviceStopReason.$current.withValue(.freeDisk) { try await first.deleteDevice(Self.phone) }
        // One that begins later has nothing to tell.
        let later = DeviceRegistry(backends: [backend], stops: first.stops)
        for _ in 0..<2 {
            for registry in [first, second, later] { await registry.refresh() }
        }
        for registry in [first, second] {
            #expect(await registry.registeredDevices(newsAfter: 0).news == [.deleted(Self.phone, .freeDisk)])
        }
        #expect(await later.registeredDevices(newsAfter: 0).news.isEmpty)
    }

    @Test func onlyTheLatestDeletionsAreKept() {
        let stops = DeviceStops()
        for number in 0...DeviceStops.deletionLimit { stops.deleted(DeviceID("device-\(number)"), .idleDelete) }
        let kept = stops.deletions(after: 0)
        #expect(kept.news.count == DeviceStops.deletionLimit)
        #expect(kept.news.first == .deleted("device-1", .idleDelete))
        #expect(kept.number == UInt64(DeviceStops.deletionLimit) + 1)
        #expect(stops.deletions(after: kept.number).news.isEmpty)
    }

    @Test func aTierIsToldWhenItChangesAndNotWhenItWasThereFromTheStart() async throws {
        let start = await Listed([Self.simulator(.booted, slim: true)])
        #expect(await start.news.isEmpty)
        let mac = await Listed([Self.simulator(.shutdown)])
        try await mac.registry.boot(Self.phone)
        #expect(await mac.news.isEmpty)
        try await mac.registry.shutdown(Self.phone)
        try await mac.registry.boot(Self.phone, options: BootOptions(serviceTier: SimulatorServiceTier(.slim)))
        // Every group of services is off, and the start was Tether's, so how long it took is known.
        let slimmed = await mac.news.last
        guard case .tier(Self.phone, .slim, let cost) = slimmed else {
            Issue.record("not a slim tier: \(String(describing: slimmed))")
            return
        }
        #expect(cost.groupsOff == SimulatorServiceTier.Feature.allCases.count)
        #expect(cost.seconds != nil)
        let told = await mac.news.count
        try await mac.registry.shutdown(Self.phone)
        try await mac.registry.boot(Self.phone, options: BootOptions(serviceTier: SimulatorServiceTier(.slim)))
        // The stop, and nothing about the tier it had already.
        #expect(await mac.news.count == told + 1)
        try await mac.registry.shutdown(Self.phone)
        try await mac.registry.boot(Self.phone)
        let back = await mac.news.last
        guard case .tier(Self.phone, .stock, let cost) = back else {
            Issue.record("not the stock tier: \(String(describing: back))")
            return
        }
        #expect(cost.groupsOff == 0)
    }

    @Test func theGroupsATierTurnsOffLeaveOutWhatIsKeptAndWhatThatNeeds() {
        #expect(SimulatorServiceTier(.stock).switchedOff.isEmpty)
        #expect(SimulatorServiceTier(.lean).switchedOff == SimulatorServiceTier.leanFeatures)
        let fewer = SimulatorServiceTier(.lean, except: [.maps]).switchedOff
        #expect(fewer.count == SimulatorServiceTier.leanFeatures.count + 1)
        // Keeping iMessage keeps the contacts, iCloud and push it needs.
        let kept: Set<SimulatorServiceTier.Feature> = [.imessage, .contacts, .icloud, .push]
        let slim = SimulatorServiceTier(.slim, keep: [.imessage]).switchedOff
        #expect(slim == Set(SimulatorServiceTier.Feature.allCases).subtracting(kept))
    }

    /// A simulator that runs, but not with the tier its start asked for.
    private final class RefusingBackend: DeviceBackend {
        let id = "fake"
        let displayName = "Fake"
        private let booted = Mutex(false)

        func devices() async throws -> [DeviceDescriptor] { [DeviceStopsTests.simulator(booted.withLock { $0 } ? .booted : .shutdown)] }
        func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { AsyncStream { $0.finish() } }
        func openSession(for id: DeviceID) async throws -> any DeviceSession { throw DeviceError.unsupported("sessions") }
        func shutdown(_ id: DeviceID) async throws { booted.withLock { $0 = false } }
        func boot(_ id: DeviceID, options: BootOptions) async throws {
            booted.withLock { $0 = true }
            throw DeviceError.operationFailed(DeviceError.serviceTierNotConfirmed)
        }
    }

    @Test func aTierTheSimulatorDidNotTakeIsToldAsRefused() async {
        let registry = DeviceRegistry(backends: [RefusingBackend()])
        await registry.refresh()
        await #expect(throws: DeviceError.operationFailed(DeviceError.serviceTierNotConfirmed)) {
            try await registry.boot(Self.phone, options: BootOptions(serviceTier: SimulatorServiceTier(.slim)))
        }
        #expect(await registry.registeredDevices(newsAfter: 0).news == [.tierRefused(Self.phone, .slim)])
    }

    @Test func aDeviceThatIsNotOfferedSaysNothing() async {
        let backend = FakeBackend(devices: [Self.simulator(.booted)])
        let registry = DeviceRegistry(backends: [backend], offer: DeviceOffer(devices: ["Another Phone"]))
        await registry.refresh()
        backend.setDevices([Self.simulator(.shutdown)])
        await registry.refresh()
        #expect(await registry.registeredDevices(newsAfter: 0).news.isEmpty)
    }

    @Test func theLatestNewsAreKeptForAReaderThatIsBehind() async {
        let mac = await Listed([Self.simulator(.booted)])
        for _ in 0..<70 {
            await mac.list([Self.simulator(.shutdown)])
            await mac.list([Self.simulator(.booted)])
        }
        let read = await mac.registry.registeredDevices(newsAfter: 0)
        #expect(read.number == 70)
        #expect(read.news.count == 64)
    }
}
