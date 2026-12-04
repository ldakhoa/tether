import Foundation
import Testing

@testable import TetherSimulator

struct SimulatorSlimBootTests {
    private func temporaryDirectory() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appending(path: "slim-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    @Test func onlyMeasuredIPhoneRuntimesBootSlim() {
        #expect(SimulatorSlimBoot.supports(platform: "iOS", runtimeVersion: "26.3"))
        #expect(SimulatorSlimBoot.supports(platform: "iOS", runtimeVersion: "26.3.1"))
        #expect(!SimulatorSlimBoot.supports(platform: "iOS", runtimeVersion: "26.4"))
        #expect(!SimulatorSlimBoot.supports(platform: "iPadOS", runtimeVersion: "26.3"))
        #expect(!SimulatorSlimBoot.supports(platform: "watchOS", runtimeVersion: "26.3"))
        #expect(!SimulatorSlimBoot.supports(platform: "iOS", runtimeVersion: nil))
    }

    @Test func slimmingKeepsOtherEntries() throws {
        let original = try PropertyListSerialization.data(
            fromPropertyList: ["com.apple.pairedsyncd": false, "com.apple.triald": false], format: .xml, options: 0)
        let slimmed = try #require(
            try PropertyListSerialization.propertyList(from: SimulatorSlimBoot.slimmed(original), format: nil) as? [String: Bool])
        #expect(slimmed["com.apple.pairedsyncd"] == false)
        #expect(slimmed["com.apple.triald"] == true)
        #expect(SimulatorSlimBoot.disabledServices.allSatisfy { slimmed[$0] == true })
        #expect(!SimulatorSlimBoot.disabledServices.contains("com.apple.apsd"))
    }

    @Test func restoreBringsBackTheExactBytes() throws {
        let root = try temporaryDirectory(), pending = try temporaryDirectory()
        let store = SimulatorSlimBoot.storeURL(udid: "U", root: root)
        try FileManager.default.createDirectory(at: store.deletingLastPathComponent(), withIntermediateDirectories: true)
        let original = Data("<plist><dict/></plist>".utf8)
        try original.write(to: store)
        try SimulatorSlimBoot.prepare(udid: "U", storeRoot: root, pending: pending)
        #expect(FileManager.default.contents(atPath: store.path) != original)
        SimulatorSlimBoot.restore(udid: "U", storeRoot: root, pending: pending)
        #expect(FileManager.default.contents(atPath: store.path) == original)
        #expect(try FileManager.default.contentsOfDirectory(atPath: pending.path).isEmpty)
    }

    @Test func restoreRemovesAStoreThatDidNotExist() throws {
        let root = try temporaryDirectory(), pending = try temporaryDirectory()
        let store = SimulatorSlimBoot.storeURL(udid: "U", root: root)
        try SimulatorSlimBoot.prepare(udid: "U", storeRoot: root, pending: pending)
        #expect(FileManager.default.fileExists(atPath: store.path))
        SimulatorSlimBoot.restore(udid: "U", storeRoot: root, pending: pending)
        #expect(!FileManager.default.fileExists(atPath: store.path))
    }

    @Test func recoveryRestoresWhatADeadProcessLeftSlim() throws {
        let root = try temporaryDirectory(), pending = try temporaryDirectory()
        let store = SimulatorSlimBoot.storeURL(udid: "U", root: root)
        try FileManager.default.createDirectory(at: store.deletingLastPathComponent(), withIntermediateDirectories: true)
        let original = Data("<plist><dict/></plist>".utf8)
        try original.write(to: store)
        try SimulatorSlimBoot.prepare(udid: "U", storeRoot: root, pending: pending)
        #expect(try Data(contentsOf: store) != original)
        // The process died here; the next one recovers on launch.
        SimulatorSlimBoot.recoverInterruptedBoots(pending: pending, storeRoot: root)
        #expect(try Data(contentsOf: store) == original)
        #expect(try FileManager.default.contentsOfDirectory(atPath: pending.path).isEmpty)
    }

    @Test func aSecondPrepareKeepsTheFirstBackup() throws {
        let root = try temporaryDirectory(), pending = try temporaryDirectory()
        let store = SimulatorSlimBoot.storeURL(udid: "U", root: root)
        try FileManager.default.createDirectory(at: store.deletingLastPathComponent(), withIntermediateDirectories: true)
        let original = Data("<plist><dict/></plist>".utf8)
        try original.write(to: store)
        try SimulatorSlimBoot.prepare(udid: "U", storeRoot: root, pending: pending)
        try SimulatorSlimBoot.prepare(udid: "U", storeRoot: root, pending: pending)  // an interrupted boot, retried
        SimulatorSlimBoot.restore(udid: "U", storeRoot: root, pending: pending)
        #expect(FileManager.default.contents(atPath: store.path) == original)
    }

    @Test func readsTheCanaryFromPrintDisabled() {
        #expect(SimulatorSlimBoot.isCanaryDisabled(printDisabledOutput: "\tdisabled services = {\n\t\t\"com.apple.triald\" => disabled\n\t}"))
        #expect(!SimulatorSlimBoot.isCanaryDisabled(printDisabledOutput: "\tdisabled services = {\n\t\t\"com.apple.triald\" => enabled\n\t}"))
        #expect(!SimulatorSlimBoot.isCanaryDisabled(printDisabledOutput: ""))
    }
}
