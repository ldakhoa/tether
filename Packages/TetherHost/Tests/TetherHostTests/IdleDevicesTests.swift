import Foundation
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
import TetherHost
import TetherRemoteHost

/// What the Mac does by itself with devices nobody uses, on a clock moved by hand.
@Suite struct IdleDevicesTests {
    final class Bench: Sendable {
        struct State {
            var elapsed: TimeInterval = 0
            var skew: TimeInterval = 0
            var asleep: TimeInterval = 0
            var inUse: Set<DeviceID> = []
            var temporary: Set<String> = []
            var lastUse: [DeviceID: TimeInterval] = [:]
            var reports: [IdleDevices.Report] = []
            var free: UInt64? = .max
            /// The devices an agent calls while the Mac asks whether they are in use, and how many
            /// more times it asks before that.
            var callAfter: [DeviceID: Int] = [:]
        }

        /// Its own object, since the registry reads it too.
        final class Shared: Sendable {
            private let state = Mutex(State())
            func withLock<Value: Sendable>(_ body: (inout State) -> Value) -> Value { state.withLock { body(&$0) } }
        }

        let folder: URL
        let backend = FakeBackend(useSimulatorUUIDs: true)
        let registry: DeviceRegistry
        let state: Shared
        private let start = IdleDevices.Moment()

        init() async throws {
            folder = FileManager.default.temporaryDirectory
                .appending(path: "IdleDevicesTests-\(UUID().uuidString)", directoryHint: .isDirectory)
            let devices = folder.appending(path: "Devices", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: devices, withIntermediateDirectories: true)
            backend.makeFolders(in: devices)
            let state = Shared()
            self.state = state
            registry = DeviceRegistry(
                backends: [backend], created: CreatedDeviceRecord(fileURL: folder.appending(path: "CreatedDevices.json")),
                disk: DiskFloor { state.withLock { $0.free } })
            await registry.refresh()
        }

        deinit { try? FileManager.default.removeItem(at: folder) }

        func idle(_ limits: IdleLimits, sessions: DeviceSessions? = nil, joined: Bool = false) -> IdleDevices {
            let start = start
            return IdleDevices(
                registry: registry, limits: limits, sessions: sessions, joined: joined,
                isTemporary: { id in self.state.withLock { $0.temporary.contains(id) } },
                isInUse: { id in
                    self.state.withLock {
                        if let left = $0.callAfter[id] {
                            $0.callAfter[id] = left == 0 ? nil : left - 1
                            if left == 0 { $0.lastUse[id] = $0.elapsed }
                        }
                        return $0.inUse.contains(id)
                    }
                },
                lastUse: { id in
                    self.state.withLock { $0.lastUse[id] }.map { start.uptime + .seconds($0) }
                },
                now: {
                    self.state.withLock {
                        .init(
                            uptime: start.uptime + .seconds($0.elapsed), awake: start.awake + .seconds($0.elapsed - $0.asleep),
                            date: start.date + 1 + $0.elapsed + $0.skew)
                    }
                },
                report: { report in self.state.withLock { $0.reports.append(report) } }
            )
        }

        func advance(_ seconds: TimeInterval) { state.withLock { $0.elapsed += seconds } }
        func sleep(_ seconds: TimeInterval) {
            state.withLock {
                $0.elapsed += seconds
                $0.asleep += seconds
            }
        }

        var reports: [IdleDevices.Report] { state.withLock { $0.reports } }

        /// Which rule stopped or deleted each device, as the hub hears it.
        var rules: [DeviceNews] {
            get async { await registry.registeredDevices(newsAfter: 0).news }
        }

        func make(_ name: String = "Test iPhone") async throws -> DeviceID {
            try await registry.createDevice(
                backendID: "fake", name: name, templateID: "fake.iphone-17", runtimeID: "fake.ios-27-0").id
        }

        func device(_ id: DeviceID) async throws -> DeviceDescriptor? {
            try await backend.devices().first { $0.id == id }
        }
    }

    // MARK: Shutting down

    @Test func aDeviceTetherStartedIsShutDownOnceNobodyUsedItForLongEnough() async throws {
        let bench = try await Bench()
        let idle = bench.idle(IdleLimits(shutdown: 60))
        try await bench.registry.boot("FAKE-IPAD")
        await idle.check()
        bench.advance(59)
        await idle.check()
        #expect(bench.reports.isEmpty)
        bench.advance(1)
        await idle.check()
        #expect(bench.reports == [.shutDown("FAKE-IPAD")])
        #expect(try await bench.device("FAKE-IPAD")?.state == .shutdown)
        #expect(await bench.rules.last == .stopped(DeviceStop(id: "FAKE-IPAD", cause: .asked(.idleShutdown))))
        // It ran before Tether looked at it, so it is not Tether's to stop.
        #expect(try await bench.device("FAKE-IPHONE")?.state == .booted)
    }

