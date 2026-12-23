import Foundation
import Security
import Testing
import TetherCore
@testable import TetherAndroid

struct OwnedEmulatorTests {
    @Test func aConsolePortIsKeptFromTheNextEmulatorThatStarts() throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: folder) }
        var first = EmulatorPortLock(console: 5600, folder: folder)
        #expect(first != nil)
        #expect(EmulatorPortLock(console: 5600, folder: folder) == nil)
        #expect(EmulatorPortLock(console: 5602, folder: folder) != nil)
        first = nil
        #expect(EmulatorPortLock(console: 5600, folder: folder) != nil)
    }

    @Test func privateWorkerFilesAreNotDeveloperDevices() async throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appending(path: UUID().uuidString)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let sdk = AndroidSDK(root: root, avdHome: root)
        let backend = AndroidBackend(sdk: sdk)
        let name = "Fleet-CI-" + UUID().uuidString
        let folder = root.appending(path: name + ".avd", directoryHint: .isDirectory)
        try manager.createDirectory(at: folder, withIntermediateDirectories: false)
        try "path=\(folder.path)".write(to: root.appending(path: name + ".ini"), atomically: true, encoding: .utf8)
        #expect(sdk.avd(named: name) != nil)
        try "path=\(folder.path)".write(to: root.appending(path: "alias.ini"), atomically: true, encoding: .utf8)
        let link = root.appending(path: "linked.avd")
        try manager.createSymbolicLink(at: link, withDestinationURL: folder)
        try "path=\(link.path)".write(to: root.appending(path: "linked.ini"), atomically: true, encoding: .utf8)
        for id in [DeviceID(name), DeviceID("alias"), DeviceID("linked")] {
            #expect(await backend.deviceFolder(id) == nil)
            await #expect(throws: DeviceError.self) { try await backend.renameDevice(id, to: "changed") }
            await #expect(throws: DeviceError.self) { try await backend.deleteDevice(id) }
        }
        await #expect(throws: DeviceError.self) { try await backend.openAndroidSession(for: DeviceID(name)) }
        await #expect(throws: DeviceError.self) { try await backend.shutdown(DeviceID(name)) }
        #expect(manager.fileExists(atPath: folder.path))
        #expect(!manager.fileExists(atPath: folder.appending(path: "config.ini").path))
    }

    @Test func sharedDiscoveryOmitsOnlyReservedWorkerIDs() throws {
        let id = UUID().uuidString
        let names = ["Fleet-CI-" + id, "fleet-ci-" + id.lowercased(), "TetherTest-Fleet-CI-" + id,
                     "Fleet-CI-Developer", "TetherTest-Phone", id]
        let rows = try names.map { name in
            try #require(RunningEmulator(fileName: "pid_121.ini", contents: """
                avd.id=\(name)
                port.serial=5554
                port.adb=5555
                """))
        }
        #expect(AndroidBackend.sharedEmulators(rows).map(\.avdName) == Array(names.suffix(3)))
    }

    /// The emulator writes its announcement and reads the adb key where its environment says.
    /// Tether must look in the same places, or the guest ends itself as abandoned.
    @Test func theEmulatorUsesTheHomeAndTheKeyTetherUses() {
        let sdk = AndroidSDK(root: URL(filePath: "/sdk"), avdHome: URL(filePath: "/private/avds"))
        let given = ["HOME": "/somewhere/else", "PATH": "/usr/bin", "SECRET": "x"]
        let home = URL.homeDirectory.path
        let shared = AndroidBackend.launchEnvironment(sdk: sdk, from: given)
        #expect(shared["HOME"] == home)
        #expect(shared["SECRET"] == "x")
        let temporary = URL(filePath: "/private/tmp/own")
        let keys = URL(filePath: "/private/tmp/own/android")
        let own = DedicatedEmulator.launchEnvironment(sdk: sdk, temporary: temporary, keys: keys, from: given)
        // No adb server is told of it, and no other emulator's Wi-Fi is found.
        #expect(own == [
            "HOME": home, "PATH": "/usr/bin", "ANDROID_AVD_HOME": "/private/avds", "ANDROID_SDK_ROOT": "/sdk",
            "TMPDIR": "/private/tmp/own", "ANDROID_ADB_SERVER_PORT": "1",
            "ANDROID_EMULATOR_HOME": "/private/tmp/own/android", "ANDROID_USER_HOME": "/private/tmp/own/android",
        ])
        #expect(AndroidSDK.discoveryDirectories(environment: own).first?.path.hasPrefix(home + "/") == true)
        let moved = DedicatedEmulator.launchEnvironment(
            sdk: sdk, temporary: temporary, keys: keys, from: ["ANDROID_SDK_HOME": "/keys"])
        #expect(moved == own.filter { $0.key != "PATH" })
        #expect(AdbKey.defaultURL(environment: ["ANDROID_SDK_HOME": "/keys"]).path == "/keys/.android/adbkey")
        #expect(AdbKey.defaultURL(environment: own).path == "/private/tmp/own/android/adbkey")
    }

    /// What signs for one worker's emulator is worth nothing at another, nor at a device that
    /// trusts this Mac's key.
    @Test func eachWorkersEmulatorHasAnAdbKeyOfItsOwn() throws {
        let names = (0..<2).map { _ in "Fleet-CI-" + UUID().uuidString }
        defer { for name in names { try? FileManager.default.removeItem(at: WorkerAdbKey.folder(emulator: name)) } }
        let token = Data(repeating: 7, count: 20)
        // None before the emulator is started, and never this Mac's instead.
        for name in names { #expect(EmulatorAdb.sign(token: token, for: DeviceID(name)) == nil) }
        for name in names { try WorkerAdbKey.prepare(emulator: name, imageTag: "google_apis") }
        func accepts(_ name: String, _ signature: Data) throws -> Bool {
            let key = try #require(SecKeyCopyPublicKey(AdbKey.load(emulator: name).privateKey))
            return SecKeyVerifySignature(
                key, .rsaSignatureDigestPKCS1v15SHA1, token as CFData, signature as CFData, nil)
        }
        for name in names {
            let signature = try #require(EmulatorAdb.sign(token: token, for: DeviceID(name)))
            for other in names { #expect(try accepts(other, signature) == (other == name)) }
            let mode = try FileManager.default.attributesOfItem(atPath: WorkerAdbKey.file(emulator: name).path)
            #expect(mode[.posixPermissions] as? Int == 0o600)
        }
        #expect(EmulatorAdb.sign(token: Data(repeating: 7, count: 19), for: DeviceID(names[0])) == nil)
        // A slot's next emulator does not get the key of the one before.
        let first = try #require(EmulatorAdb.sign(token: token, for: DeviceID(names[0])))
        try WorkerAdbKey.prepare(emulator: names[0], imageTag: nil)
        #expect(try !accepts(names[0], first))
    }

    @Test func aPlayStoreImageKeepsTheKeyOfThisMac() throws {
        let name = "Fleet-CI-" + UUID().uuidString
        let shared = FileManager.default.temporaryDirectory.appending(path: "tether-key-" + UUID().uuidString)
        defer {
            try? FileManager.default.removeItem(at: WorkerAdbKey.folder(emulator: name))
            try? FileManager.default.removeItem(at: shared)
        }
        // This Mac has none yet: the emulator gets one that Tether knows.
        try WorkerAdbKey.prepare(emulator: name, imageTag: "google_apis_playstore", shared: shared)
        #expect(EmulatorAdb.sign(token: Data(count: 20), for: DeviceID(name)) != nil)
        try WorkerAdbKey.newKey().write(to: shared, atomically: true, encoding: .utf8)
        try WorkerAdbKey.prepare(emulator: name, imageTag: "google_apis_playstore", shared: shared)
        #expect(try String(contentsOf: WorkerAdbKey.file(emulator: name), encoding: .utf8)
            == String(contentsOf: shared, encoding: .utf8))
    }

    @Test func theSandboxOpensOnlyTheNamedPortsOfThisMac() throws {
        let isolation = EmulatorIsolation.ports(console: 5600)
        let arguments = isolation.arguments(emulator: URL(filePath: "/sdk/emulator/emulator"), ["-avd", "x"])
        #expect(arguments.first == "-p")
        #expect(Array(arguments.dropFirst(2)) == [
            "/sdk/emulator/emulator", "-avd", "x", "-modem-simulator-port", "9600", "-qemu", "-no-reboot",
        ])
        let denied = try #require(isolation.profile.range(of: "(deny network-outbound (remote ip6 \"*:*\"))"))
        // The last rule that matches decides.
        let opened = isolation.profile[denied.upperBound...]
        #expect(opened.components(separatedBy: "(allow network-outbound").count == 5)
        for port in [9600, 9601, 8081, 53] { #expect(opened.contains("\"localhost:\(port)\"")) }
        for port in AndroidToolPorts.consoles.lowerBound...AndroidToolPorts.workerConsoles.upperBound + 1 {
            #expect(!opened.contains(":\(port)\""))
        }
    }

    @Test func theSandboxRefusesEveryWayToWriteThisMac() async throws {
        let listeners = try (0..<2).map { _ in try #require(Listener(port: 0)) }
        defer { listeners.forEach { $0.stop() } }
        let (open, closed) = (Int(listeners[0].port), Int(listeners[1].port))
        let profile = EmulatorIsolation(modemPort: open, proxyPort: open).profile
        func reaches(_ host: String, _ port: Int, sandbox: Bool) async throws -> Bool {
            let connect = ["/usr/bin/nc", "-z", "-w", "5", host, String(port)]
            let command = sandbox ? [EmulatorIsolation.sandbox.path, "-p", profile] + connect : connect
            let process = Process()
            process.executableURL = URL(filePath: command[0])
            process.arguments = Array(command.dropFirst())
            process.standardError = FileHandle.nullDevice
            return try await withCheckedThrowingContinuation { ended in
                process.terminationHandler = { ended.resume(returning: $0.terminationStatus == 0) }
                do { try process.run() } catch { ended.resume(throwing: error) }
            }
        }
        for host in ["127.0.0.1", "0.0.0.0", "::1", "::ffff:127.0.0.1", "::ffff:0.0.0.0"] {
            #expect(try await reaches(host, closed, sandbox: false), "\(host) without a sandbox")
            #expect(try await !reaches(host, closed, sandbox: true), "\(host)")
        }
        for host in ["127.0.0.1", "::1"] {
            #expect(try await reaches(host, open, sandbox: true), "\(host) on a port of its own")
        }
    }

    @Test func aGuestIsClosedOnlyWhenItSaysSo() {
        #expect(EmulatorIsolation.isClosed(output: "closed\n"))
        #expect(EmulatorIsolation.isClosed(output: "asks for a key\r\n"))
        #expect(!EmulatorIsolation.isClosed(output: ""))
        #expect(!EmulatorIsolation.isClosed(output: "iptables: No chain/target/match by that name.\n"))
    }

    @Test func theAppBehindBluetoothIsTurnedOffAndNoOther() throws {
        func disabled(_ services: String) throws -> String {
            let process = Process()
            let output = Pipe()
            process.executableURL = URL(filePath: "/bin/sh")
            process.arguments = [
                "-c",
                "cmd() { printf '\(services)'; }; pm() { echo \"$*\" >&3; }; "
                    + "exec 3>&1; \(EmulatorIsolation.turnBluetoothOff); echo next",
            ]
            process.standardOutput = output
            try process.run()
            let data = output.fileHandleForReading.readDataToEndOfFile()
            process.waitUntilExit()
            return String(decoding: data, as: UTF8.self)
        }
        let service = "    com.example.radio/com.android.bluetooth.btservice.AdapterService"
        #expect(
            try disabled("1 services found:\\n  Service #0:\\n    match=0x108000\\n\(service)\\n")
                == "disable-user --user 0 com.example.radio\nnext\n")
        #expect(try disabled("No services found\\n") == "next\n")
    }

    @Test func validatesEveryEndpointAndTheWorkerProcess() throws {
        let row = try #require(RunningEmulator(fileName: "pid_121.ini", contents: """
            avd.id=Fleet-Example
            port.serial=5554
            port.adb=5555
            grpc.port=8554
            grpc.token=test-only
            cmdline=emulator -no-window
            """))
        let ports = AndroidBackend.LaunchPorts(console: 5554, grpc: 8554)
        func matches(_ candidate: RunningEmulator, without port: Int? = nil) -> Bool {
            OwnedEmulator.matches(candidate, name: "Fleet-Example", pid: 121, ports: ports,
                                  listeners: Set(ports.all.filter { $0 != port }))
        }
        #expect(matches(row))
        for port in ports.all { #expect(!matches(row, without: port)) }
        var other = row
        other.processID = 122
        #expect(!matches(other))
        other = row
        other.avdName = "Developer"
        #expect(!matches(other))
        other = row
        other.hasWindow = true
        #expect(!matches(other))
        other = row
        other.grpcToken = ""
        #expect(!matches(other))
        other = row
        other.grpcPort = 8556
        #expect(!matches(other))
        other = row
        other.adbPort = 5557
        #expect(!matches(other))
        other = row
        other.consolePort = 5556
        #expect(!matches(other))
    }
}

@Suite(.enabled(if: ProcessInfo.processInfo.environment["TETHER_TEST_OWNED_AVD"] == "1"))
struct DedicatedEmulatorLiveTests {
    @Test func startsConnectsAndStopsOnlyItsChild() async throws {
        let env = ProcessInfo.processInfo.environment
        try #require(env["TETHER_SIM_HELD"] == "1" && env["TETHER_ISOLATED_TEST_DEVICES"] == "1")
        let name = try #require(env["TETHER_EMULATOR_AVD"])
        try #require(name.hasPrefix("TetherTest-Fleet-CI-") && env["TETHER_EMULATOR_PID"] == nil)
        let home = URL(filePath: try #require(env["ANDROID_AVD_HOME"]), directoryHint: .isDirectory)
        let sdk = try DedicatedEmulator.privateSDK(home: home)
        let avd = try #require(sdk.avd(named: name))
        let device = AndroidBackend.descriptor(for: avd, emulator: nil, isBooted: false, isStarting: false)
        let child = try DedicatedEmulator(sdk: sdk, device: device, idleSeconds: 30)
        do {
            try await child.waitForBoot(timeout: .seconds(120))
            try child.verify()
            let inventory = AndroidSDK.runningEmulators()
            try #require(inventory.contains { $0.avdName == name })
            #expect(!AndroidBackend.sharedEmulators(inventory).contains { $0.avdName == name })
            let shared = AndroidBackend(sdk: sdk)
            await #expect(throws: DeviceError.self) { try await shared.openAndroidSession(for: device.id) }
            await #expect(throws: DeviceError.self) { try await shared.shutdown(device.id) }
            try child.verify()
            #expect(throws: (any Error).self) { try DedicatedEmulator(sdk: sdk, device: device) }
            let session = try await child.openSession()
            #expect(session.device.id == device.id)
            await session.invalidate()
            // No open session or native tool is keeping the guest alive.
            try await Task.sleep(for: .seconds(40))
            try child.verify()
            let pid = try #require(AndroidSDK.runningEmulators().first { $0.avdName == name }?.processID)
            try #require(pid > 0 && kill(pid, 0) == 0)
            child.stopHeartbeat()
            let deadline = ContinuousClock.now + .seconds(75)
            while kill(pid, 0) == 0 && ContinuousClock.now < deadline {
                try await Task.sleep(for: .seconds(1))
            }
            #expect(kill(pid, 0) == -1 && errno == ESRCH)
        } catch {
            try await child.stop()
            throw error
        }
        try await child.stop()
        try await child.stop()
        #expect(throws: (any Error).self) { try child.verify() }
    }
}

struct EmulatorWatchPollTests {
    private static let emulator = DeviceDescriptor(
        id: DeviceID("Pixel_9"), name: "Pixel 9", kind: .emulator, platform: .android,
        osVersion: "16", modelName: "Pixel 9", state: .booted, backendID: "android"
    )
    private struct Failure: Error {}

    @Test func aFailedListingDoesNotEmptyTheListThatWasPublished() {
        let listing: Result<[DeviceDescriptor], any Error> = .failure(Failure())
        #expect(AndroidBackend.publication(after: [Self.emulator], listing: listing) == nil)
        // Nothing was published yet: the backend answers with an empty list once.
        #expect(AndroidBackend.publication(after: nil, listing: listing) == [])
    }

    @Test func aListingIsPublishedOnlyWhenItChanged() {
        #expect(AndroidBackend.publication(after: nil, listing: .success([Self.emulator])) == [Self.emulator])
        #expect(AndroidBackend.publication(after: [Self.emulator], listing: .success([Self.emulator])) == nil)
        // A list that really is empty is published: the last emulator was deleted.
        #expect(AndroidBackend.publication(after: [Self.emulator], listing: .success([])) == [])
    }
}
