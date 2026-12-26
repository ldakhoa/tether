import Foundation
import Synchronization
import Testing
import TetherCore
import TetherSimulatorBridge

@testable import TetherSimulator

struct SimulatorDeviceSetTests {
    @Test func sharedCustomSetsExcludeWorkersAndRespectPendingCleanup() throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let directory = root.appending(path: "Devices")
        let alias = root.appending(path: "alias")
        try manager.createDirectory(at: directory, withIntermediateDirectories: false)
        try manager.createSymbolicLink(at: alias, withDestinationURL: directory)
        let fd = open(directory.path, O_RDONLY | O_DIRECTORY | O_CLOEXEC)
        try #require(fd >= 0)
        defer { close(fd) }
        try withExtendedLifetime(SharedSimulatorSet(directory: alias)) { _ in
            _ = try SharedSimulatorSet(directory: directory)
            #expect(flock(fd, LOCK_EX | LOCK_NB) == -1)
        }
        try #require(flock(fd, LOCK_EX | LOCK_NB) == 0)
        #expect(throws: SetupFailure.self) { try SharedSimulatorSet(directory: alias) }
        try #require(flock(fd, LOCK_UN) == 0)
        let pending = directory.appending(path: ".tether-pending")
        try manager.createDirectory(at: pending, withIntermediateDirectories: false)
        #expect(throws: SetupFailure.self) { try SharedSimulatorSet(directory: directory) }
        try manager.removeItem(at: pending)
        try manager.createSymbolicLink(at: pending, withDestinationURL: root.appending(path: "missing"))
        #expect(throws: SetupFailure.self) { try SharedSimulatorSet(directory: alias) }
        try manager.removeItem(at: pending)
        _ = try SharedSimulatorSet(directory: directory)
    }

    @Test func simctlAddsTheDeviceSetBeforeTheCommand() async throws {
        let developer = URL(filePath: "/Applications/Test Xcode.app/Contents/Developer")
        let path = URL(filePath: "/Users/someone/Device Sets/Testing")
        let simctl = Simctl(developerDirectory: developer, deviceSetPath: path) { executable, arguments, environment, timeout in
            #expect(executable.lastPathComponent == "xcrun")
            #expect(arguments == ["simctl", "--set", path.path, "list", "-j"])
            #expect(environment == ["DEVELOPER_DIR": developer.path, "TEST": "1"])
            #expect(timeout == .seconds(6))
            return ProcessOutput(status: 0, standardOutput: "{}", standardError: "")
        }
        let output = try await simctl.run(["list", "-j"], environment: ["TEST": "1", "DEVELOPER_DIR": "/wrong"], timeout: .seconds(6))
        #expect(output.standardOutput == "{}")
        #expect(Simctl(developerDirectory: developer).xcrunArguments(["list"]) == ["simctl", "list"])
    }

    @Test func explicitPathWinsAndEmptyEnvironmentUsesDefault() throws {
        let directory = FileManager.default.temporaryDirectory
        let variable = "TETHER_SIM_DEVICE_SET"
        #expect(try SimulatorBackend.resolveDeviceSetPath(override: nil, environment: [:]) == nil)
        #expect(try SimulatorBackend.resolveDeviceSetPath(override: nil, environment: [variable: ""]) == nil)
        #expect(
            try SimulatorBackend.resolveDeviceSetPath(override: nil, environment: [variable: directory.path])
                == directory.standardizedFileURL)
        #expect(
            try SimulatorBackend.resolveDeviceSetPath(override: directory, environment: [variable: "/missing-device-set"])
                == directory.standardizedFileURL)
    }

    @Test func sharedBootReportsOnlyStagesActuallyReached() async throws {
        let stages = Mutex<[SimulatorBootStage]>([])
        let missing = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        let backend = SimulatorBackend(deviceSetPath: missing, sharedBootStage: { stage in
            stages.withLock { $0.append(stage) }
        })
        _ = await backend.availability()
        #expect(stages.withLock { $0.isEmpty })
        await #expect(throws: (any Error).self) {
            try await backend.boot(DeviceID(UUID().uuidString))
        }
        #expect(stages.withLock { $0 } == [.starting])
    }

    @Test func missingAndNonDirectoryPathsFailBeforeOpeningXcode() async throws {
        let file = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try Data().write(to: file)
        defer { try? FileManager.default.removeItem(at: file) }
        for invalid in [file, file.appendingPathExtension("missing")] {
            let failure = try #require(throws: SetupFailure.self) {
                try SimulatorBackend.resolveDeviceSetPath(override: nil, environment: ["TETHER_SIM_DEVICE_SET": invalid.path])
            }
            #expect(failure.reason.contains(invalid.path))
            #expect(failure.recovery?.contains("TETHER_SIM_DEVICE_SET") == true)
            #expect(await SimulatorBackend(deviceSetPath: invalid).availability() == .unavailable(reason: failure.reason, recovery: failure.recovery))
        }
    }
}