    @Test func anyUseStartsTheTimeAgain() async throws {
        let bench = try await Bench()
        let idle = bench.idle(IdleLimits(shutdown: 60))
        try await bench.registry.boot("FAKE-IPAD")
        await idle.check()
        bench.advance(50)
        bench.state.withLock { $0.inUse = ["FAKE-IPAD"] }
        await idle.check()
        bench.advance(500)
        await idle.check()
        #expect(bench.reports.isEmpty)
        bench.state.withLock { $0.inUse = [] }
        await idle.check()
        // An agent's call between two looks counts as well.
        bench.advance(50)
        bench.state.withLock { $0.lastUse["FAKE-IPAD"] = $0.elapsed }
        bench.advance(50)
        await idle.check()
        #expect(bench.reports.isEmpty)
        bench.advance(10)
        await idle.check()
        #expect(bench.reports == [.shutDown("FAKE-IPAD")])
    }

    @Test func aHeldDeviceKeepsRunningAndItsStartedSessionIsLeftAlone() async throws {
        let bench = try await Bench()
        try await bench.registry.boot("FAKE-IPAD")
        let holds = await HostSessions(registry: bench.registry)
        #expect(await holds.agentCall(deviceID: "FAKE-IPAD") == nil)
        let idle = bench.idle(IdleLimits(shutdown: 60), sessions: holds.sessions)
        await idle.check()
        bench.advance(3600)
        await idle.check()
        #expect(bench.reports.isEmpty)
        #expect(try await bench.device("FAKE-IPAD")?.state == .booted)
        await holds.sessions.endAll()
    }

    // MARK: Deleting

    private static let delete = IdleLimits(delete: 3600)

    @Test func onlyADeviceTetherMadeIsDeleted() async throws {
        let bench = try await Bench()
        let made = try await bench.make("Fake iPad")
        let idle = bench.idle(Self.delete)
        await idle.check()
        bench.advance(3599)
        await idle.check()
        #expect(try await bench.device(made) != nil)
        bench.advance(1)
        await idle.check()
        #expect(bench.reports == [.deleted(made)])
        #expect(try await bench.device(made) == nil)
        #expect(await bench.rules == [.deleted(made, .idleDelete)])
        // The person's own device with the same name.
        #expect(try await bench.device("FAKE-IPAD") != nil)
    }

    @Test func theTimeGoesOnAfterARestartButTheDeviceIsWatchedFirst() async throws {
        let bench = try await Bench()
        let made = try await bench.make()
        await bench.idle(Self.delete).check()
        bench.advance(7200)
        let restarted = bench.idle(Self.delete)
        await restarted.check()
        #expect(bench.reports.isEmpty, "deleted at the first look after a restart")
        bench.advance(599)
        await restarted.check()
        #expect(bench.reports.isEmpty)
        bench.advance(1)
        await restarted.check()
        #expect(bench.reports == [.deleted(made)])
    }

    /// Whoever wakes the Mac may have come for this device.
    @Test func aMacThatWakesUpWatchesTheDeviceFirst() async throws {
        let bench = try await Bench()
        let made = try await bench.make()
        let idle = bench.idle(Self.delete)
        await idle.check()
        bench.advance(300)
        bench.sleep(7 * 86_400)
        await idle.check()
        bench.advance(299)
        await idle.check()
        #expect(bench.reports.isEmpty)
        bench.advance(1)
        await idle.check()
        #expect(bench.reports == [.deleted(made)])
    }

    @Test func aClockThatJumpsDeletesNothing() async throws {
        let bench = try await Bench()
        let made = try await bench.make()
        let idle = bench.idle(Self.delete)
        await idle.check()
        bench.state.withLock { $0.skew = 30 * 86_400 }
        await idle.check()
        #expect(try await bench.device(made) != nil)
        // Back in the past: the recorded date is worthless, and the time starts again.
        bench.state.withLock { $0.skew = -86_400 }
        bench.advance(700)
        await idle.check()
        bench.advance(3000)
        await idle.check()
        #expect(try await bench.device(made) != nil)
    }

    @Test func aDeviceInUseAndATemporaryOneStay() async throws {
        let bench = try await Bench()
        let used = try await bench.make("Used"), temporary = try await bench.make("Temporary")
        bench.state.withLock {
            $0.inUse = [used]
            $0.temporary = [temporary.rawValue]
        }
        let idle = bench.idle(Self.delete)
        for _ in 0..<4 {
            await idle.check()
            bench.advance(3600)
        }
        #expect(bench.reports.isEmpty)
        #expect(try await bench.device(used) != nil)
        #expect(try await bench.device(temporary) != nil)
    }

