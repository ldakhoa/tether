import Foundation
import Synchronization
import Testing
import TetherCoreTesting
@testable import TetherCore

/// The disk space a Mac keeps free (`--free-disk`).
@Suite struct DiskFloorTests {
    private static let gigabyte: UInt64 = 1 << 30

    @Test func saysHowMuchIsFreeAndHowMuchStaysFree() throws {
        let free = Mutex<UInt64?>(4 * Self.gigabyte)
        let floor = DiskFloor { free.withLock { $0 } }
        #expect(floor.reading() == .enough)
        #expect(floor.shortage() == nil)
        try floor.check()

        free.withLock { $0 = 4 * Self.gigabyte - 1 }
        #expect(floor.reading() == .short(free: 4 * Self.gigabyte - 1))
        let short = try #require(floor.shortage())
        #expect(short.hasPrefix("insufficient_disk: This Mac has 3.9 GB of disk space free and keeps 4 GB free."), "\(short)")
        #expect(throws: DeviceError.self) { try floor.check() }

        // Not known is neither enough nor short.
        free.withLock { $0 = nil }
        #expect(floor.reading() == .unknown)
        #expect(try #require(floor.shortage()).hasPrefix("insufficient_disk: "))
    }

    @Test func readsTheVolumeOfAFolderThatIsNotThereYet() {
        let later = FileManager.default.temporaryDirectory.appending(path: "\(UUID().uuidString)/State")
        #expect(DiskFloor(minimum: 1, folders: [later]).reading() == .enough)
        #expect(DiskFloor(minimum: .max, folders: [later]).shortage() != nil)
        #expect(!FileManager.default.fileExists(atPath: later.path))
    }

    /// The part of the core that agents talk to tells this refusal by its first word.
    @Test func theCoreKnowsTheRefusalByTheSameWord() throws {
        let source = URL(filePath: #filePath).deletingLastPathComponent()
            .appending(path: "../../../../Core/crates/tether-hub-link/src/agent.rs").standardizedFileURL
        let text = try String(contentsOf: source, encoding: .utf8)
        #expect(text.contains("starts_with(\"\(DiskFloor.reason): \")"))
    }

    @Test func noDeviceIsMadeOnAMacThatIsShortOfSpace() async throws {
        let free = Mutex<UInt64?>(0)
        let backend = FakeBackend()
        let registry = DeviceRegistry(backends: [backend], disk: DiskFloor { free.withLock { $0 } })
        await registry.refresh()
        let before = try await backend.devices().count
        func create() async throws {
            try await registry.createDevice(
                backendID: "fake", name: "Test iPhone", templateID: "fake.iphone-17", runtimeID: "fake.ios-27-0")
        }
        for bytes in [0, nil] as [UInt64?] {
            free.withLock { $0 = bytes }
            await #expect(throws: DeviceError.self) { try await create() }
            await #expect(throws: DeviceError.self) { try await registry.cloneSimulator("FAKE-IPAD", name: "Copy") }
        }
        #expect(try await backend.devices().count == before)
        // A device that is there still starts: the disk is asked for new things only.
        try await registry.boot("FAKE-IPAD")
        free.withLock { $0 = 100 * Self.gigabyte }
        try await create()
        #expect(try await backend.devices().count == before + 1)
    }
}
