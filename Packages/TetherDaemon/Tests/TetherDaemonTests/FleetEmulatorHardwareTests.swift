import Foundation
import TetherAndroid
import Testing
@testable import TetherDaemonCore

/// The Android recipe's hardware reaches the daemon only with a private emulator, and only inside
/// the emulator's ranges.
@Suite struct FleetEmulatorHardwareTests {
    private let env = ["TETHER_HUB_TOKEN": "thub_host_test"]
    private let worker = ["--hub", "https://fleet.example.com", "--fleet-agent-access", "--fleet-agents-only",
                          "--fleet-emulator", "phone@system-images/android-35/google_apis/arm64-v8a/"]

    @Test func theRecipeHardwareIsReadOnceAndOnlyWithAnEmulator() throws {
        #expect(try DaemonOptions.parse(worker, environment: env).fleetEmulatorHardware == nil)
        let flag = ["--fleet-emulator-hardware", "cores=2,memory=3072,gpu=swiftshader_indirect"]
        let parsed = try DaemonOptions.parse(worker + flag, environment: env).fleetEmulatorHardware
        #expect(parsed == AndroidWorkerHardware(cores: 2, memoryMB: 3072, gpu: "swiftshader_indirect"))
        #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(worker + flag + flag, environment: env) }
        let simulator = ["--hub", "https://fleet.example.com", "--fleet-agent-access", "--fleet-agents-only",
                         "--fleet-simulator", "type@runtime"]
        #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(simulator + flag, environment: env) }
        for bad in ["", "cores=0", "cores=17", "cores=02x", "memory=511", "memory=65537", "gpu=guest",
                    "cores=2,cores=3", "disk=4", "cores", "cores=2,", "gpu=host=1"] {
            #expect(throws: DaemonOptionError.self) {
                try DaemonOptions.parse(worker + ["--fleet-emulator-hardware", bad], environment: env)
            }
        }
    }

    @Test func aRecipeLargerThanThisMacIsRefusedBeforeAnythingIsMade() throws {
        let eightGB: UInt64 = 8 << 30
        try AndroidWorkerHardware(cores: 4, memoryMB: 4096).check(processors: 4, physicalMemory: eightGB)
        #expect(throws: (any Error).self) {
            try AndroidWorkerHardware(cores: 5).check(processors: 4, physicalMemory: eightGB)
        }
        #expect(throws: (any Error).self) {
            try AndroidWorkerHardware(memoryMB: 4097).check(processors: 4, physicalMemory: eightGB)
        }
    }
}