    @Test func aDeviceThatRanMeanwhileStartsItsTimeAgain() async throws {
        let bench = try await Bench()
        let made = try await bench.make()
        let idle = bench.idle(Self.delete)
        await idle.check()
        bench.advance(3000)
        try await bench.registry.boot(made)
        await idle.check()
        try await bench.registry.shutdown(made)
        bench.advance(700)
        await idle.check()
        bench.advance(3599)
        await idle.check()
        #expect(try await bench.device(made) != nil)
        bench.advance(1)
        await idle.check()
        #expect(bench.reports == [.deleted(made)])
    }

    /// A call on a device that is off, seen only by the time it left behind.
    @Test func aCallBetweenTwoLooksStartsTheTimeUntilTheDeletionAgain() async throws {
        let bench = try await Bench()
        let made = try await bench.make()
        let idle = bench.idle(Self.delete)
        await idle.check()
        bench.advance(3500)
        bench.state.withLock { $0.lastUse[made] = $0.elapsed }
        await idle.check()
        bench.advance(3599)
        await idle.check()
        #expect(bench.reports.isEmpty)
        bench.advance(1)
        await idle.check()
        #expect(bench.reports == [.deleted(made)])
    }

    @Test func aRenamedDeviceIsKeptAndTheReasonIsSaidOnce() async throws {
        let bench = try await Bench()
        let made = try await bench.make()
        try await bench.registry.renameDevice(made, to: "A person's")
        let idle = bench.idle(Self.delete)
        for _ in 0..<5 {
            await idle.check()
            bench.advance(3600)
        }
        #expect(bench.reports == [.kept(made, .changed)])
        #expect(try await bench.device(made) != nil)
    }

    /// Somebody takes the device after the last look and before the deletion.
    @Test func aUseThatBeginsDuringTheCheckSavesTheDevice() async throws {
        let bench = try await Bench()
        let made = try await bench.make()
        let asked = Mutex(0)
        let start = IdleDevices.Moment()
        let hour = Mutex(false)
        let idle = IdleDevices(
            registry: bench.registry, limits: Self.delete, sessions: nil, joined: false,
            // Free at each look, in use when asked again right before the deletion.
            isInUse: { id in id == made && asked.withLock { $0 += 1; return $0 } == 3 },
            now: {
                let passed: TimeInterval = hour.withLock { $0 } ? 3600 : 0
                return .init(
                    uptime: start.uptime + .seconds(passed), awake: start.awake + .seconds(passed), date: start.date + 1 + passed)
            },
            report: { report in bench.state.withLock { $0.reports.append(report) } }
        )
        await idle.check()
        hour.withLock { $0 = true }
        await idle.check()
        #expect(bench.reports == [.kept(made, .inUse)])
        #expect(try await bench.device(made) != nil)
    }

    @Test func aMacInAFleetDeletesNothingTheHubDidNotConfirm() async throws {
        let bench = try await Bench()
        let made = try await bench.make()
        let holds = await HostSessions(registry: bench.registry)
        let idle = bench.idle(Self.delete, sessions: holds.sessions, joined: true)
        await idle.check()
        bench.advance(3600)
        // Answers as the hub does, once the Mac has closed the device.
        let hub = Task {
            while !Task.isCancelled {
                if await holds.sessions.fleetInventory().unavailable[made.rawValue] != nil {
                    await holds.sessions.setUnwantedAtHub([made.rawValue])
                }
                try? await Task.sleep(for: .milliseconds(5))
            }
        }
        await idle.check()
        hub.cancel()
        #expect(bench.reports == [.deleted(made)])
        await holds.sessions.endAll()
    }

    @Test(.timeLimit(.minutes(1))) func withoutAnAnswerFromTheHubTheDeviceStays() async throws {
        let bench = try await Bench()
        let made = try await bench.make()
        let holds = await HostSessions(registry: bench.registry)
        let idle = bench.idle(Self.delete, sessions: holds.sessions, joined: true)
        await idle.check()
        bench.advance(3600)
        await idle.check()
        #expect(bench.reports == [.kept(made, .hubUnconfirmed)])
        #expect(try await bench.device(made) != nil)
        // Open again for everybody.
        #expect(await holds.sessions.isFree(made.rawValue))
        await holds.sessions.endAll()
    }

    /// The call is over when the Mac asks for the last time, so only its time tells of it.
    @Test func aCallRightBeforeTheShutdownKeepsTheDeviceRunning() async throws {
        let bench = try await Bench()
        let idle = bench.idle(IdleLimits(shutdown: 60))
        try await bench.registry.boot("FAKE-IPAD")
        await idle.check()
        bench.advance(60)
        bench.state.withLock { $0.callAfter["FAKE-IPAD"] = 1 }
        await idle.check()
        #expect(bench.reports == [.kept("FAKE-IPAD", .inUse)])
        #expect(try await bench.device("FAKE-IPAD")?.state == .booted)
        // Its time starts again with the call.
        bench.advance(600)
        await idle.check()
        #expect(bench.reports.last == .shutDown("FAKE-IPAD"))
    }

