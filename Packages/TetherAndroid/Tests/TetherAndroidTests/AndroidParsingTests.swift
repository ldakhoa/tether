import CoreGraphics
import Foundation
import IOSurface
import Synchronization
import Testing
import TetherCore

@testable import TetherAndroid

/// The parsers, from what an API 29 emulator printed (captured, with home folders and tokens
/// replaced).
enum Fixture {
    static var folder: URL {
        Bundle.module.resourceURL!.appending(path: "Fixtures", directoryHint: .isDirectory)
    }

    static func url(_ name: String) -> URL { folder.appending(path: name) }

    static func text(_ name: String) throws -> String {
        try String(contentsOf: url(name), encoding: .utf8)
    }

    static func data(_ name: String) throws -> Data {
        try Data(contentsOf: url(name))
    }
}

struct AVDTests {
    /// A saved choice of an emulator is for this one, and not for a later one with its name.
    @Test func anEmulatorMadeAgainUnderTheSameNameHasAnotherIdentity() throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try files.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        let folder = root.appending(path: "Checkout.avd", directoryHint: .isDirectory)
        try files.createDirectory(at: folder, withIntermediateDirectories: false)
        let first = try #require(AVD.identity(of: folder))
        try Data("hw.ramSize=2048".utf8).write(to: folder.appending(path: "config.ini"))
        #expect(AVD.identity(of: folder) == first, "An edit keeps it")

