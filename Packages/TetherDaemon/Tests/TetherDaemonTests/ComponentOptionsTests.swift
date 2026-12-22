import Foundation
import Testing
@testable import TetherDaemonCore

/// `--component-installs` is off unless the person at the Mac says otherwise.
@Suite struct ComponentOptionsTests {
    private let env = ["TETHER_HUB_TOKEN": "thub_host_test"]
    private let hub = ["--hub", "https://fleet.example.com"]

    @Test func installsAreOffUntilChosen() throws {
        #expect(try DaemonOptions.parse(hub, environment: env).componentInstalls == nil)
        #expect(try DaemonOptions.parse(hub + ["--component-installs", "off"], environment: env).componentInstalls == nil)
        let options = try DaemonOptions.parse(hub + ["--component-installs", "administrators"], environment: env)
        #expect(options.componentInstalls == .administrators)
        #expect(!options.acceptAndroidLicenses)
        let accepting = hub + ["--component-installs", "bookings", "--accept-android-licenses"]
        #expect(try DaemonOptions.parse(accepting, environment: env).acceptAndroidLicenses)
    }

    @Test func refusesInstallsAnywhereElse() {
        for args in [
            ["--component-installs", "administrators"],
            hub + ["--component-installs", "everyone"],
            hub + ["--component-installs"],
            hub + ["--accept-android-licenses"],
            hub + ["--component-installs", "off", "--accept-android-licenses"],
            hub + ["--component-installs", "administrators", "--demo"],
            hub + ["--fleet-agent-access", "--fleet-agents-only", "--fleet-simulator", "phone@runtime",
                   "--component-installs", "administrators"],
        ] {
            #expect(throws: DaemonOptionError.self, "\(args)") {
                try DaemonOptions.parse(args, environment: env)
            }
        }
    }
}