    @Test(arguments: [false, true])
    func aCallRightBeforeTheDeletionSavesTheDevice(withSessions: Bool) async throws {
        let bench = try await Bench()
        let made = try await bench.make()
        var holds: HostSessions?
        if withSessions { holds = await HostSessions(registry: bench.registry) }
        let idle = bench.idle(Self.delete, sessions: holds?.sessions)
        await idle.check()
        bench.advance(3600)
        bench.state.withLock { $0.callAfter[made] = 1 }
        await idle.check()
        #expect(bench.reports == [.kept(made, .inUse)])
        #expect(try await bench.device(made) != nil)
        for seconds in [2000, 1599] as [TimeInterval] {
            bench.advance(seconds)
            await idle.check()
        }
        #expect(try await bench.device(made) != nil)
        bench.advance(1)
        await idle.check()
        #expect(bench.reports.last == .deleted(made))
        await holds?.sessions.endAll()
    }

    // MARK: Making room

    private static let month = IdleLimits(delete: 30 * 86_400)

    @Test func aFullDiskTakesTheDeviceUnusedForLongestFirstAndOneAtATime() async throws {
        let bench = try await Bench()
        let idle = bench.idle(Self.month)
        let older = try await bench.make("Older")
        await idle.check()
        bench.advance(300)
        let newer = try await bench.make("Newer")
        await idle.check()
        bench.advance(3600)
        await idle.check()
        #expect(bench.reports.isEmpty, "there was room")

        bench.state.withLock { $0.free = 0 }
        await idle.check()
        #expect(bench.reports == [.deleted(older)])
        // The next look reads the disk again.
        bench.state.withLock { $0.free = .max }
        await idle.check()
        #expect(bench.reports == [.deleted(older)])
        bench.state.withLock { $0.free = 0 }
        await idle.check()
        #expect(bench.reports == [.deleted(older), .deleted(newer)])
        #expect(await bench.rules == [.deleted(older, .freeDisk), .deleted(newer, .freeDisk)])
        // Nothing Tether did not make goes, however full the disk is.
        #expect(try await bench.device("FAKE-IPAD") != nil)
    }

    @Test func aFullDiskDeletesNothingThatWasJustUsedOrWithoutTheSetting() async throws {
        let bench = try await Bench()
        let made = try await bench.make()
        bench.state.withLock { $0.free = 0 }
        let idle = bench.idle(Self.month)
        await idle.check()
        bench.advance(599)
        await idle.check()
        #expect(bench.reports.isEmpty)
        bench.state.withLock { $0.inUse = [made] }
        bench.advance(3600)
        await idle.check()
        #expect(bench.reports.isEmpty)
        bench.state.withLock { $0.inUse = [] }

        let without = bench.idle(IdleLimits(shutdown: 60))
        await without.check()
        bench.advance(7200)
        await without.check()
        #expect(bench.reports.isEmpty)
        #expect(try await bench.device(made) != nil)
    }

    /// Whoever holds a device can fill the disk, and must not cost others the one they just left.
    @Test func aFullDiskLeavesADeviceForAnHourAfterItsLastUse() async throws {
        let bench = try await Bench()
        let made = try await bench.make()
        bench.state.withLock { $0.free = 0 }
        let idle = bench.idle(Self.month)
        await idle.check()
        for seconds in [660, 1500] as [TimeInterval] {
            bench.advance(seconds)
            await idle.check()
        }
        bench.state.withLock { $0.lastUse[made] = $0.elapsed }
        for seconds in [1500, 2099] as [TimeInterval] {
            bench.advance(seconds)
            await idle.check()
        }
        #expect(bench.reports.isEmpty)
        bench.advance(1)
        await idle.check()
        #expect(bench.reports == [.deleted(made)])
    }

    @Test func aShorterTimeOfTheOwnersCountsOnAFullDiskToo() async throws {
        let bench = try await Bench()
        let made = try await bench.make()
        bench.state.withLock { $0.free = 0 }
        let idle = bench.idle(IdleLimits(delete: 900))
        await idle.check()
        bench.advance(899)
        await idle.check()
        #expect(bench.reports.isEmpty)
        bench.advance(1)
        await idle.check()
        #expect(bench.reports == [.deleted(made)])
    }

    @Test func aDiskThatCannotBeReadCostsNoDevice() async throws {
        let bench = try await Bench()
        let made = try await bench.make()
        let idle = bench.idle(Self.month)
        await idle.check()
        bench.advance(3600)
        bench.state.withLock { $0.free = nil }
        await idle.check()
        #expect(bench.reports.isEmpty)
        #expect(try await bench.device(made) != nil)
    }
}
