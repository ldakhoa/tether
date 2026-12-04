import Foundation
import Testing
import TetherCore
import TetherCoreTesting

/// The record of temporary simulators, always in a scratch folder of the test's own.
@Suite struct TemporarySimulatorTests {
    /// A scratch folder, removed when the test ends.
    final class Scratch {
        let folder: URL

        init() throws {
            folder = FileManager.default.temporaryDirectory
                .appending(path: "TemporarySimulatorTests-\(UUID().uuidString)", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        }

        deinit { try? FileManager.default.removeItem(at: folder) }

        var file: URL { folder.appending(path: "Support/TemporarySimulators.json") }

        func record(process: Int32) -> TemporarySimulatorRecord {
            TemporarySimulatorRecord(fileURL: file, processID: process)
        }
    }

    private static func simulator(_ id: String, state: DeviceState = .shutdown, kind: DeviceKind = .simulator) -> DeviceDescriptor {
        DeviceDescriptor(
            id: DeviceID(id), name: "Device \(id)", kind: kind, platform: .iOS, osVersion: "26.3", modelName: "iPhone 17",
            state: state, backendID: "fake")
    }

    // MARK: The file

    @Test func theRecordIsWrittenAndReadBackByAnotherProcess() throws {
        let scratch = try Scratch()
        let ours = scratch.record(process: 100)
        ours.add("AAA")
        ours.add("BBB")
        ours.add("AAA")
        #expect(FileManager.default.fileExists(atPath: scratch.file.path))
        // A second process reads what the first wrote, and keeps it apart from its own.
        let other = scratch.record(process: 200)
        #expect(other.ids == ["AAA", "BBB"])
        #expect(other.ownIDs.isEmpty)
        #expect(ours.ownIDs == ["AAA", "BBB"])
        #expect(other.contains("AAA"))
        #expect(!other.contains("CCC"))
    }

    @Test func removingTheLastEntryRemovesTheFile() throws {
        let scratch = try Scratch()
        let record = scratch.record(process: 100)
        record.add("AAA")
        record.add("BBB")
        record.remove("AAA")
        #expect(record.ids == ["BBB"])
        record.remove(["BBB", "never-there"])
        #expect(record.ids.isEmpty)
        #expect(!FileManager.default.fileExists(atPath: scratch.file.path))
    }