struct StoppedSimulatorTests {
    private let source = DeviceDescriptor(
        id: "00000000-0000-0000-0000-00000000A001", name: "Test iPhone", kind: .simulator, platform: .iOS,
        osVersion: "26.3", modelName: "iPhone 17", state: .shutdown, backendID: "simulator")

    @Test(arguments: [false, true])
    func cloneAndEraseStayInTheSelectedDeviceSet(customSet: Bool) async throws {
        let set = customSet ? URL(filePath: "/Users/someone/Device Sets/Testing") : nil
        let simulator = try StoppedSimulator(source.id, in: [source])
        let copy = "00000000-0000-0000-0000-00000000A002"
        let prefix = ["simctl"] + (set.map { ["--set", $0.path] } ?? [])
        let clone = prefix + ["clone", source.id.rawValue, "Test Copy"] + (set.map { [$0.path] } ?? [])
        let erase = prefix + ["erase", source.id.rawValue]
        let calls = Mutex<[[String]]>([])
        let simctl = Simctl(developerDirectory: FileManager.default.temporaryDirectory, deviceSetPath: set) { _, arguments, _, _ in
            calls.withLock { $0.append(arguments) }
            return ProcessOutput(status: 0, standardOutput: "\(copy)\n", standardError: "")
        }
        #expect(try await simulator.clone(name: "  Test Copy  ", using: simctl) == copy)
        try await simulator.erase(using: simctl)
        #expect(calls.withLock { $0 } == [clone, erase])
    }

    /// The set after `--set` is the source's, the last argument the one the copy is made in.
    @Test func aSavedSimulatorIsClonedFromItsOwnSetIntoAnother() async throws {
        let from = URL(filePath: "/Users/someone/worker/FleetSeed")
        let into = URL(filePath: "/Users/someone/worker/FleetDevices")
        let calls = Mutex<[[String]]>([])
        let id = source.id.rawValue
        let answer = Mutex("00000000-0000-0000-0000-00000000A002")
        let simctl = Simctl(developerDirectory: FileManager.default.temporaryDirectory, deviceSetPath: into) { _, arguments, _, _ in
            calls.withLock { $0.append(arguments) }
            return ProcessOutput(status: 0, standardOutput: answer.withLock { $0 } + "\n", standardError: "")
        }
        let made = try await simctl.using(deviceSet: from).clone(id, name: "Worker", into: into, timeout: .seconds(5), operation: "to copy")
        #expect(made == "00000000-0000-0000-0000-00000000A002")
        #expect(calls.withLock { $0 } == [["simctl", "--set", from.path, "clone", id, "Worker", into.path]])
        answer.withLock { $0 = id }
        await #expect(throws: DeviceError.self) {
            try await simctl.using(deviceSet: from).clone(id, name: "Worker", into: into, timeout: .seconds(5), operation: "to copy")
        }
    }

    @Test func requiresAShutDownSimulatorFromTheCurrentSet() {
        #expect(throws: DeviceError.self) { try StoppedSimulator(source.id, in: []) }
        #expect(throws: DeviceError.self) { try StoppedSimulator("all", in: [source]) }
        for state in DeviceState.allCases where state != .shutdown {
            var changed = source
            changed.state = state
            #expect(throws: DeviceError.self) { try StoppedSimulator(changed.id, in: [changed]) }
        }
        for kind in [DeviceKind.emulator, .physical] {
            var other = source
            other.kind = kind
            #expect(throws: DeviceError.self) { try StoppedSimulator(other.id, in: [other]) }
        }
    }

    @Test func refusesBadNamesOrMissingCloneIDsAndReportsEraseFailures() async throws {
        let simulator = try StoppedSimulator(source.id, in: [source])
        let id = source.id.rawValue
        let simctl = Simctl(developerDirectory: FileManager.default.temporaryDirectory) { _, arguments, _, _ in
            if arguments.contains("erase") {
                return ProcessOutput(status: 1, standardOutput: "", standardError: "Simulator is busy.")
            }
            #expect(arguments == ["simctl", "clone", id, "Copy"])
            return ProcessOutput(status: 0, standardOutput: id, standardError: "")
        }
        for name in ["  ", "Two\nLines", "Copy"] {
            await #expect(throws: DeviceError.self) { try await simulator.clone(name: name, using: simctl) }
        }
        await #expect(throws: DeviceError.operationFailed("Failed to erase Test iPhone: Simulator is busy.")) {
            try await simulator.erase(using: simctl)
        }
    }
}

