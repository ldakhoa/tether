import Foundation
import Testing
import TetherCoreTesting
@testable import TetherCore

/// Which devices Tether may delete by itself: the ones it recorded making, while they are still
/// exactly those devices, shut down and untouched.
@Suite struct CreatedDevicesTests {
    /// A registry that writes down what it makes, with every device's folder in a scratch folder.
    final class Bench: Sendable {
        let folder: URL
        let backend = FakeBackend(useSimulatorUUIDs: true)
        let registry: DeviceRegistry

        init() throws {
            folder = FileManager.default.temporaryDirectory
                .appending(path: "CreatedDevicesTests-\(UUID().uuidString)", directoryHint: .isDirectory)
            let devices = folder.appending(path: "Devices", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: devices, withIntermediateDirectories: true)
            backend.makeFolders(in: devices)
            registry = DeviceRegistry(
                backends: [backend], created: CreatedDeviceRecord(fileURL: folder.appending(path: "State/CreatedDevices.json")))
        }

        deinit { try? FileManager.default.removeItem(at: folder) }

        func folder(of id: String) -> URL { folder.appending(path: "Devices/\(id)", directoryHint: .isDirectory) }

        func make(_ name: String = "Test iPhone") async throws -> CreatedDevice {
            let device = try await registry.createDevice(
                backendID: "fake", name: name, templateID: "fake.iphone-17", runtimeID: "fake.ios-27-0")
            return try #require(registry.created?.device(device.id.rawValue))
        }

        func token(_ id: String) async throws -> UUID {
            let row = await registry.registeredDevices().first { $0.device.id.rawValue == id }
            return try #require(row).token
        }

        /// What stopped the deletion; nil when the device was deleted.
        func delete(_ entry: CreatedDevice, unusedSince cutoff: Date = Date(timeIntervalSinceNow: 60)) async throws -> DeviceKept? {
            let token = try await token(entry.id)
            do {
                try await registry.deleteCreated(entry, unusedSince: cutoff, requiring: token)
                return nil
            } catch let reason as DeviceKept {
                return reason
            }
        }

        func exists(_ id: String) async throws -> Bool {
            try await backend.devices().contains { $0.id.rawValue == id }
        }
    }

    @Test func whatTetherMadeIsRecordedAndCanBeDeleted() async throws {
        let bench = try Bench()
        await bench.registry.refresh()
        let entry = try await bench.make()
        #expect(entry.name == "Test iPhone" && entry.kind == "simulator" && entry.backendID == "fake")
        #expect(entry.footprint == DeviceFootprint(folder: bench.folder(of: entry.id)))
        let file = try #require(bench.registry.created?.fileURL)
        let mode = try FileManager.default.attributesOfItem(atPath: file.path(percentEncoded: false))[.posixPermissions] as? Int
        #expect(mode == 0o600)
        // Another start of Tether reads the same record.
        #expect(CreatedDeviceRecord(fileURL: file).devices == [entry])

        #expect(try await bench.delete(entry) == nil)
        #expect(try await !bench.exists(entry.id))
        #expect(bench.registry.created?.devices.isEmpty == true)
    }

    @Test func aCopyIsRecordedToo() async throws {
        let bench = try Bench()
        await bench.registry.refresh()
        let copy = try await bench.registry.cloneSimulator("FAKE-IPAD", name: "Copy")
        #expect(bench.registry.created?.devices.map(\.id) == [copy.id.rawValue])
        #expect(bench.registry.created?.device("FAKE-IPAD") == nil)
    }

    @Test func aDeviceTetherDidNotMakeStays() async throws {
        let bench = try Bench()
        await bench.registry.refresh()
        let entry = try await bench.make("Fake iPad")
        // A device from before with the same name, but another id.
        #expect(bench.registry.created?.device("FAKE-IPAD") == nil)
        var forged = entry
        forged.id = "FAKE-IPAD"
        #expect(try await bench.delete(forged) == .notRecorded)
        #expect(try await bench.exists("FAKE-IPAD"))
    }

