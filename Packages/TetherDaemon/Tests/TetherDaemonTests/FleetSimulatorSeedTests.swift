import Foundation
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
import TetherHubLink
@testable import TetherDaemonCore

/// A worker's simulator made from a saved one, over a stand-in for CoreSimulator: the copy goes
/// into a set of its own, and every failure leaves neither the copy nor a device.
@Suite("Simulators made from a saved device")
struct FleetSimulatorSeedTests {
    private static let saved = "00000000-0000-0000-0000-00000000A001"
    private struct Refused: Error {}

    private func withState(_ check: (URL) async throws -> Void) async throws {
        let state = FileManager.default.temporaryDirectory.appending(path: "FleetSeed-" + UUID().uuidString)
        try FileManager.default.createDirectory(at: state, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: state) }
        try await check(state)
    }

    private static func copy(_ folder: URL) throws -> FleetBaseline.Copy {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        try Data("saved".utf8).write(to: folder.appending(path: "device.plist"))
        return .init(milliseconds: 12, cloned: true, names: ["device.plist"])
    }

    private func seed(
        _ state: URL, on source: FakeBackend, copy: @escaping FleetSimulatorSeed.Copy = Self.copy,
        importing: FleetSimulatorSeed.Import? = nil, deleted: @escaping @Sendable (DeviceID, URL) -> Void = { _, _ in }
    ) -> FleetSimulatorSeed {
        FleetSimulatorSeed(
            state: state, source: Self.saved, copy: copy,
            importing: importing ?? { id, set, name in
                #expect(id.rawValue == Self.saved)
                #expect(set.deletingLastPathComponent() == state.appending(path: "FleetSeed", directoryHint: .isDirectory))
                #expect(set.lastPathComponent.hasPrefix("set-"))
                #expect(UUID(uuidString: String(set.lastPathComponent.dropFirst(4))) != nil)
                #expect(FileManager.default.fileExists(atPath: set.appending(path: "\(id.rawValue)/device.plist").path))
                return try await source.createDevice(name: name, templateID: "fake.iphone-17", runtimeID: "fake.ios-26-3")
            },
            deleting: { id, set in
                deleted(id, set)
                try FileManager.default.removeItem(at: set.appending(path: id.rawValue))
            }
        )
    }

    private func slot(_ source: FakeBackend, _ seed: FleetSimulatorSeed, before: () throws -> Void = {}) async throws -> FleetSimulatorSlot {
        try await FleetSimulatorSlot.create(
            on: source, templateID: "fake.iphone-17", runtimeID: "fake.ios-26-3", seed: seed,
            beforeProvisioning: before, syncs: { false })
    }

    @Test func theWorkerGetsADeviceWithItsOwnIDAndTheCopyIsGone() async throws {
        try await withState { state in
            let source = FakeBackend(devices: [], useSimulatorUUIDs: true)
            let deleted = Mutex<[DeviceID]>([])
            let seed = seed(state, on: source, deleted: { id, _ in deleted.withLock { $0.append(id) } })
            let slot = try await slot(source, seed)
            #expect(slot.created.id.rawValue != Self.saved)
            #expect(try await slot.devices() == [slot.created])
            #expect(deleted.withLock { $0 } == [DeviceID(rawValue: Self.saved)])
            #expect(try FileManager.default.contentsOfDirectory(atPath: state.path).isEmpty)
            try await slot.retire()
            #expect(try await source.devices().isEmpty)
        }
    }

    @Test func onlyTheClonesManagedSettingsPointToItsOwnData() async throws {
        try await withState { state in
            let manager = FileManager.default
            let set = try FleetDeviceSet(state: state)
            try set.beginProvisioning()
            let id = UUID().uuidString
            let record = UUID().uuidString
            let path = "Library/com.apple.ManagedSettings/Records"
            let data = set.directory.appending(path: "\(id)/data", directoryHint: .isDirectory)
            let records = data.appending(path: path, directoryHint: .isDirectory)
            try manager.createDirectory(at: records.appending(path: record), withIntermediateDirectories: true)
            let index = records.appending(path: "SettingRecords.plist")
            let old = state.appending(path: "Saved devices/\(Self.saved)/data/\(path)/\(record)", directoryHint: .notDirectory)
            let ancestor = state.appending(path: "\(UUID())/data/\(path)/\(record)", directoryHint: .notDirectory)
            let saved = state.appending(path: "saved.plist")
            let rows: [[String: Any]] = [
                ["recordIdentifier": record, "containerPath": ["relative": old.absoluteString], "version": 1],
                ["recordIdentifier": record, "containerPath": ["relative": ancestor.absoluteString], "version": 1],
                ["recordIdentifier": record, "containerPath": ["relative": "local"], "version": 2],
            ]
            let bytes = try PropertyListSerialization.data(fromPropertyList: rows, format: .binary, options: 0)
            try bytes.write(to: saved)
            try manager.copyItem(at: saved, to: index)
            try set.bindDevice(id, fromSavedDevice: true)
            let result = try PropertyListSerialization.propertyList(from: Data(contentsOf: index), format: nil)
            let entries = try #require(result as? [[String: Any]])
            let first = try #require(entries.first?["containerPath"] as? [String: String])
            let inherited = try #require(entries.dropFirst().first?["containerPath"] as? [String: String])
            let second = try #require(entries.last?["containerPath"] as? [String: String])
            #expect(first["relative"] == records.appending(path: record, directoryHint: .notDirectory).absoluteString)
            #expect(inherited == first)
            #expect(entries.first?["version"] as? Int == 1)
            #expect(second["relative"] == "local")
            #expect(try Data(contentsOf: saved) == bytes)
            #expect(!manager.fileExists(atPath: old.path))
            #expect(!manager.fileExists(atPath: ancestor.path))
        }
    }

    @Test func copiedSettingsNeverFollowALinkOutOfTheDevice() async throws {
        try await withState { state in
            let manager = FileManager.default
            let set = try FleetDeviceSet(state: state)
            try set.beginProvisioning()
            let id = UUID().uuidString
            let data = set.directory.appending(path: "\(id)/data")
            try manager.createDirectory(at: data, withIntermediateDirectories: true)
            try manager.createSymbolicLink(at: data.appending(path: "Library"), withDestinationURL: state)
            #expect(throws: DaemonOptionError.self) { try set.bindDevice(id, fromSavedDevice: true) }
            #expect(manager.fileExists(atPath: set.directory.appending(path: ".tether-pending").path))
        }
    }

    @Test func aSavedDeviceWithoutManagedSettingsNeedsNoIndex() async throws {
        try await withState { state in
            let manager = FileManager.default
            let set = try FleetDeviceSet(state: state)
            try set.beginProvisioning()
            let id = UUID().uuidString
            let data = set.directory.appending(path: "\(id)/data")
            try manager.createDirectory(at: data, withIntermediateDirectories: true)
            try set.bindDevice(id, fromSavedDevice: true)
            #expect(try manager.contentsOfDirectory(atPath: data.path).isEmpty)
        }
    }

    @Test(arguments: [true, false])
    func invalidSettingsKeepTheCopyClosedAndItsIndexIntact(malformed: Bool) async throws {
        try await withState { state in
            let manager = FileManager.default
            let set = try FleetDeviceSet(state: state)
            try set.beginProvisioning()
            let id = UUID().uuidString
            let records = set.directory.appending(path: "\(id)/data/Library/com.apple.ManagedSettings/Records")
            try manager.createDirectory(at: records, withIntermediateDirectories: true)
            let index = records.appending(path: "SettingRecords.plist")
            let row: [String: Any] = [
                "recordIdentifier": UUID().uuidString, "containerPath": ["relative": state.absoluteString],
            ]
            let valid = try PropertyListSerialization.data(fromPropertyList: [row], format: .xml, options: 0)
            let bytes = malformed ? Data("invalid".utf8) : valid
            try bytes.write(to: index)
            #expect(throws: DaemonOptionError.self) { try set.bindDevice(id, fromSavedDevice: true) }
            #expect(try Data(contentsOf: index) == bytes)
            #expect(manager.fileExists(atPath: set.directory.appending(path: ".tether-pending").path))
        }
    }

    @Test func consecutiveCopiesOfTheSameDeviceUseDifferentSets() async throws {
        try await withState { state in
            let source = FakeBackend(devices: [], useSimulatorUUIDs: true)
            let first = seed(state, on: source)
            let one = try await slot(source, first)
            try await one.retire()
            let second = seed(state, on: source)
            #expect(first.directory != second.directory)
            let two = try await slot(source, second)
            #expect(one.created.id != two.created.id)
            try await two.retire()
            #expect(try FileManager.default.contentsOfDirectory(atPath: state.path).isEmpty)
        }
    }

    @Test func aRefusedCopyHappensBeforeAnythingIsReserved() async throws {
        try await withState { (state: URL) async throws in
            let source = FakeBackend(devices: [], useSimulatorUUIDs: true)
            let seed = seed(state, on: source, copy: { _ in throw Refused() })
            await #expect(throws: Refused.self) {
                try await slot(source, seed) { Issue.record("Reserved a slot without a copy") }
            }
            #expect(try await source.devices().isEmpty)
            #expect(try FileManager.default.contentsOfDirectory(atPath: state.path).isEmpty)
        }
    }

    @Test func aFullPoolOrAFailedCloneRemovesTheCopy() async throws {
        try await withState { (state: URL) async throws in
            let source = FakeBackend(devices: [], useSimulatorUUIDs: true)
            await #expect(throws: Refused.self) {
                try await slot(source, seed(state, on: source)) { throw Refused() }
            }
            let failing = seed(state, on: source, importing: { _, _, _ in throw Refused() })
            await #expect(throws: Refused.self) { try await slot(source, failing) }
            #expect(try await source.devices().isEmpty)
            #expect(try FileManager.default.contentsOfDirectory(atPath: state.path).isEmpty)
        }
    }

    /// Two devices with one ID could reach each other's files.
    @Test func aDeviceWithTheSavedIDIsNeverUsed() async throws {
        try await withState { state in
            let same = DeviceDescriptor(
                id: DeviceID(rawValue: Self.saved), name: "Test iPhone", kind: .simulator, platform: .iOS,
                osVersion: "26.3", modelName: "iPhone 17", state: .shutdown, backendID: "simulator")
            let source = FakeBackend(devices: [], useSimulatorUUIDs: true)
            let seed = seed(state, on: source, importing: { _, _, _ in same })
            await #expect(throws: DeviceError.self) { try await slot(source, seed) }
        }
    }

    @Test func aFolderThatIsAlreadyThereIsNotUsedOrRemoved() async throws {
        try await withState { state in
            let left = state.appending(path: "FleetSeed")
            try FileManager.default.createDirectory(at: left, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
            try Data([42]).write(to: left.appending(path: "keep"))
            let source = FakeBackend(devices: [], useSimulatorUUIDs: true)
            await #expect(throws: DaemonOptionError.self) { try await slot(source, seed(state, on: source)) }
            #expect(FileManager.default.fileExists(atPath: left.appending(path: "keep").path))
            let root = try FleetWorkerRoot(state)
            #expect(throws: DaemonOptionError.self) { try root.verify(simulator: true) }
            #expect(throws: DaemonOptionError.self) { try root.verify(simulator: false) }
            try FileManager.default.removeItem(at: left)
            try root.verify(simulator: true)
        }
    }

    @Test func aReplacedCopyFolderIsLeftForThePerson() async throws {
        try await withState { state in
            let source = FakeBackend(devices: [], useSimulatorUUIDs: true)
            let seed = seed(state, on: source, deleted: { _, _ in Issue.record("Deleted through a link") })
            try seed.stage()
            let elsewhere = state.appending(path: "elsewhere")
            try FileManager.default.moveItem(at: seed.directory, to: elsewhere)
            try FileManager.default.createSymbolicLink(at: seed.directory, withDestinationURL: elsewhere)
            await #expect(throws: DaemonOptionError.self) { try await seed.discard() }
            #expect(FileManager.default.fileExists(atPath: elsewhere.appending(path: "\(Self.saved)/device.plist").path))
        }
    }
}