struct SimulatorDebugControlsTests {
    @Test func debugNamesAreStableAndCodable() throws {
        let options = SimulatorCADebugOption.allCases
        #expect(options.map(\.rawValue) == [
            "debug_color_blended", "debug_color_copies", "debug_color_misaligned", "debug_color_offscreen", "debug_slow_animations",
        ])
        #expect(try JSONDecoder().decode([SimulatorCADebugOption].self, from: JSONEncoder().encode(options)) == options)
    }

    @Test func overlaysPassTheOptionToTheBridgeAndMapMissingSelectors() async {
        let simctl = Simctl(developerDirectory: FileManager.default.temporaryDirectory) { _, _, _, _ in
            Issue.record("An overlay should use the bridge.")
            return ProcessOutput(status: 1, standardOutput: "", standardError: "")
        }
        await #expect(throws: DeviceError.unsupported("setting a Core Animation debug overlay with this version of Xcode (missing selector)")) {
            try await SimulatorDebugControls.set(.colorOffscreen, enabled: false, udid: "test-device", simctl: simctl) { option, enabled in
                #expect(option == "debug_color_offscreen")
                #expect(!enabled)
                throw NSError(domain: TSBErrorDomain, code: TSBError.Code.apiMismatch.rawValue, userInfo: [
                    NSLocalizedDescriptionKey: "missing selector",
                ])
            }
        }
    }

    @Test func memoryWarningMapsBridgeFailures() async {
        await #expect(throws: DeviceError.operationFailed("Guest did not answer.")) {
            try await SimulatorDebugControls.perform("simulating a memory warning") {
                throw NSError(domain: TSBErrorDomain, code: TSBError.Code.operationFailed.rawValue, userInfo: [
                    NSLocalizedDescriptionKey: "Guest did not answer.",
                ])
            }
        }
    }

    @Test(arguments: [true, false])
    func slowAnimationsSetAndPostTheGuestNotification(enabled: Bool) async throws {
        let name = "com.apple.UIKit.SimulatorSlowMotionAnimationState"
        let simctl = Simctl(developerDirectory: FileManager.default.temporaryDirectory) { _, arguments, _, _ in
            #expect(arguments == ["simctl", "spawn", "test-device", "notifyutil", "-s", name, enabled ? "1" : "0", "-p", name])
            return ProcessOutput(status: 0, standardOutput: "", standardError: "")
        }
        try await SimulatorDebugControls.set(.slowAnimations, enabled: enabled, udid: "test-device", simctl: simctl) { _, _ in
            Issue.record("Slow animations should use UIKit's guest notification.")
        }
    }
}

