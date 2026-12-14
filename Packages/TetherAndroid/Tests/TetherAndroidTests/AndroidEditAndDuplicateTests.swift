import Foundation
import Testing
import TetherCore

@testable import TetherAndroid

/// Edit… and Duplicate… on AVD files in a temporary folder. No emulator runs.
@Suite("Editing and duplicating an AVD")
struct AndroidEditAndDuplicateTests {
    /// A made-up SDK with one native system image, and an AVD folder, in a temporary folder.
    private func makeSDK() throws -> (AndroidSDK, URL) {
        let base = FileManager.default.temporaryDirectory.appending(path: "AndroidAVDEdit-\(UUID().uuidString)")
        let image = base.appending(path: "sdk/system-images/android-35/google_apis/\(DeviceCatalog.androidSystemImageABI)")
        try FileManager.default.createDirectory(at: image, withIntermediateDirectories: true)
        try Data().write(to: image.appending(path: "system.img"))
        try "AndroidVersion.ApiLevel=35\nSystemImage.TagId=google_apis\nSystemImage.TagDisplay=Google APIs\nSystemImage.Abi=\(DeviceCatalog.androidSystemImageABI)\n"
            .write(to: image.appending(path: "source.properties"), atomically: true, encoding: .utf8)
        let avdHome = base.appending(path: "avd")
        try FileManager.default.createDirectory(at: avdHome, withIntermediateDirectories: true)
        return (AndroidSDK(root: base.appending(path: "sdk"), avdHome: avdHome), base)
    }

    private func makeAVD(_ backend: AndroidBackend) async throws -> DeviceID {
        let image = try #require(try await backend.catalog().runtimes.first)
        return try await backend.createDevice(name: "TetherTest Pixel", templateID: "pixel-9", runtimeID: image.id).id
    }

    /// A config.ini as the emulator rewrites it at start: spaces around `=`, sizes in bytes, a
    /// comment and keys Tether does not know.
    private let emulatorConfig = """
        AvdId = TetherTest_Pixel
        avd.ini.displayname = TetherTest Pixel
        # a comment
        hw.cpu.ncore = 4
        hw.ramSize = 2048M
        disk.dataPartition.size = 6442450944
        hw.initialOrientation = Portrait
        skin.dynamic = yes
        custom.unknown.key = kept as written

        """

