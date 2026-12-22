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
                #expect(set == state.appending(path: "FleetSeed", directoryHint: .isDirectory))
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