        // Kept beside it, so that the new folder cannot get the old one's file number.
        try files.moveItem(at: folder, to: root.appending(path: "Old.avd"))
        #expect(AVD.identity(of: folder) == nil)
        try files.createDirectory(at: folder, withIntermediateDirectories: false)
        #expect(try #require(AVD.identity(of: folder)) != first)
    }

    @Test func shutdownOfAnAnnouncedGuestIgnoresAnUnrelatedConsoleButStillRequiresOneTarget() throws {
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let id = DeviceID("TetherTest-Selected")
        let target = try #require(RunningEmulator(fileName: "pid_42.ini", contents: """
            avd.id=\(id.rawValue)
            avd.dir=\(root.path)
            port.serial=5582
            """))
        let saved = try #require(target.avdGeneration)
        let other = EmulatorListener(processID: 43, consolePort: 5584)
        typealias Discovery = AndroidSDK.Discovery
        // Shutdown selection and the check just before signaling both operate
        // on this local snapshot. There is no console lookup for the listener.
        let found = Discovery(announced: [target], listeners: [other])
        let selected = try #require(try found.verified(for: id, generation: saved, purpose: .shutdown).first)
        #expect(selected == target)
        let recheck = Discovery(announced: [target], listeners: [EmulatorListener(processID: 45, consolePort: 5590)])
        #expect(try recheck.verified(for: id, generation: saved, purpose: .shutdown) == [selected])
        let refused = DeviceError.deviceNotFound(id.rawValue)
        #expect(throws: refused) {
            try found.verified(for: id, generation: "replaced", purpose: .shutdown)
        }
        var duplicate = target
        duplicate.processID = 44
        duplicate.consolePort = 5586
        // A restart can reuse the same installation. A signal about to be
        // sent to the selected process may not be redirected to that restart.
        let restarted = Discovery(announced: [duplicate], listeners: [other])
        let live = try restarted.verified(for: id, generation: saved, purpose: .shutdown)
        #expect(!live.contains(selected))
        var unverified = target
        unverified.avdGeneration = nil
        for inventory in [
            Discovery(announced: [], listeners: [other]),
            Discovery(announced: [unverified], listeners: [other]),
            Discovery(announced: [target, duplicate], listeners: [other]),
            Discovery(announced: [target], listeners: [EmulatorListener(processID: 45, consolePort: target.consolePort)]),
            Discovery(announced: [target], listeners: [EmulatorListener(processID: target.processID, consolePort: 5588)]),
        ] {
            #expect(throws: refused) {
                try inventory.verified(for: id, generation: saved, purpose: .shutdown)
            }
        }
        // Wipe, delete and a new launch cannot infer stopped state from
        // incomplete discovery, even when no announcement matches the ID.
        for inventory in [found, Discovery(announced: [], listeners: [other])] {
            #expect(throws: refused) {
                try inventory.verified(for: id, generation: saved, purpose: .completeInventory)
            }
        }
        let stopped = Discovery(announced: [], listeners: [])
        #expect(try stopped.verified(for: id, generation: saved, purpose: .completeInventory).isEmpty)
        #expect(try stopped.verified(for: id, generation: saved, purpose: .shutdown).isEmpty)
    }

    @Test func reviewOpensOnlyTheSavedInstallation() async throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appending(path: "TetherTest-Review-\(UUID().uuidString)")
        defer { try? files.removeItem(at: root) }
        let name = "TetherTest-Phone"
        let directory = root.appending(path: "\(name).avd")
        let other = root.appending(path: "other/\(name).avd")
        try files.createDirectory(at: directory, withIntermediateDirectories: true)
        try files.createDirectory(at: other, withIntermediateDirectories: true)
        let pointer = root.appending(path: "\(name).ini")
        for folder in [directory, other] {
            try Data().write(to: folder.appending(path: "config.ini"))
        }
        func guest(_ pid: Int, _ port: Int, in folder: URL) throws -> RunningEmulator {
            try #require(RunningEmulator(fileName: "pid_\(pid).ini", contents: """
                avd.id=\(name)
                avd.dir=\(folder.path)
                port.serial=\(port)
                """))
        }
        let original = try guest(42, 5582, in: directory)
        let saved = try #require(original.avdGeneration)
        let replacement = try guest(43, 5580, in: other)
        var unknown = original
        unknown.avdGeneration = nil
        let scenarios = [
            (original, original, directory, true), (original, replacement, directory, false),
            (replacement, replacement, other, false), (replacement, replacement, directory, false),
            (unknown, unknown, directory, false), (original, original, other, false),
        ]
        for (first, last, installed, permitted) in scenarios {
            try Data("path=\(installed.path)\n".utf8).write(to: pointer)
            let backend = AndroidBackend(sdk: AndroidSDK(root: root, avdHome: root))
            let probes = Mutex<[Int32]>([])
            var scans = 0
            var connections: [Int32] = []
            do {
                let target = try await backend.sessionTarget(
                    for: DeviceID(name), expectedGeneration: saved, discover: {
                        scans += 1
                        return [scans == 1 ? first : last]
                    }, checkBoot: { emulator in
                        probes.withLock { $0.append(emulator.processID) }
                        return true
                    })
                connections.append(target.emulator.processID)
                #expect(target.device.emulatorGeneration == saved)
            } catch is DeviceError {
                #expect(!permitted)
            }
            #expect(connections == (permitted ? [original.processID] : []))
            let canProbe = first == original && installed == directory
            #expect(probes.withLock { $0 } == (canProbe ? [original.processID] : []))
        }
    }

    @Test func aSessionCannotUseAnotherGuestsPortsWithTheListedIdentity() async throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appending(path: "TetherTest-Discovery-\(UUID().uuidString)")
        defer { try? files.removeItem(at: root) }
        let name = "TetherTest-Phone"
        let directory = root.appending(path: "\(name).avd")
        let other = root.appending(path: "other/\(name).avd")
        try files.createDirectory(at: directory, withIntermediateDirectories: true)
        try files.createDirectory(at: other, withIntermediateDirectories: true)
        try Data("path=\(directory.path)\n".utf8).write(to: root.appending(path: "\(name).ini"))
        try Data().write(to: directory.appending(path: "config.ini"))
        func guest(_ pid: Int, _ port: Int, in folder: URL) throws -> RunningEmulator {
            try #require(RunningEmulator(fileName: "pid_\(pid).ini", contents: """
                avd.id=\(name)
                avd.dir=\(folder.path)
                port.serial=\(port)
                """))
        }
        let original = try guest(42, 5582, in: directory)
        let replacement = try guest(43, 5580, in: other)
        let restarted = try guest(44, 5582, in: directory)
        let backend = AndroidBackend(sdk: AndroidSDK(root: root, avdHome: root))
        let id = DeviceID(name)
        // The first inventory sees a booted device. A second guest with the same
        // name may take its place or sort first before the session connects.
        let moved = try guest(42, 5584, in: directory)
        for next in [[replacement, original], [replacement], [restarted], [original, replacement], [moved], []] {
            var scans = 0
            await #expect(throws: DeviceError.self) {
                _ = try await backend.sessionTarget(for: id, discover: {
                    scans += 1
                    return scans == 1 ? [original] : next
                }, checkBoot: { _ in true })
            }
        }
        await #expect(throws: DeviceError.self) {
            var scans = 0
            _ = try await backend.sessionTarget(for: id, discover: {
                scans += 1
                return scans == 1 ? [original, replacement] : [original]
            }, checkBoot: { _ in true })
        }
        let selected = try await backend.sessionTarget(for: id, discover: { [original] }, checkBoot: { _ in true })
        #expect(selected.device.emulatorGeneration == original.avdGeneration)
        #expect(selected.device.emulatorGeneration != nil)
        #expect(selected.emulator == original)
    }

    @Test func anAVDNameDoesNotIdentifyAReplacementOrAnUnrelatedRunningGuest() throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appending(path: "TetherTest-Generation-\(UUID().uuidString)")
        defer { try? files.removeItem(at: root) }
        let folder = root.appending(path: "TetherTest-Phone.avd")
        let name = "TetherTest-Phone"
        try files.createDirectory(at: folder, withIntermediateDirectories: true)
        let avd = AVD(name: name, iniURL: root.appending(path: "\(name).ini"),
                      folderURL: folder, config: [:], systemImageURL: nil)
        func running(from directory: URL) throws -> RunningEmulator {
            try #require(RunningEmulator(fileName: "pid_42.ini", contents: """
                avd.id=\(name)
                avd.dir=\(directory.path)
                port.serial=5582
                """))
        }
        func generation(_ emulator: RunningEmulator?) -> String? {
            AndroidBackend.descriptor(for: avd, emulator: emulator, isBooted: emulator != nil, isStarting: false)
                .emulatorGeneration
        }
        let original = try #require(generation(nil))
        let runningOriginal = try running(from: folder)
        #expect(generation(runningOriginal) == original)
        try Data().write(to: folder.appending(path: "config.ini"))
        #expect(generation(nil) == original)
        #expect(try generation(running(from: root)) == nil)
        try files.moveItem(at: folder, to: root.appending(path: "previous.avd"))
        try files.createDirectory(at: folder, withIntermediateDirectories: false)
        let replacement = try #require(generation(nil))
        #expect(replacement != original)
        #expect(generation(runningOriginal) == nil)
        #expect(try generation(running(from: folder)) == replacement)
    }

    @Test func aFailedDirectoryOrPointerReadIsNotAnEmptyInventory() throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appending(path: "TetherTest-List-\(UUID().uuidString)")
        try files.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: root) }
        let folder = root.appending(path: "avd")
        let sdk = AndroidSDK(root: root, avdHome: folder)
        // A plain file where the directory should be makes the read fail even on a privileged runner.
        try Data().write(to: folder)
        #expect(throws: (any Error).self) { _ = try sdk.avds() }
        try files.removeItem(at: folder)
        try files.createDirectory(at: folder, withIntermediateDirectories: false)
        #expect(try sdk.avds().isEmpty)
        let pointer = folder.appending(path: "TetherTest-Handset.ini")
        // A failed read, even if the name is still present in the directory.
        try files.createDirectory(at: pointer, withIntermediateDirectories: false)
        #expect(throws: (any Error).self) { _ = try sdk.avds() }
        try files.removeItem(at: pointer)
        let avd = folder.appending(path: "TetherTest-Handset.avd")
        try files.createDirectory(at: avd, withIntermediateDirectories: false)
        try "path=\(avd.path)\n".write(to: pointer, atomically: true, encoding: .utf8)
        try "hw.device.name=handset\n".write(to: avd.appending(path: "config.ini"), atomically: true, encoding: .utf8)
        #expect(try sdk.avds().map(\.name) == ["TetherTest-Handset"])
    }

    @Test func unusablePointersLeaveTheOtherAVDsAvailable() throws {
        let files = FileManager.default
        let folder = files.temporaryDirectory.appending(path: "TetherTest-Pointers-\(UUID().uuidString)")
        let avd = folder.appending(path: "TetherTest-Phone.avd")
        try files.createDirectory(at: avd, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: folder) }
        let sdk = AndroidSDK(root: folder, avdHome: folder)
        let backend = AndroidBackend(sdk: sdk)
        let good = folder.appending(path: "TetherTest-Phone.ini")
        let pointer = Data("path=\(avd.path)\n".utf8)
        try pointer.write(to: good)
        let broken = folder.appending(path: "TetherTest-Old.ini")
        for contents in [Data(), Data([0xff, 0xff]), Data("target=android-35\n".utf8),
                         Data("path=\(folder.path)/Old.avd\n".utf8),
                         Data("path=\(folder.path)/Old.avd\npath.rel=\(folder.lastPathComponent)/Old.avd\n".utf8),
                         Data("path=\(good.path)\n".utf8)] {
            try contents.write(to: broken)
            #expect(try backend.listInstalledAVDs(in: sdk).map(\.name) == ["TetherTest-Phone"])
        }
        // An actual I/O error must still leave the previous inventory in place.
        try files.removeItem(at: good)
        try files.createDirectory(at: good, withIntermediateDirectories: false)
        #expect(throws: (any Error).self) { _ = try backend.listInstalledAVDs(in: sdk) }
        try files.removeItem(at: good)
        try pointer.write(to: good)
        #expect(try backend.listInstalledAVDs(in: sdk).map(\.name) == ["TetherTest-Phone"])
        try files.removeItem(at: good)
        #expect(try backend.listInstalledAVDs(in: sdk).isEmpty)
    }

    @Test func aMissingAVDHomeCannotConfirmThatEveryInstalledEmulatorWasDeleted() throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.appending(path: "TetherTest-Mounted-\(UUID().uuidString)")
        let folder = root.appending(path: "avd")
        let sdk = AndroidSDK(root: root, avdHome: folder)
        let backend = AndroidBackend(sdk: sdk)
        defer { try? files.removeItem(at: root) }
        // A fresh SDK need not have any AVD home.
        #expect(try backend.listInstalledAVDs(in: sdk).isEmpty)
        let avd = folder.appending(path: "TetherTest-Mounted.avd")
        try files.createDirectory(at: avd, withIntermediateDirectories: true)
        let pointer = folder.appending(path: "TetherTest-Mounted.ini")
        try "path=\(avd.path)\n".write(to: pointer, atomically: true, encoding: .utf8)
        #expect(try backend.listInstalledAVDs(in: sdk).map(\.name) == ["TetherTest-Mounted"])
        let hidden = root.appending(path: "hidden")
        try files.moveItem(at: folder, to: hidden)
        for _ in 0..<2 { #expect(throws: (any Error).self) { _ = try backend.listInstalledAVDs(in: sdk) } }
        try files.moveItem(at: hidden, to: folder)
        #expect(try backend.listInstalledAVDs(in: sdk).map(\.name) == ["TetherTest-Mounted"])
        try files.removeItem(at: pointer)
        #expect(try backend.listInstalledAVDs(in: sdk).isEmpty)
    }

    @Test func loadsAnAVDThroughItsRelativePath() throws {
        let avdHome = Fixture.url("avd")
        let sdk = AndroidSDK(root: Fixture.url("no-sdk"), avdHome: avdHome)
        let avds = try sdk.avds()
        #expect(avds.map(\.name) == ["TetherTest-Android"])
        let avd = try #require(sdk.avd(named: "TetherTest-Android"))
        #expect(avd.folderURL.lastPathComponent == "TetherTest-Android.avd")
        #expect(avd.displayName == "TetherTest-Android")
        #expect(avd.apiLevel == 29)
        #expect(avd.abi == "arm64-v8a")
        #expect(avd.modelName == "Pixel 5")
        // No SDK there, so the system image is missing.
        #expect(avd.systemImageURL == nil)
    }

    @Test func aMissingImageMakesTheDeviceUnavailable() throws {
        let sdk = AndroidSDK(root: Fixture.url("no-sdk"), avdHome: Fixture.url("avd"))
        let avd = try #require(sdk.avd(named: "TetherTest-Android"))
        let descriptor = AndroidBackend.descriptor(for: avd, emulator: nil, isBooted: false, isStarting: false)
        #expect(descriptor.state == .unavailable)
        #expect(descriptor.platform == .android)
        #expect(descriptor.kind == .emulator)
        #expect(descriptor.osVersion == "10")
    }

    @Test func readsARunningEmulatorsAnnouncement() throws {
        let emulator = try #require(RunningEmulator(fileName: "pid_4242.ini", contents: try Fixture.text("running/pid_4242.ini")))
        #expect(emulator.processID == 4242)
        #expect(emulator.avdName == "TetherTest-Android")
        #expect(emulator.consolePort == 5600)
        #expect(emulator.adbPort == 5601)
        #expect(emulator.grpcPort == 8600)
        #expect(emulator.grpcToken == "dGVzdC10b2tlbi1ub3QtYS1yZWFsLW9uZQ==")
        #expect(emulator.serial == "emulator-5600")
        #expect(!emulator.hasWindow)

        // Modern Android Emulator writes `avd.id` as the filename-safe AVD ID and `avd.name` as
        // the display name with spaces. `RunningEmulator.avdName` must match `<avd.id>.ini` so
        // booting an AVD updates its row instead of creating a duplicate entry without metadata.
        let spaced = """
        avd.id=Pixel_9_Pro_Fold
        avd.name=Pixel 9 Pro Fold
        avd.dir=/Users/tester/.android/avd/Pixel_9_Pro_Fold.avd
        port.serial=5556
        port.adb=5557
        grpc.port=8556
        """
        let fold = try #require(RunningEmulator(fileName: "pid_15352.ini", contents: spaced))
        #expect(fold.avdName == "Pixel_9_Pro_Fold")
        #expect(fold.consolePort == 5556)
        #expect(fold.grpcPort == 8556)
        // Without a command line to go by, it may have a window.
        #expect(fold.hasWindow)

        // When `avd.id` is absent, fall back to the `.avd` folder basename before `avd.name`.
        let dirOnly = """
        avd.name=Pixel 5 API 29 3
        avd.dir=/Users/tester/.android/avd/Pixel_5_API_29_3.avd
        port.serial=5554
        """
        let fallback = try #require(RunningEmulator(fileName: "pid_98431.ini", contents: dirOnly))
        #expect(fallback.avdName == "Pixel_5_API_29_3")
    }

    @Test func findsNoSDKWhereThereIsNone() {
        let home = URL(filePath: "/nonexistent-home", directoryHint: .isDirectory)
        if case .success = AndroidSDK.locate(environment: [:], home: home) { Issue.record("found an SDK where there is none") }
    }

    @Test func saysWhenAVariableNamesAFolderWithoutAnEmulatorAndAnotherSDKIsUsed() throws {
        let fileManager = FileManager.default
        let root = fileManager.temporaryDirectory.appending(path: "tether-sdk-\(UUID().uuidString)", directoryHint: .isDirectory)
        defer { try? fileManager.removeItem(at: root) }
        let empty = root.appending(path: "empty", directoryHint: .isDirectory)
        let home = root.appending(path: "home", directoryHint: .isDirectory)
        let fallback = home.appending(path: "Library/Android/sdk", directoryHint: .isDirectory)
        try fileManager.createDirectory(at: empty, withIntermediateDirectories: true)
        try fileManager.createDirectory(at: fallback.appending(path: "emulator"), withIntermediateDirectories: true)
        let emulator = fallback.appending(path: "emulator/emulator")
        try Data().write(to: emulator)
        try fileManager.setAttributes([.posixPermissions: 0o755], ofItemAtPath: emulator.path)
        let environment = ["ANDROID_HOME": empty.path(percentEncoded: false)]
        let note = try #require(AndroidSDK.ignoredSetting(environment: environment, home: home))
        #expect(note.hasPrefix("ANDROID_HOME names \(empty.path(percentEncoded: false)), which has no emulator"))
        #expect(note.hasSuffix("the Android SDK at \(fallback.path) instead."))
        // Nothing to say when the variable names the SDK in use, when none is set, or when no SDK is found.
        #expect(AndroidSDK.ignoredSetting(environment: ["ANDROID_HOME": fallback.path(percentEncoded: false)], home: home) == nil)
        #expect(AndroidSDK.ignoredSetting(environment: [:], home: home) == nil)
        let nowhere = root.appending(path: "nowhere", directoryHint: .isDirectory)
        #expect(AndroidSDK.ignoredSetting(environment: environment, home: nowhere) == nil)
    }

    /// `tether serve --adb`: the one named, and never another in its place.
    @Test func aNamedAdbIsUsedOrNone() throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "tether-adb-\(UUID().uuidString)", directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: root) }
        let sdk = root.appending(path: "sdk/platform-tools", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: sdk, withIntermediateDirectories: true)
        func program(_ url: URL, _ contents: Data, mode: Int = 0o755) throws {
            try contents.write(to: url)
            try FileManager.default.setAttributes([.posixPermissions: mode], ofItemAtPath: url.path)
        }
        let script = Data("#!/bin/sh\n".utf8)
        let found = sdk.appending(path: "adb"), named = root.appending(path: "adb-named")
        try program(found, script)
        try program(named, script)
        var environment = ["ANDROID_HOME": root.appending(path: "sdk").path, AndroidSDK.adbVariable: named.path]
        #expect(AndroidSDK.locateAdb(environment: environment, home: root)?.path == named.path)
        #expect(AndroidSDK.namedAdbProblem(environment: environment) == nil)

        let foreign = root.appending(path: "adb-foreign")
        var header = Data([0xCF, 0xFA, 0xED, 0xFE])
        #if arch(arm64)
        header.appendLE(UInt32(0x0100_0007))
        #else
        header.appendLE(UInt32(0x0100_000C))
        #endif
        try program(foreign, header)
        let text = root.appending(path: "adb-text")
        try program(text, script, mode: 0o644)
        for wrong in [foreign.path, text.path, root.path, root.appending(path: "nowhere").path, "adb"] {
            environment[AndroidSDK.adbVariable] = wrong
            #expect(AndroidSDK.locateAdb(environment: environment, home: root) == nil, "\(wrong)")
            let problem = try #require(AndroidSDK.namedAdbProblem(environment: environment))
            #expect(!problem.reason.contains(root.path))
        }
        environment[AndroidSDK.adbVariable] = ""
        #expect(AndroidSDK.locateAdb(environment: environment, home: root)?.path == found.path)
        #expect(AndroidSDK.namedAdbProblem(environment: environment) == nil)
    }

    @Test func findsTheRequestedAdbSliceAndHandlesIncompleteHeaders() {
        let arm: UInt32 = 0x0100_000C
        let intel: UInt32 = 0x0100_0007
        for cpu in [intel, arm] {
            var thin = Data([0xCF, 0xFA, 0xED, 0xFE])
            #expect(!AndroidSDK.supportsArchitecture(thin, cpuType: cpu))
            thin.appendLE(cpu)
            #expect(AndroidSDK.supportsArchitecture(thin, cpuType: cpu))
            #expect(!AndroidSDK.supportsArchitecture(thin, cpuType: cpu == arm ? intel : arm))
        }
        for stride in [20, 32] {
            var both = Data([0xCA, 0xFE, 0xBA, stride == 20 ? 0xBE : 0xBF])
            both.appendBE(UInt32(2))
            for cpu in [arm, intel] {
                both.appendBE(cpu)
                both.append(Data(repeating: 0, count: stride - 4))
            }
            #expect(AndroidSDK.supportsArchitecture(both, cpuType: intel))
            #expect(AndroidSDK.supportsArchitecture(both, cpuType: arm))
            #expect(!AndroidSDK.supportsArchitecture(both, cpuType: 7))
            #expect(!AndroidSDK.supportsArchitecture(both.dropLast(), cpuType: arm))
        }
        #expect(AndroidSDK.supportsArchitecture(Data("#!/bin/sh".utf8), cpuType: intel))
    }

    @Test func suggestsAnImageThatRunsNatively() {
        let abi = DeviceCatalog.androidSystemImageABI
        #expect(DeviceCatalog.noAndroidSystemImage.contains(abi))
        #expect(SystemImage(path: "", apiLevel: 35, tag: "", tagDisplay: "", abi: abi).runsNatively)
        let incompatible = abi == "x86_64" ? "arm64-v8a" : "x86_64"
        #expect(!SystemImage(path: "", apiLevel: 35, tag: "", tagDisplay: "", abi: incompatible).runsNatively)
    }

    @Test func systemProperties() throws {
        let properties = AndroidParsing.systemProperties(try Fixture.text("getprop.txt"))
        #expect(properties["ro.build.version.release"] == "10")
        #expect(properties["ro.build.version.sdk"] == "29")
        #expect(properties["sys.boot_completed"] == "1")
        #expect(AndroidParsing.androidVersion(apiLevel: 29) == "10")
        #expect(AndroidParsing.androidVersion(apiLevel: 99) == "API 99")
    }
}

struct DisplayParsingTests {
    @Test func screenSizeAndDensity() throws {
        let text = try Fixture.text("wm-size-density.txt")
        #expect(AndroidParsing.screenSize(text) == CGSize(width: 1080, height: 2340))
        #expect(AndroidParsing.density(text) == 440)
        #expect(AndroidParsing.scale(density: 440) == 2.75)
        // An override is what the screen shows.
        let overridden = "Physical size: 1080x2340\nOverride size: 720x1560\nPhysical density: 440\nOverride density: 320"
        #expect(AndroidParsing.screenSize(overridden) == CGSize(width: 720, height: 1560))
        #expect(AndroidParsing.density(overridden) == 320)
    }

    @Test func rotation() throws {
        #expect(AndroidParsing.displayRotation(try Fixture.text("window-displays-rotation-90.txt")) == 1)
        #expect(AndroidParsing.displayRotation("mRotation=3") == 3)
        #expect(AndroidParsing.displayRotation("SurfaceOrientation: 1") == nil)
        for invalid in ["mRotation=10", "mRotation=4", "mCurrentRotation=ROTATION_360", "mCurrentRotation=ROTATION_45", "mCurrentRotation=ROTATION_90x"] {
            #expect(AndroidParsing.displayRotation(invalid) == nil)
        }
        for orientation in [DeviceOrientation.portrait, .landscapeLeft, .portraitUpsideDown, .landscapeRight] {
            #expect(AndroidParsing.orientation(rotation: AndroidParsing.rotation(for: orientation)) == orientation)
        }
        #expect(AndroidParsing.orientation(rotation: 1) == .landscapeLeft)
    }

    @Test func rotationFollowsTheDeviceWhenALiveScreenAddsADisplay() {
        let device = "  Display: mDisplayId=0 (organized)\n    mRotation=1\n    mCurrentRotation=ROTATION_90\n"
        let mirror = "  Display: mDisplayId=12\n    mRotation=0\n"
        let fixed = mirror + "    mCurrentRotation=ROTATION_0\n"
        #expect(AndroidParsing.displayRotation(mirror + device) == 1)
        #expect(AndroidParsing.displayRotation(fixed + device) == 1)
        #expect(AndroidParsing.displayRotation(device + fixed) == 1)
        let legacy = "Display: mDisplayId=0\n    mRotation=3 mAltOrientation=false\n"
        #expect(AndroidParsing.displayRotation(legacy + fixed) == 3)
        #expect(AndroidParsing.displayRotation(mirror + legacy) == 3)
        #expect(AndroidParsing.displayRotation(legacy + "    mCurrentRotation=ROTATION_180\n") == 2)
    }

    @Test func missingDeviceRotationDoesNotFallBackToAnotherDisplay() {
        let other = "Display: mDisplayId=10\n    mCurrentRotation=ROTATION_0\n"
        #expect(AndroidParsing.displayRotation(other) == nil)
        #expect(AndroidParsing.displayRotation("Display: mDisplayId=0\n" + other) == nil)
        #expect(AndroidParsing.displayRotation(other + "Display: mDisplayId=0\n    mRotation=4") == nil)
    }

    @Test func framesAreTurnedBackToNative() {
        #expect(AndroidDisplay.clockwiseTurnsToNative(emulatorRotation: 0) == 0)
        #expect(AndroidDisplay.clockwiseTurnsToNative(emulatorRotation: 2) == 2)
        let left = AndroidDisplay.clockwiseTurnsToNative(emulatorRotation: 1)
        let right = AndroidDisplay.clockwiseTurnsToNative(emulatorRotation: 3)
        #expect((left + right) % 4 == 0 && left != right)
    }

    @Test func convertsRGBAToBGRAAndTurns() throws {
        // Two pixels side by side: red, then green.
        let rgba: [UInt8] = [255, 0, 0, 255, 0, 255, 0, 255]
        let scratch = UnsafeMutableRawPointer.allocate(byteCount: 64, alignment: 64)
        defer { scratch.deallocate() }

        let wide = try #require(IOSurface.picture(width: 2, height: 1))
        #expect(rgba.withUnsafeBytes { AndroidDisplay.convert($0.baseAddress!, width: 2, height: 1, clockwiseTurns: 0, into: wide, scratch: scratch) })
        #expect(pixels(wide) == [[0, 0, 255, 255], [0, 255, 0, 255]])

        // A quarter turn clockwise puts the left pixel on top.
        let tall = try #require(IOSurface.picture(width: 1, height: 2))
        #expect(rgba.withUnsafeBytes { AndroidDisplay.convert($0.baseAddress!, width: 2, height: 1, clockwiseTurns: 1, into: tall, scratch: scratch) })
        #expect(pixels(tall) == [[0, 0, 255, 255], [0, 255, 0, 255]])
        #expect(rgba.withUnsafeBytes { AndroidDisplay.convert($0.baseAddress!, width: 2, height: 1, clockwiseTurns: 3, into: tall, scratch: scratch) })
        #expect(pixels(tall) == [[0, 255, 0, 255], [0, 0, 255, 255]])

        // A picture of the wrong size is refused.
        #expect(!rgba.withUnsafeBytes { AndroidDisplay.convert($0.baseAddress!, width: 2, height: 1, clockwiseTurns: 0, into: tall, scratch: scratch) })
    }

    private func pixels(_ surface: IOSurface) -> [[UInt8]] {
        surface.lock(options: .readOnly, seed: nil)
        defer { surface.unlock(options: .readOnly, seed: nil) }
        var result: [[UInt8]] = []
        for y in 0..<surface.height {
            for x in 0..<surface.width {
                let pointer = surface.baseAddress.advanced(by: y * surface.bytesPerRow + x * 4).assumingMemoryBound(to: UInt8.self)
                result.append([pointer[0], pointer[1], pointer[2], pointer[3]])
            }
        }
        return result
    }
}

struct AccessibilityTests {
    let portrait = AndroidAccessibility.Geometry(nativePixelSize: CGSize(width: 1080, height: 2340), scale: 2.75, orientation: .portrait)

    @Test func captureNeedsExplicitFocusAndPasswordState() {
        for password in [nil, "unknown", "false", "true"] {
            for focus in [nil, "false", "true"] {
                for role in ["android.widget.EditText", "android.widget.Button"] {
                    var attributes = ["class": role]
                    attributes["password"] = password
                    attributes["focused"] = focus
                    let field = AndroidAccessibility.element(attributes: attributes, geometry: portrait)
                    #expect(field.traits.contains("secure") == (password == "true"))
                    #expect(field.traits.contains("nonSecure") == (role == "android.widget.EditText" && focus == "true" && password == "false"))
                }
            }
        }
    }

    @Test func passwordTextNeverBecomesAnAccessibilityValueOrFallbackLabel() {
        for role in ["android.widget.EditText", "android.widget.TextView", "example.CustomView"] {
            let field = AndroidAccessibility.element(attributes: [
                "class": role, "resource-id": "account", "password": "true", "focused": "true", "text": "private",
            ], geometry: portrait)
            #expect(field.identifier == "account")
            #expect(field.label == nil)
            #expect(field.value == nil)
            #expect(field.traits.contains("secure"))
            #expect(!field.traits.contains("nonSecure"))
        }
    }

    @Test func toggleStateRequiresAnExplicitValueAndKeepsTheLabel() {
        for checked in [nil, "unknown", "true", "false"] {
            var attributes = ["class": "custom.Toggle", "text": "Sound", "selected": "true", "checkable": "true"]
            attributes["checked"] = checked
            let row = AndroidAccessibility.element(attributes: attributes, geometry: portrait)
            #expect(row.label == "Sound")
            #expect(row.traits.contains("selected"))
            #expect(row.traits.contains("checkable"))
            #expect(row.traits.contains("checked") == (checked == "true"))
            #expect(row.value == checked.flatMap { ["true": "1", "false": "0"][$0] })
        }
        let field = AndroidAccessibility.element(attributes: ["class": "android.widget.EditText", "text": "1", "checkable": "true", "checked": "true"], geometry: portrait)
        #expect(!field.traits.contains("checked") && !field.traits.contains("checkable"))
    }


    @Test func sliderPreservesTheReportedValueAndNeverGuessesProgress() {
        var attributes = ["class": "android.widget.SeekBar", "content-desc": "Volume", "text": "42%"]
        let slider = AndroidAccessibility.element(attributes: attributes, geometry: portrait)
        #expect(slider.role == "Slider")
        #expect(slider.label == "Volume")
        #expect(slider.value == "42%")
        attributes.removeValue(forKey: "text")
        #expect(AndroidAccessibility.element(attributes: attributes, geometry: portrait).value == nil)
        attributes["state-description"] = "50%"
        #expect(AndroidAccessibility.element(attributes: attributes, geometry: portrait).value == "50%")
    }

    @Test func leavesOutControlsAViewDrawnInFrontCoversCompletely() throws {
        func tree(_ nodes: String) throws -> UIElement {
            let xml = """
                <?xml version='1.0' encoding='UTF-8' standalone='yes' ?><hierarchy rotation="0">\
                <node class="android.widget.FrameLayout" package="com.example.app" bounds="[0,0][1080,2340]" drawing-order="0">\
                \(nodes)</node></hierarchy>
                """
            return try AndroidAccessibility.tree(fromDump: Data(xml.utf8), geometry: portrait)
        }
        let content = """
            <node class="android.widget.LinearLayout" bounds="[0,0][1080,2340]" drawing-order="1">\
            <node class="android.widget.Button" resource-id="app:id/apply" text="Apply" clickable="true" bounds="[40,200][540,320]" drawing-order="1"/>\
            <node class="android.widget.Button" resource-id="app:id/later" text="Later" clickable="true" bounds="[40,1800][540,1920]" drawing-order="2"/>\
            </node>
            """
        // The root carries the package as its identifier; only the views matter here.
        func ids(_ root: UIElement) -> Set<String> { Set(root.flattened().dropFirst().compactMap(\.identifier)) }

        // A web page laid over the whole screen hides the buttons; its own content stays.
        let page = """
            <node class="android.webkit.WebView" resource-id="app:id/page" bounds="[0,0][1080,2340]" drawing-order="2">\
            <node class="android.widget.Button" resource-id="confirm" text="Confirm" clickable="true" bounds="[40,200][540,320]" drawing-order="0"/>\
            </node>
            """
        #expect(ids(try tree(content + page)) == ["app:id/page", "confirm"])
        // The same page drawn behind the buttons hides nothing.
        let behind = page.replacingOccurrences(of: "drawing-order=\"2\">", with: "drawing-order=\"1\">")
        let later = content.replacingOccurrences(of: "[0,0][1080,2340]\" drawing-order=\"1\"", with: "[0,0][1080,2340]\" drawing-order=\"2\"")
        #expect(ids(try tree(behind + later)) == ["app:id/page", "confirm", "app:id/apply", "app:id/later"])
        // A web page reports no drawing order (0), and Android lists it first. The buttons' parent
        // is numbered 1, so nothing is drawn before it: the page is drawn after, in front.
        let unnumbered = page.replacingOccurrences(of: "drawing-order=\"2\">", with: "drawing-order=\"0\">")
        #expect(ids(try tree(unnumbered + content)) == ["app:id/page", "confirm"])
        // Numbered 2, something unnumbered may be drawn before it: where the page is is unknown.
        #expect(ids(try tree(unnumbered + later)).count == 4)
        // A page over the top half hides only the button it covers completely.
        let half = page.replacingOccurrences(of: "[0,0][1080,2340]", with: "[0,0][1080,1200]")
        #expect(ids(try tree(content + half)) == ["app:id/page", "confirm", "app:id/later"])
        // A view in front that does not take touches lets them through to the buttons.
        let veil = """
            <node class="android.view.View" resource-id="app:id/veil" bounds="[0,0][1080,2340]" drawing-order="2"/>
            """
        #expect(ids(try tree(content + veil)) == ["app:id/veil", "app:id/apply", "app:id/later"])
        // Siblings drawn at the same height, and a read without drawing orders, keep everything.
        let tied = page.replacingOccurrences(of: "drawing-order=\"2\">", with: "drawing-order=\"1\">")
        #expect(ids(try tree(content + tied)).count == 4)
        let unordered = (content + page).replacing(/\sdrawing-order="\d+"/, with: "")
        #expect(ids(try tree(unordered)).count == 4)
    }

    @Test func fillsInTheDrawingOrderAViewLeftOutWhereTheOthersLeaveNoRoomForIt() {
        // Android numbers a parent's children from 1; a web page says 0.
        #expect(AndroidAccessibility.drawingOrders([0, 1]) == [2, 1])
        #expect(AndroidAccessibility.drawingOrders([2, 0, 1, 0]) == [2, 3, 1, 3])
        // A gap below a known number leaves room for the unknown one there.
        #expect(AndroidAccessibility.drawingOrders([0, 2]) == [nil, 2])
        #expect(AndroidAccessibility.drawingOrders([1, 3, 0]) == [1, 3, nil])
        #expect(AndroidAccessibility.drawingOrders([0, 1, 1, 3]) == [nil, 1, 1, 3])
        // Nothing to go by, or nothing to fill in.
        #expect(AndroidAccessibility.drawingOrders([0, 0]) == [0, 0])
        #expect(AndroidAccessibility.drawingOrders([2, 1]) == [2, 1])
        #expect(AndroidAccessibility.drawingOrders([nil, nil]) == [nil, nil])
    }

    @Test func mapsTheSettingsScreen() throws {
        let tree = try AndroidAccessibility.tree(fromDump: try Fixture.data("uiautomator-settings.xml"), geometry: portrait)
        #expect(tree.role == "Application")
        #expect(tree.identifier == "com.android.settings")
        #expect(abs(tree.frame.width - 392.7) < 0.1 && abs(tree.frame.height - 850.9) < 0.1)
        let display = try #require(tree.first { $0.label == "Display" })
        #expect(display.role == "StaticText")
        #expect(display.identifier == "android:id/title")
        #expect(abs(display.frame.minX - 72) < 1 && abs(display.frame.minY - 531) < 1)
        let search = try #require(tree.first { $0.label == "Search settings" })
        #expect(search.frame.width > search.frame.height)
        // Every element sits inside the display.
        let bounds = tree.frame.insetBy(dx: -1, dy: -1)
        #expect(tree.flattened().allSatisfy { bounds.contains($0.frame) })
    }

    @Test func aLandscapeDumpIsTurnedBackToNativePoints() throws {
        // The caller still thinks the screen is portrait; the dump's rotation="1" wins.
        let tree = try AndroidAccessibility.tree(fromDump: try Fixture.data("uiautomator-settings-landscape.xml"), geometry: portrait)
        let search = try #require(tree.first { $0.label == "Search settings" })
        #expect(search.frame.height > search.frame.width)
        let bounds = tree.frame.insetBy(dx: -1, dy: -1)
        #expect(tree.flattened().allSatisfy { bounds.contains($0.frame) })
        // Turned back, the shown top-left corner (status bar side) is at the native right edge.
        let shownTopLeft = AndroidAccessibility.Geometry(
            nativePixelSize: portrait.nativePixelSize, scale: 2.75, orientation: .landscapeLeft
        ).nativePoints(forShownPixels: CGRect(x: 0, y: 0, width: 10, height: 10))
        #expect(shownTopLeft.maxX > 380 || shownTopLeft.minY > 840)
    }

    @Test func xmlFromDumpOutput() throws {
        let xml = try Fixture.text("uiautomator-settings.xml")
        let output = "      mCurrentRotation=ROTATION_0\n" + xml + "\nUI hierchary dumped to: /dev/tty\n"
        let data = try #require(AndroidAccessibility.xml(fromDumpOutput: output))
        #expect(String(decoding: data, as: UTF8.self).hasSuffix("</hierarchy>"))
        #expect(AndroidAccessibility.xml(fromDumpOutput: "ERROR: null root node") == nil)
    }

    @Test func roles() {
        #expect(AndroidAccessibility.role(forClass: "android.widget.Button") == "Button")
        #expect(AndroidAccessibility.role(forClass: "android.widget.TextView") == "StaticText")
        #expect(AndroidAccessibility.role(forClass: "android.widget.TextView", attributes: ["clickable": "true"]) == "Button")
        #expect(AndroidAccessibility.role(forClass: "android.widget.EditText") == "TextField")
        #expect(AndroidAccessibility.role(forClass: "android.widget.EditText", attributes: ["password": "true"]) == "SecureTextField")
        #expect(AndroidAccessibility.role(forClass: "android.widget.Switch") == "Switch")
        #expect(AndroidAccessibility.bounds("[0,63][1080,210]") == CGRect(x: 0, y: 63, width: 1080, height: 147))
    }
}

struct AppParsingTests {
    @Test func packageList() throws {
        let apps = AndroidParsing.packages(try Fixture.text("packages.txt"))
        #expect(apps.count == 174)
        #expect(apps.allSatisfy { $0.isSystemApp })
        let settings = try #require(apps.first { $0.bundleID == "com.android.settings" })
        #expect(settings.version == "29")
        let installed = AndroidParsing.packages("package:/data/app/dev.tether.testapp-1/base.apk=dev.tether.testapp versionCode:1 uid:10123")
        #expect(installed.first?.bundleID == "dev.tether.testapp")
        #expect(installed.first?.version == "1")
        #expect(installed.first?.isSystemApp == false)
    }

    @Test func foregroundAndLaunchActivity() throws {
        #expect(AndroidParsing.foregroundPackage(try Fixture.text("activity-resumed.txt")) == "com.android.settings")
        #expect(AndroidParsing.launchableActivity(try Fixture.text("resolve-activity.txt")) == "com.android.settings/.Settings")
        #expect(AndroidParsing.installFailure("Success\n") == nil)
        #expect(AndroidParsing.installFailure("Failure [INSTALL_FAILED_NO_CERTIFICATES: no signature]") == "INSTALL_FAILED_NO_CERTIFICATES: no signature")
    }

    @Test func aLinkIsViewedAndAnIntentURLIsReadByAm() throws {
        #expect(
            try AndroidParsing.openURLCommand("example://item?a=1&b=2")
                == "am start -a android.intent.action.VIEW -d 'example://item?a=1&b=2'")
        let intent = "intent://item/7#Intent;scheme=example;package=com.example.app;end"
        #expect(
            try AndroidParsing.openURLCommand(intent)
                == "am start -c android.intent.category.BROWSABLE '\(intent)'")
        let app = "android-app://com.example.app/example/item"
        #expect(try AndroidParsing.openURLCommand(app) == "am start -c android.intent.category.BROWSABLE '\(app)'")
    }

    @Test(arguments: [
        "intent:#Intent;component=com.example.app/.Secret;end",
        "intent://x#Intent;scheme=example;SEL;component=com.example.app/.Secret;end",
        "intent:x#action(android.intent.action.CALL)component(com.example.app/.Secret)end",
    ])
    func anIntentURLThatChoosesTheAppItselfIsRefused(url: String) {
        #expect(throws: DeviceError.self) { try AndroidParsing.openURLCommand(url) }
    }

    @Test func amSaysWhyItStartedNothing() {
        let output = """
            Starting: Intent { act=android.intent.action.VIEW dat=example://item }
            Error: Activity not started, unable to resolve Intent { act=android.intent.action.VIEW }
            """
        #expect(
            AndroidParsing.activityStartFailure(output)
                == "Error: Activity not started, unable to resolve Intent { act=android.intent.action.VIEW }")
        #expect(AndroidParsing.activityStartFailure("Starting: Intent { dat=example://Error: }\n") == nil)
        #expect(
            AndroidParsing.activityStartFailure(
                "Warning: Activity not started, intent has been delivered to currently running top-most instance.\n") == nil)
    }
}

struct KeyboardAndProcessParsingTests {
    @Test func theKeyboardIsShownWhenTheInputMethodSaysSo() {
        #expect(AndroidParsing.keyboardShown(inInputMethodDump: "  mInputShown=true\n") == true)
        #expect(AndroidParsing.keyboardShown(inInputMethodDump: "  mInputShown=false\n") == false)
        // The window flags: bit 1 is the keyboard being visible, bit 0 the window being active.
        #expect(AndroidParsing.keyboardShown(inInputMethodDump: "  mImeWindowVis=0x3 mInputShown=false") == true)
        #expect(AndroidParsing.keyboardShown(inInputMethodDump: "  mImeWindowVis=0x1\n") == false)
        #expect(AndroidParsing.keyboardShown(inInputMethodDump: "  mImeWindowVis=0\n") == false)
        #expect(AndroidParsing.keyboardShown(inInputMethodDump: "isInputShown=true") == true)
    }

    @Test func aDumpThatSaysNothingIsNotGuessedAt() {
        #expect(AndroidParsing.keyboardShown(inInputMethodDump: "") == nil)
        #expect(AndroidParsing.keyboardShown(inInputMethodDump: "Input Method Manager Service state:\n") == nil)
    }

    @Test func logWatchRequiresOneExactAppProcessAndAValidListing() throws {
        let listing = "123 1000 system_server\n45 10101 org.notes:ui\n46 10101 org.notes.extra"
        let processes = AndroidLogProcesses(listing: listing)
        #expect(try processes.appProcessID(package: "org.notes", process: "org.notes:ui") == 45)
        #expect(try processes.appProcessID(package: "org.notes", process: "org.notes") == nil)
        #expect(throws: DeviceError.self) { try processes.appProcessID(package: "org.notes", process: "org.notes.extra") }
        for invalid in ["", "123 2000 system_server", listing + "\n47 20101 org.notes:ui"] {
            #expect(throws: DeviceError.self) {
                try AndroidLogProcesses(listing: invalid).appProcessID(package: "org.notes", process: "org.notes:ui")
            }
        }
    }

    @Test func runningPackagesComeFromProcessNames() {
        let output = """
            NAME
            init
            [kworker/0:1]
            /system/bin/logd
            system_server
            com.android.settings
            com.google.android.gms.persistent
            com.google.android.gms:snet
            com.android.settings:remote
            dev.tether.testapp
            """
        #expect(
            AndroidParsing.runningPackages(fromPS: output)
                == ["com.android.settings", "com.google.android.gms.persistent", "com.google.android.gms", "dev.tether.testapp"])
        #expect(AndroidParsing.runningPackages(fromPS: "").isEmpty)
    }
}

struct LogParsingTests {
    private let listing = "PID UID NAME\n  501  1000 system_server\n  700  10101 org.other\n"
    private let lifecycle = """
        1796328033.100 700 700 E org.notes: not the app
        1796328033.101 501 600 I am_proc_start: [0,700,10105,org.notes,activity,org.notes/.Main]
        1796328033.102 700 700 I Notes: opened
        1796328033.103 700 701 E AndroidRuntime: crash
        1796328033.104 501 600 I am_proc_died: [0,700,org.notes,0,2]
        1796328033.105 700 700 E org.notes: stale
        1796328033.106 501 600 I am_proc_start: [0,700,10101,org.other,activity,org.other/.Main]
        1796328033.107 700 700 E org.notes: reused
        1796328033.108 501 600 I am_proc_start: [0,800,10105,org.notes,activity,org.notes/.Main]
        1796328033.109 800 800 E UI: reopened
        """

    @Test func liveAndHistoricalLogsRespectProcessLifetimes() throws {
        let entries = lifecycle.split(separator: "\n").compactMap { AndroidParsing.logEntry($0) }
        try #require(entries.count == 10)
        for level in [LogLevel.info, .error] {
            let filter = LogFilter(process: "org.notes", minimumLevel: level)
            var live = AndroidLogProcesses(listing: listing)
            let observed = entries.compactMap { live.resolve($0, filter: filter) }
            #expect(observed.map(\.message) == (level == .info ? ["opened", "crash", "reopened"] : ["crash", "reopened"]))
            #expect(observed.allSatisfy { $0.process == "org.notes" })
            #expect(observed.last?.category == "UI")
            var history = AndroidLogProcesses(listing: listing + "800 10105 org.notes\n")
            let previous = entries.reversed().compactMap { history.resolve($0, filter: filter, backwards: true) }
            #expect(Array(previous.reversed()) == observed)
        }
    }

    @Test func scopedLogsRequireKnownProcessesAndSystemEvents() throws {
        let filter = LogFilter(process: "org.notes", minimumLevel: .info)
        let unknown = try #require(AndroidParsing.logEntry("1796328033.106 800 800 I org.notes: tag only"))
        for source in [listing, "", "501 10105 system_server", "501 1000 other"] {
            var processes = AndroidLogProcesses(listing: source)
            for event in ["700 700 I am_proc_start: [0,800,10105,org.notes,activity,home]",
                "501 501 I am_proc_start: [0,800,broken,org.notes,activity,home]",
                "501 501 I am_proc_start: [0,800]", "501 501 I am_proc_died: [0,800,org.notes]"] {
                let entry = try #require(AndroidParsing.logEntry(Substring("1796328033.100 \(event)")))
                #expect(processes.resolve(entry, filter: filter) == nil)
                #expect(processes.resolve(unknown, filter: filter) == nil)
            }
            #expect(processes.resolve(unknown, filter: .everything)?.category == "org.notes")
        }
    }

    @Test func lifecycleEventsAreRequestedOnlyForScopedReads() {
        let filter = LogFilter(process: "org.notes", minimumLevel: .fault)
        for live in [true, false] {
            let command = AndroidLogProcesses.command(filter: filter, live: live)
            #expect(command.contains(live ? "-T 1 " : "-d -t 20000 "))
            #expect(command.contains("-b default -b events am_proc_start:I am_proc_died:I"))
            #expect(!command.contains("org.notes"))
            #expect(!AndroidLogProcesses.command(filter: .everything, live: live).contains("events"))
        }
    }

    @Test func epochLines() throws {
        let lines = try Fixture.text("logcat-epoch.txt").split(whereSeparator: \.isNewline).filter { !$0.hasPrefix("---------") }
        let entries = lines.compactMap { AndroidParsing.logEntry($0) }
        #expect(entries.count == lines.count)
        let first = try #require(entries.first)
        #expect(first.dateIsEstimated != true)
        #expect(first.process == "AccessibilityNodeInfoDumper")
        #expect(first.processID == 2961)
        #expect(first.level == .info)
        #expect(abs(first.date.timeIntervalSince1970 - 1_796_328_033.430) < 0.001)
        // "adbd    : text": the padding before the colon is not part of the tag.
        #expect(entries.last?.process == "adbd")
        #expect(entries.filter { $0.level == .notice }.count == 2)
        #expect(entries.filter { $0.level == .debug }.count == 2)
    }

    @Test func threadtimeLines() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        let now = try #require(calendar.date(from: DateComponents(year: 2026, month: 12, day: 4, hour: 12)))
        let lines = try Fixture.text("logcat-threadtime.txt").split(whereSeparator: \.isNewline).filter { !$0.hasPrefix("---------") }
        let entries = lines.compactMap { AndroidParsing.logEntry($0, now: now, calendar: calendar) }
        #expect(entries.count == lines.count)
        let first = try #require(entries.first)
        #expect(first.dateIsEstimated == true)
        #expect(first.process == "Conscrypt")
        #expect(first.processID == 820)
        #expect(first.level == .notice)
        #expect(calendar.dateComponents([.year, .month, .day, .hour, .minute], from: first.date)
            == DateComponents(year: 2026, month: 12, day: 4, hour: 4, minute: 0))
        // A December line read on 1 January belongs to the year before.
        let january = try #require(calendar.date(from: DateComponents(year: 2027, month: 1, day: 1)))
        let old = try #require(AndroidParsing.logEntry(lines[0], now: january, calendar: calendar))
        #expect(calendar.component(.year, from: old.date) == 2026)
    }

    @Test func priorities() {
        #expect(AndroidParsing.logcatPriority(.debug) == "V")
        #expect(AndroidParsing.logcatPriority(.error) == "E")
        #expect(AndroidParsing.logLevel("F") == .fault)
    }

    @Test func dropBoxUsesTheGuestTimeZone() throws {
        let listing = try Fixture.text("dropbox.txt")
        let utc = try #require(TimeZone(secondsFromGMT: 0))
        let east = try #require(TimeZone(secondsFromGMT: 28_800))
        let base = try #require(AndroidParsing.dropboxEntries(listing, timeZone: utc).first)
        let guest = try #require(AndroidParsing.dropboxEntries(listing, timeZone: east).first)
        #expect(base.date.timeIntervalSince(guest.date) == 28_800)
    }

    @Test func dropBox() throws {
        let entries = AndroidParsing.dropboxEntries(try Fixture.text("dropbox.txt"))
        #expect(entries.count == 16)
        #expect(entries.allSatisfy { AndroidParsing.reportKind(dropboxTag: $0.tag) == nil })
        #expect(AndroidParsing.reportKind(dropboxTag: "data_app_crash") == .crash)
        #expect(AndroidParsing.reportKind(dropboxTag: "data_app_native_crash") == .crash)
        #expect(AndroidParsing.reportKind(dropboxTag: "data_app_anr") == .hang)
    }
}

struct SettingsAndInputTests {
    @Test func settings() throws {
        let text = try Fixture.text("uimode-fontscale.txt")
        #expect(AndroidParsing.nightMode(text) == .light)
        #expect(AndroidParsing.nightMode("Night mode: yes") == .dark)
        #expect(AndroidParsing.contentSize(fontScale: 1.0) == .large)
        #expect(AndroidParsing.contentSize(fontScale: 1.15) == .extraLarge)
        for size in ContentSize.allCases {
            #expect(AndroidParsing.contentSize(fontScale: AndroidParsing.fontScale(for: size)) == size)
        }
    }

    @Test func wifiInAirplaneMode() {
        #expect(AndroidParsing.wifiIsOn(status: "Wifi is enabled", setting: "0"))
        #expect(!AndroidParsing.wifiIsOn(status: "Wifi is disabled", setting: "2"))
        // A version without `cmd wifi status` has only the setting: 2 is "on in airplane mode",
        // 1 is what it was before airplane mode turned it off.
        #expect(AndroidParsing.wifiIsOn(status: "", setting: "2"))
        #expect(!AndroidParsing.wifiIsOn(status: nil, setting: "1"))
        #expect(!AndroidParsing.wifiIsOn(status: "cmd: Can't find service: wifi", setting: "null"))
    }

    @Test func keys() {
        #expect(AndroidKey(.home) == .home)
        #expect(AndroidKey(.lock) == .power)
        #expect(AndroidKey(.siri) == .assist)
        #expect(AndroidKey(.appSwitcher) == .appSwitch)
        #expect(AndroidKey(.volumeUp)?.keyCode == 24)
        #expect(AndroidKey(.volumeDown)?.keyCode == 25)
        #expect(AndroidKey.back.keyCode == 4)
        #expect(AndroidKey.appSwitch.keyCode == 187)
        #expect(AndroidParsing.grpcKeyName(for: .home) == "GoHome")
        #expect(AndroidParsing.grpcKeyName(for: .back) == "GoBack")
        #expect(AndroidParsing.grpcKeyName(for: .assist) == nil)
        // Every HardwareButton but the watch's has its own Android key.
        let phoneButtons = HardwareButton.allCases.filter { $0 != .side && $0 != .action }
        #expect(Set(phoneButtons.compactMap { AndroidKey($0) }).count == phoneButtons.count)
        #expect(AndroidKey(.side) == nil)
        #expect(AndroidKey(.action) == nil)
    }

    @Test func textEscaping() {
        #expect(AndroidParsing.inputTextArgument(#"a b&c "d" $HOME"#) == #"a%sb&c%s"d"%s$HOME"#)
        #expect(AndroidParsing.shellQuoted("it's") == "'it'\\''s'")
    }
}

struct WireFormatTests {
    @Test func adbMessageRoundTrip() throws {
        let message = AdbMessage(command: AdbMessage.open, arg0: 7, arg1: 0, payload: Data("shell:ls\0".utf8))
        let data = message.encoded()
        #expect(data.count == 24 + 9)
        let (header, length) = try AdbMessage.header(data.prefix(24))
        #expect(header.command == AdbMessage.open)
        #expect(header.arg0 == 7)
        #expect(length == 9)
        var damaged = data.prefix(24)
        damaged[20] ^= 0xFF
        #expect(throws: (any Error).self) { try AdbMessage.header(damaged) }
    }

    @Test func shellV2Packets() {
        let collector = ShellV2Collector()
        var stream = Data()
        for (id, payload) in [(UInt8(1), Data("out".utf8)), (2, Data("err".utf8)), (3, Data([4]))] {
            stream.append(id)
            stream.appendLE(UInt32(payload.count))
            stream.append(payload)
        }
        // Delivered in awkward pieces.
        collector.consume(stream.prefix(3))
        collector.consume(stream.dropFirst(3).prefix(6))
        collector.consume(stream.dropFirst(9))
        let result = collector.result()
        #expect(result.output == "out")
        #expect(result.errorText == "err")
        #expect(result.exitStatus == 4)
    }

    @Test func protobufImage() {
        var format = ProtoWriter()
        format.varint(1, 1)
        format.message(2) { $0.varint(1, 1) }
        format.varint(3, 2)
        format.varint(4, 1)
        var image = ProtoWriter()
        image.bytes(1, format.data)
        image.bytes(4, Data([1, 2, 3, 4, 5, 6, 7, 8]))
        image.varint(5, 300)
        image.varint(6, 1_796_328_033_430_000)
        let parsed = EmulatorController.Image(image.data)
        #expect(parsed.format == .rgba8888)
        #expect(parsed.rotation == 1)
        #expect(parsed.width == 2 && parsed.height == 1)
        #expect(parsed.pixels.count == 8)
        #expect(parsed.sequence == 300)
        #expect(parsed.timestampMicroseconds == 1_796_328_033_430_000)
        #expect(EmulatorController.imageFormatRequest(.rgba8888) == Data([0x08, 0x01]))
    }
}