    @Test func aDeviceThatIsNoLongerTheRecordedOneStays() async throws {
        let bench = try Bench()
        await bench.registry.refresh()
        let renamed = try await bench.make("First")
        try await bench.registry.renameDevice(DeviceID(renamed.id), to: "A person's")
        #expect(try await bench.delete(renamed) == .changed)

        // Deleted outside Tether and made again under the same id and name: another folder.
        let replaced = try await bench.make("Second")
        let folder = bench.folder(of: replaced.id)
        try FileManager.default.moveItem(at: folder, to: bench.folder.appending(path: "Old"))
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        #expect(try await bench.delete(replaced) == .changed)

        // Without the folder nothing proves which device it is.
        try FileManager.default.removeItem(at: folder)
        #expect(try await bench.delete(replaced) == .changed)
        #expect(try await bench.exists(renamed.id))
        #expect(try await bench.exists(replaced.id))
    }

    @Test func aDeviceSomethingElseUsesStays() async throws {
        let bench = try Bench()
        await bench.registry.refresh()
        let entry = try await bench.make()
        // Started and stopped in Xcode since: its files changed after Tether last saw it in use.
        let cutoff = Date()
        try await Task.sleep(for: .milliseconds(20))
        try Data("state".utf8).write(to: bench.folder(of: entry.id).appending(path: "device.plist"))
        #expect(try await bench.delete(entry, unusedSince: cutoff) == .usedElsewhere)
        #expect(try await bench.exists(entry.id))

        // Started outside Tether a moment ago: only the backend knows yet.
        let id = DeviceID(entry.id)
        let token = try await bench.token(entry.id)
        try await bench.backend.boot(id)
        do {
            try await bench.registry.deleteCreated(entry, unusedSince: .distantFuture, requiring: token)
            Issue.record("deleted a running device")
        } catch let reason as DeviceKept {
            #expect(reason == .notShutDown)
        } catch {
            // The registry heard of the start first, and the registration is not the one checked.
        }
        #expect(try await bench.exists(entry.id))
    }

    @Test func aDamagedRecordDeletesNothing() async throws {
        let bench = try Bench()
        await bench.registry.refresh()
        let entry = try await bench.make()
        let file = try #require(bench.registry.created?.fileURL)
        try Data("{\"devices\":[{\"id\":".utf8).write(to: file)
        #expect(try await bench.delete(entry) == .notRecorded)
        #expect(try await bench.exists(entry.id))
    }

    @Test func aLinkIsNoDevicesFolder() throws {
        let bench = try Bench()
        let real = bench.folder(of: "real"), link = bench.folder(of: "link")
        try FileManager.default.createDirectory(at: real, withIntermediateDirectories: true)
        try FileManager.default.createSymbolicLink(
            atPath: link.path(percentEncoded: false).trimmingSuffix("/"), withDestinationPath: real.path(percentEncoded: false))
        #expect(DeviceFootprint(folder: real) != nil)
        #expect(DeviceFootprint(folder: link) == nil)
        #expect(DeviceFootprint(folder: bench.folder(of: "missing")) == nil)
    }

    @Test func aDeviceDeletedByHandLeavesTheRecord() async throws {
        let bench = try Bench()
        await bench.registry.refresh()
        let entry = try await bench.make()
        try await bench.registry.deleteDevice(DeviceID(entry.id))
        #expect(bench.registry.created?.devices.isEmpty == true)
    }

    @Test func onlyWhatThisRegistryStartedCountsAsStartedHere() async throws {
        let bench = try Bench()
        await bench.registry.refresh()
        let phone = DeviceID("FAKE-IPHONE"), pad = DeviceID("FAKE-IPAD")
        // The iPhone ran before: starting it again changes nothing about whose it is.
        try? await bench.registry.boot(phone)
        #expect(await bench.registry.devicesStartedHere().isEmpty)
        let before = try await bench.token(phone.rawValue)
        await #expect(throws: DeviceKept.changed) {
            try await bench.registry.shutdownStartedHere(phone, requiring: before)
        }

        try await bench.registry.boot(pad)
        let started = try #require(await bench.registry.devicesStartedHere().first)
        #expect(started.device.id == pad)
        try await bench.registry.shutdownStartedHere(pad, requiring: started.token)
        #expect(await bench.registry.devicesStartedHere().isEmpty)

        // Stopped, then started by someone else: not Tether's any more.
        try await bench.registry.boot(pad)
        try await bench.backend.shutdown(pad)
        await bench.registry.refresh()
        try await bench.backend.boot(pad)
        await bench.registry.refresh()
        #expect(await bench.registry.devicesStartedHere().isEmpty)
    }
}

private extension String {
    func trimmingSuffix(_ suffix: String) -> String { hasSuffix(suffix) ? String(dropLast(suffix.count)) : self }
}