    @Test func anUnreadableFileIsAnEmptyRecord() throws {
        let scratch = try Scratch()
        try FileManager.default.createDirectory(at: scratch.file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("not json".utf8).write(to: scratch.file)
        let record = scratch.record(process: 100)
        #expect(record.ids.isEmpty)
        record.add("AAA")
        #expect(record.ids == ["AAA"])
    }

    @Test func theStandardRecordLivesInTethersFolderInApplicationSupport() {
        let path = TemporarySimulatorRecord.defaultFileURL.path
        #expect(path.hasSuffix("/Library/Application Support/Tether/TemporarySimulators.json"))
    }

    // MARK: Leftovers

    @Test func onlyWhatAGoneProcessMadeIsALeftover() throws {
        let scratch = try Scratch()
        scratch.record(process: 100).add("CRASHED")
        scratch.record(process: 200).add("ALIVE")
        let ours = scratch.record(process: 300)
        ours.add("OURS")
        #expect(ours.leftoverIDs(isRunning: { $0 == 200 }) == ["CRASHED"])
        // Nothing is left over while everyone is still running.
        #expect(ours.leftoverIDs(isRunning: { _ in true }).isEmpty)
    }

    @Test func thisProcessIsRunningAndProcessZeroIsNot() {
        #expect(TemporarySimulatorRecord.isRunning(ProcessInfo.processInfo.processIdentifier))
        #expect(!TemporarySimulatorRecord.isRunning(0))
        #expect(!TemporarySimulatorRecord.isRunning(-1))
    }

    @Test func nextLaunchDeletesWhatACrashedTetherLeftAndNothingElse() async throws {
        let scratch = try Scratch()
        let backend = FakeBackend(devices: [
            Self.simulator("MINE-OLD"), Self.simulator("PERSONS", state: .booted), Self.simulator("OTHER-LIVE"),
            Self.simulator("LEFT-RUNNING", state: .booted),
        ])
        let registry = DeviceRegistry(backends: [backend])
        // A Tether that crashed made two (one still running); another Tether that is alive made one.
        let crashed = scratch.record(process: 100)
        crashed.add("MINE-OLD")
        crashed.add("LEFT-RUNNING")
        scratch.record(process: 200).add("OTHER-LIVE")
        let launch = scratch.record(process: 300)

        let deleted = await launch.deleteLeftovers(using: registry, isRunning: { $0 == 200 })

        #expect(Set(deleted) == ["MINE-OLD", "LEFT-RUNNING"])
        let remaining = await registry.refresh().map(\.id.rawValue)
        // The person's own simulator and the live Tether's are untouched.
        #expect(Set(remaining) == ["PERSONS", "OTHER-LIVE"])
        #expect(launch.ids == ["OTHER-LIVE"])
    }

    @Test func aLeftoverThatIsAlreadyGoneIsDroppedFromTheRecord() async throws {
        let scratch = try Scratch()
        let registry = DeviceRegistry(backends: [FakeBackend(devices: [Self.simulator("KEEP")])])
        scratch.record(process: 100).add("GONE")
        let launch = scratch.record(process: 300)
        let deleted = await launch.deleteLeftovers(using: registry, isRunning: { _ in false })
        #expect(deleted.isEmpty)
        #expect(launch.ids.isEmpty)
        #expect(await registry.refresh().map(\.id.rawValue) == ["KEEP"])
    }

    @Test func aRecordedIdThatIsNotASimulatorIsNeverDeleted() async throws {
        let scratch = try Scratch()
        let registry = DeviceRegistry(backends: [FakeBackend(devices: [Self.simulator("PHONE", kind: .physical)])])
        scratch.record(process: 100).add("PHONE")
        let launch = scratch.record(process: 300)
        #expect(await launch.deleteLeftovers(using: registry, isRunning: { _ in false }).isEmpty)
        #expect(await registry.refresh().map(\.id.rawValue) == ["PHONE"])
        #expect(launch.ids.isEmpty)
    }

    @Test func quittingDeletesOnlyWhatThisProcessMade() async throws {
        let scratch = try Scratch()
        let registry = DeviceRegistry(backends: [
            FakeBackend(devices: [Self.simulator("OURS", state: .booted), Self.simulator("THEIRS"), Self.simulator("PERSONS")])
        ])
        let ours = scratch.record(process: 300)
        ours.add("OURS")
        scratch.record(process: 200).add("THEIRS")
        #expect(await ours.deleteOwn(using: registry) == ["OURS"])
        #expect(Set(await registry.refresh().map(\.id.rawValue)) == ["THEIRS", "PERSONS"])
        #expect(ours.ids == ["THEIRS"])
    }

    @Test func aDeletionThatFailsStaysOnTheRecordForTheNextLaunch() async throws {
        let scratch = try Scratch()
        // This backend lists the simulator but cannot delete it.
        let registry = DeviceRegistry(backends: [UndeletableBackend(device: Self.simulator("STUCK"))])
        let ours = scratch.record(process: 300)
        ours.add("STUCK")
        #expect(await ours.deleteOwn(using: registry).isEmpty)
        #expect(ours.ids == ["STUCK"])
    }
}

/// Lists one device and refuses to delete it.
private final class UndeletableBackend: DeviceBackend {
    let id = "stuck"
    let displayName = "Stuck"
    let device: DeviceDescriptor

    init(device: DeviceDescriptor) { self.device = device }

    func devices() async throws -> [DeviceDescriptor] { [device] }
    func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { AsyncStream { $0.yield([device]) } }
    func boot(_ id: DeviceID) async throws {}
    func shutdown(_ id: DeviceID) async throws {}
    func openSession(for id: DeviceID) async throws -> any DeviceSession { throw DeviceError.unsupported("sessions") }
    func deleteDevice(_ id: DeviceID) async throws { throw DeviceError.operationFailed("busy") }
}