struct SimulatorMediaTests {
    @Test func refusesMediaInTheSandboxBeforeOpeningFilesOrCallingSimctl() async throws {
        let folder = FileManager.default.temporaryDirectory
        let simctl = Simctl(developerDirectory: folder) { _, _, _, _ in
            Issue.record("A sandboxed import must never reach Photos.")
            return ProcessOutput(status: 0, standardOutput: "", standardError: "")
        }
        await #expect(throws: DeviceError.unsupported("importing media in the simulator sandbox")) {
            try await SimulatorMedia.add([folder.appending(path: "missing.jpg")], to: "test-device", using: simctl, sandboxed: true)
        }
    }

    @Test func sendsImageAndVideoPathsTogetherAndReportsSimctlErrors() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let files = [folder.appending(path: "A photo.PNG"), folder.appending(path: "狮子.mov")]
        for file in files { try Data().write(to: file) }
        let results = Mutex([Int32(0), Int32(1)])
        let simctl = Simctl(developerDirectory: folder, deviceSetPath: folder) { _, arguments, _, _ in
            #expect(arguments == ["simctl", "--set", folder.path, "addmedia", "test-device"] + files.map(\.path))
            return ProcessOutput(status: results.withLock { $0.removeFirst() }, standardOutput: "", standardError: "Invalid movie.")
        }
        try await SimulatorMedia.add(files, to: "test-device", using: simctl)
        await #expect(throws: DeviceError.operationFailed("Failed to add media to the simulator: Invalid movie.")) {
            try await SimulatorMedia.add(files, to: "test-device", using: simctl)
        }
    }

    @Test func refusesEmptyMissingRemoteNonMediaAndDirectoryInputsBeforeImporting() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "\(UUID().uuidString).png", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let vcard = folder.appending(path: "Contact.vcf")
        let good = folder.appending(path: "Photo.jpg")
        try Data().write(to: vcard)
        try Data().write(to: good)
        let simctl = Simctl(developerDirectory: folder) { _, _, _, _ in
            Issue.record("All files must pass validation before calling simctl.")
            return ProcessOutput(status: 0, standardOutput: "", standardError: "")
        }
        let remote = try #require(URL(string: "https://example.com/photo.jpg"))
        let missing = folder.appending(path: "Missing.png")
        for files in [[], [good, missing], [vcard], [folder], [remote]] {
            await #expect(throws: DeviceError.self) { try await SimulatorMedia.add(files, to: "test-device", using: simctl) }
        }
    }
}

/// Before any angle is known, an unfold from the cover starts at the closed angle and a fold from
/// the inner display at the open angle, so the guest sees the hinge move all the way.
@Test func aHingeEaseStartsFromTheLastAngleOrTheScreenShownBeforeTheFold() {
    var unknown = SimulatorSession.HingeReading()
    let opening = unknown.beginEase(to: 180, showingInner: false)
    #expect(opening.value == 0)
    #expect(unknown.activeEases == 1)
    var first = opening
    first.step(1.0 / 60)
    #expect(first.value > 0 && first.value < 20)
    var unknownOpen = SimulatorSession.HingeReading()
    #expect(unknownOpen.beginEase(to: 0, showingInner: true).value == 180)

    var known = SimulatorSession.HingeReading(angle: 75, velocity: -40)
    let resumed = known.beginEase(to: 180, showingInner: false)
    #expect(resumed.value == 75)
    #expect(resumed.velocity == -40)
}

@Test func externalHingeReadingsRespectLocalEasing() {
    var reading = SimulatorSession.HingeReading()
    reading.acceptExternalAngle(61.5)
    #expect(reading.angle == 61.5)
    reading.activeEases = 1
    reading.acceptExternalAngle(90)
    #expect(reading.angle == 61.5)
    reading.activeEases = 0
    reading.velocity = 10
    reading.acceptExternalAngle(123)
    #expect(reading.angle == 123)
    #expect(reading.velocity == 0)
    let posture = SimulatorSession.postureState(screenName: "primary", hingeAngle: reading.angle,
                                                canSetHinge: true, angleIsExternal: reading.isExternal)
    #expect(posture.hingeAngle == 123)
}