    @Test func theSettingsAreReadFromTheFileInEitherSpelling() {
        let config = AndroidParsing.properties(emulatorConfig)
        #expect(
            AndroidAVDFiles.configuration(from: config, name: "TetherTest Pixel")
                == EmulatorConfiguration(name: "TetherTest Pixel", memoryMB: 2048, cores: 4, storageMB: 6144, bootOption: .quickBoot))
        let cold = AndroidParsing.properties("hw.ramSize=3G\nhw.cpu.ncore=2\ndisk.dataPartition.size=800M\nfastboot.forceColdBoot=yes\n")
        #expect(
            AndroidAVDFiles.configuration(from: cold, name: "X")
                == EmulatorConfiguration(name: "X", memoryMB: 3072, cores: 2, storageMB: 800, bootOption: .coldBoot))
        // Missing keys read as the emulator's defaults.
        #expect(AndroidAVDFiles.configuration(from: [:], name: "X").memoryMB == 2048)
        #expect(AndroidAVDFiles.configuration(from: [:], name: "X").bootOption == .quickBoot)
    }

    @Test func sizesReadWithOrWithoutAUnit() {
        #expect(AndroidAVDFiles.megabytes("2048", bareUnit: 1 << 20) == 2048)
        #expect(AndroidAVDFiles.megabytes("2048M", bareUnit: 1 << 20) == 2048)
        #expect(AndroidAVDFiles.megabytes("2GB", bareUnit: 1 << 20) == 2048)
        #expect(AndroidAVDFiles.megabytes("6442450944", bareUnit: 1) == 6144)
        #expect(AndroidAVDFiles.megabytes(" 4g ", bareUnit: 1) == 4096)
        #expect(AndroidAVDFiles.megabytes("lots", bareUnit: 1) == nil)
        #expect(AndroidAVDFiles.megabytes("-1", bareUnit: 1) == nil)
        #expect(AndroidAVDFiles.megabytes("99999999999T", bareUnit: 1) == nil)
    }

    @Test func eachSettingWritesItsOwnKeysAndNothingElse() {
        let old = AndroidAVDFiles.configuration(from: AndroidParsing.properties(emulatorConfig), name: "TetherTest Pixel")
        func changedLines(_ edit: (inout EmulatorConfiguration) -> Void) -> [String] {
            var new = old
            edit(&new)
            let before = emulatorConfig.components(separatedBy: "\n")
            let after = AndroidAVDFiles.edited(emulatorConfig, from: old, to: new).components(separatedBy: "\n")
            return after.filter { !before.contains($0) }
        }
        #expect(changedLines { $0.name = "Renamed" } == ["avd.ini.displayname=Renamed"])
        #expect(changedLines { $0.memoryMB = 3072 } == ["hw.ramSize=3072"])
        #expect(changedLines { $0.cores = 2 } == ["hw.cpu.ncore=2"])
        #expect(changedLines { $0.bootOption = .coldBoot } == [
            "fastboot.forceColdBoot=yes", "fastboot.forceFastBoot=no", "fastboot.forceChosenSnapshotBoot=no",
        ])
        // Nothing changed: the text is untouched, spaces and unknown keys included.
        #expect(AndroidAVDFiles.edited(emulatorConfig, from: old, to: old) == emulatorConfig)
    }

    @Test func theBootOptionRoundTripsThroughTheFile() {
        let old = AndroidAVDFiles.configuration(from: AndroidParsing.properties(emulatorConfig), name: "TetherTest Pixel")
        var cold = old
        cold.bootOption = .coldBoot
        cold.memoryMB = 4096
        cold.cores = 6
        let written = AndroidAVDFiles.edited(emulatorConfig, from: old, to: cold)
        #expect(AndroidAVDFiles.configuration(from: AndroidParsing.properties(written), name: "TetherTest Pixel") == cold)
        let back = AndroidAVDFiles.edited(written, from: cold, to: old)
        let reread = AndroidParsing.properties(back)
        #expect(AndroidAVDFiles.configuration(from: reread, name: "TetherTest Pixel") == old)
        #expect(reread["fastboot.forceFastBoot"] == "yes")
        #expect(reread["custom.unknown.key"] == "kept as written")
        #expect(reread["skin.dynamic"] == "yes")
        #expect(back.contains("# a comment\n"))
    }

    @Test func editingWritesTheFileAndRefusesWhatItCannotDo() async throws {
        let (sdk, base) = try makeSDK()
        defer { try? FileManager.default.removeItem(at: base) }
        let backend = AndroidBackend(sdk: sdk)
        let id = try await makeAVD(backend)
        let url = sdk.avdHome.appending(path: "TetherTest_Pixel.avd/config.ini")
        try (try String(contentsOf: url, encoding: .utf8) + "custom.unknown.key=kept\n").write(to: url, atomically: true, encoding: .utf8)

        var configuration = try await backend.emulatorConfiguration(id)
        #expect(configuration == EmulatorConfiguration(name: "TetherTest Pixel", memoryMB: 3072, cores: 4, storageMB: 4096, bootOption: .quickBoot))
        configuration.name = " Edited Pixel "
        configuration.memoryMB = 2048
        configuration.cores = 2
        configuration.bootOption = .coldBoot
        try await backend.configureEmulator(id, configuration)
        let reread = try await backend.emulatorConfiguration(id)
        #expect(reread == EmulatorConfiguration(name: "Edited Pixel", memoryMB: 2048, cores: 2, storageMB: 4096, bootOption: .coldBoot))
        #expect(try await backend.devices().first { $0.id == id }?.name == "Edited Pixel")
        let text = try String(contentsOf: url, encoding: .utf8)
        #expect(text.contains("custom.unknown.key=kept\n"))
        #expect(text.contains("AvdId=TetherTest_Pixel\n"))

        // Refused, leaving the file as it was: another storage size, memory or cores out of
        // range, a blank name, an AVD that is not there.
        var refused: [EmulatorConfiguration] = []
        for edit in [
            { (c: inout EmulatorConfiguration) in c.storageMB = 8192 },
            { $0.storageMB = 2048 },
            { $0.memoryMB = 128 },
            { $0.cores = 0 },
            { $0.cores = ProcessInfo.processInfo.activeProcessorCount + 1 },
            { $0.name = "  " },
        ] as [(inout EmulatorConfiguration) -> Void] {
            var wanted = reread
            edit(&wanted)
            refused.append(wanted)
        }
        for wanted in refused {
            await #expect(throws: DeviceError.self) { try await backend.configureEmulator(id, wanted) }
        }
        #expect(try String(contentsOf: url, encoding: .utf8) == text)
        await #expect(throws: DeviceError.self) { try await backend.configureEmulator(DeviceID("Nope"), reread) }
        await #expect(throws: DeviceError.self) { try await backend.emulatorConfiguration(DeviceID("Nope")) }
    }

    @Test func aRunningOrCopyingAVDIsRefused() {
        #expect(AndroidBackend.busyRefusal(name: "P", action: "editing it", isRunning: false, isCopying: false) == nil)
        #expect(AndroidBackend.busyRefusal(name: "P", action: "editing it", isRunning: true, isCopying: false)
            == "P is running. Shut it down before editing it.")
        #expect(AndroidBackend.busyRefusal(name: "P", action: "duplicating it", isRunning: false, isCopying: true)?
            .contains("being duplicated") == true)
    }

    @Test func duplicatingCopiesTheFolderWithoutSnapshotsOrLocks() async throws {
        let (sdk, base) = try makeSDK()
        defer { try? FileManager.default.removeItem(at: base) }
        let backend = AndroidBackend(sdk: sdk)
        let id = try await makeAVD(backend)
        let folder = sdk.avdHome.appending(path: "TetherTest_Pixel.avd")
        let fileManager = FileManager.default
        let copied = [
            "userdata-qemu.img", "userdata-qemu.img.qcow2", "cache.img", "encryptionkey.img", "sdcard.img", "emulator-user.ini",
            "quickbootChoice.ini",
        ]
        let left = ["hardware-qemu.ini", "emu-launch-params.txt", "read-snapshot.txt", "multiinstance.lock", "hardware-qemu.ini.lock"]
        for name in copied + left { try Data("data of \(name)".utf8).write(to: folder.appending(path: name)) }
        try fileManager.createDirectory(at: folder.appending(path: "snapshots/default_boot"), withIntermediateDirectories: true)
        try Data("ram".utf8).write(to: folder.appending(path: "snapshots/default_boot/ram.bin"))
        try fileManager.createDirectory(at: folder.appending(path: "data/misc"), withIntermediateDirectories: true)
        try Data("nested".utf8).write(to: folder.appending(path: "data/misc/file"))
        // A path into the folder, as a hand-made config.ini may hold.
        let config = folder.appending(path: "config.ini")
        try (try String(contentsOf: config, encoding: .utf8) + "hw.sdCard.path = \(folder.appending(path: "sdcard.img").path(percentEncoded: false))\n")
            .write(to: config, atomically: true, encoding: .utf8)
        let originalConfig = try String(contentsOf: config, encoding: .utf8)

        let shares = Shares()
        let copy = try await backend.duplicateDevice(id, name: "TetherTest Pixel Copy") { shares.append($0) }
        #expect(copy.id == DeviceID("TetherTest_Pixel_Copy"))
        #expect(copy.name == "TetherTest Pixel Copy")
        #expect(copy.state == .shutdown)
        #expect(shares.values.first == 0 && shares.values.last == 1)
        #expect(shares.values == shares.values.sorted())

        let copyFolder = sdk.avdHome.appending(path: "TetherTest_Pixel_Copy.avd")
        let contents = Set(try fileManager.contentsOfDirectory(atPath: copyFolder.path))
        #expect(contents == Set(copied + ["config.ini", "data"]))
        for name in copied {
            #expect(try Data(contentsOf: copyFolder.appending(path: name)) == Data("data of \(name)".utf8))
        }
        #expect(try Data(contentsOf: copyFolder.appending(path: "data/misc/file")) == Data("nested".utf8))
        let copyConfig = AndroidParsing.properties(try String(contentsOf: copyFolder.appending(path: "config.ini"), encoding: .utf8))
        #expect(copyConfig["AvdId"] == "TetherTest_Pixel_Copy")
        #expect(copyConfig["avd.ini.displayname"] == "TetherTest Pixel Copy")
        #expect(copyConfig["hw.sdCard.path"] == copyFolder.appending(path: "sdcard.img").path(percentEncoded: false))
        #expect(copyConfig["image.sysdir.1"] == "system-images/android-35/google_apis/\(DeviceCatalog.androidSystemImageABI)/")
        let pointer = AndroidParsing.properties(
            try String(contentsOf: sdk.avdHome.appending(path: "TetherTest_Pixel_Copy.ini"), encoding: .utf8))
        #expect(pointer["path.rel"] == "avd/TetherTest_Pixel_Copy.avd")
        #expect(pointer["target"] == "android-35")
        #expect(sdk.avd(named: "TetherTest_Pixel_Copy")?.folderURL.standardizedFileURL.path == copyFolder.standardizedFileURL.path)
        // The original is untouched, its snapshot and locks included.
        #expect(try String(contentsOf: config, encoding: .utf8) == originalConfig)
        #expect(fileManager.fileExists(atPath: folder.appending(path: "snapshots/default_boot/ram.bin").path))
        // Nothing half-made is left in the AVD folder.
        #expect(Set(try fileManager.contentsOfDirectory(atPath: sdk.avdHome.path)) == [
            "TetherTest_Pixel.avd", "TetherTest_Pixel.ini", "TetherTest_Pixel_Copy.avd", "TetherTest_Pixel_Copy.ini",
        ])
    }

    @Test func aTakenAVDIDOrABadNameIsRefusedWithoutTouchingAnything() async throws {
        let (sdk, base) = try makeSDK()
        defer { try? FileManager.default.removeItem(at: base) }
        let backend = AndroidBackend(sdk: sdk)
        let id = try await makeAVD(backend)
        let image = try #require(try await backend.catalog().runtimes.first)
        _ = try await backend.createDevice(name: "Other Phone", templateID: "pixel-9", runtimeID: image.id)
        // A folder without its .ini blocks the ID too.
        try FileManager.default.createDirectory(at: sdk.avdHome.appending(path: "Leftover.avd"), withIntermediateDirectories: true)
        let before = Set(try FileManager.default.contentsOfDirectory(atPath: sdk.avdHome.path))

        for name in ["TetherTest Pixel", "other phone", "Other/Phone", "Leftover", "   ", "Ωμέγα"] {
            do {
                _ = try await backend.duplicateDevice(id, name: name) { _ in }
                Issue.record("\(name) must be refused")
            } catch {
                #expect(error is DeviceError, "\(error)")
            }
        }
        await #expect(throws: DeviceError.self) { try await backend.duplicateDevice(DeviceID("Nope"), name: "X") { _ in } }
        #expect(Set(try FileManager.default.contentsOfDirectory(atPath: sdk.avdHome.path)) == before)
    }

    @Test func aCancelledCopyLeavesNothingBehind() async throws {
        let (sdk, base) = try makeSDK()
        defer { try? FileManager.default.removeItem(at: base) }
        let backend = AndroidBackend(sdk: sdk)
        let id = try await makeAVD(backend)
        let before = Set(try FileManager.default.contentsOfDirectory(atPath: sdk.avdHome.path))
        // The copy starts only once the task is cancelled, so it always sees the cancellation.
        let (gate, open) = AsyncStream<Void>.makeStream()
        let task = Task {
            for await _ in gate {}
            return try await backend.duplicateDevice(id, name: "Cancelled Copy") { _ in }
        }
        task.cancel()
        open.finish()
        await #expect(throws: CancellationError.self) { try await task.value }
        #expect(Set(try FileManager.default.contentsOfDirectory(atPath: sdk.avdHome.path)) == before)
        // The original can be copied again afterwards.
        _ = try await backend.duplicateDevice(id, name: "Second Try") { _ in }
    }

    @Test func theCopiedItemsLeaveOutSnapshotsLocksAndPerStartFiles() {
        let names = [
            "config.ini", "snapshots", "hardware-qemu.ini", "hardware-qemu.ini.lock", "multiinstance.lock", "userdata-qemu.img",
            "emu-launch-params.txt", "read-snapshot.txt", ".DS_Store", "cache.img.qcow2", "data",
        ]
        #expect(AndroidAVDFiles.duplicatedItems(in: names) == ["cache.img.qcow2", "config.ini", "data", "userdata-qemu.img"])
    }

    @Test func aQcow2OverlayNamesItsBackingFile() throws {
        let url = FileManager.default.temporaryDirectory.appending(path: "overlay-\(UUID().uuidString).qcow2")
        defer { try? FileManager.default.removeItem(at: url) }
        var header = Data([0x51, 0x46, 0x49, 0xFB, 0, 0, 0, 3])
        let name = Data("userdata-qemu.img".utf8)
        header += Data([0, 0, 0, 0, 0, 0, 0, 0x68])  // backing file offset 104
        header += Data([0, 0, 0, UInt8(name.count)])
        header += Data(count: 104 - header.count) + name
        try header.write(to: url)
        #expect(AndroidAVDFiles.qcow2BackingFile(at: url) == "userdata-qemu.img")
        try Data("not an image".utf8).write(to: url)
        #expect(AndroidAVDFiles.qcow2BackingFile(at: url) == nil)
    }
}

/// The progress shares a duplicate reported, in order.
private final class Shares: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: [Double] = []
    var values: [Double] { lock.withLock { stored } }
    func append(_ value: Double) { lock.withLock { stored.append(value) } }
}
