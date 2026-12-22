import Foundation
import Testing
@testable import TetherDaemonCore

/// `--lab-devices` lends enrolled phones only from a Mac that takes agents and nobody else.
@Suite struct LabDeviceOptionsTests {
    private let env = ["TETHER_HUB_TOKEN": "thub_host_test"]
    private let host = ["--hub", "https://fleet.example.com", "--fleet-agent-access", "--fleet-agents-only"]

    @Test func labDevicesNeedAnAgentsOnlyHost() throws {
        let options = try DaemonOptions.parse(host + ["--lab-devices"], environment: env)
        #expect(options.labDevices)
        #expect(!options.autoEnroll)
        #expect(!options.realDevices)
        #expect(try DaemonOptions.parse(host + ["--lab-devices", "--auto-enroll"], environment: env).autoEnroll)
        #expect(try !DaemonOptions.parse(host, environment: env).labDevices)
    }

    @Test func refusesLabDevicesAnywhereElse() {
        let hub = ["--hub", "https://fleet.example.com"]
        for args in [
            ["--lab-devices"],
            hub + ["--lab-devices"],
            hub + ["--fleet-agent-access", "--lab-devices"],
            host + ["--lab-devices", "--demo"],
            host + ["--lab-devices", "--fleet-simulator", "phone@runtime"],
            host + ["--auto-enroll"],
            ["--auto-enroll"],
        ] {
            #expect(throws: DaemonOptionError.self, "\(args)") {
                try DaemonOptions.parse(args, environment: env)
            }
        }
    }
}
