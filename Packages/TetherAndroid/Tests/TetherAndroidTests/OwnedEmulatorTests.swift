import Foundation
import Testing
@testable import TetherAndroid

struct OwnedEmulatorTests {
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
