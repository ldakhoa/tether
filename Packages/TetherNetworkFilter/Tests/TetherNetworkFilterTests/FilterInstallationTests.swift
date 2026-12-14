import Foundation
import Security
import Testing
import TetherNetworkFilter

struct FilterInstallationTests {
    @Test func neverDowngradeOrReplaceAnAmbiguousInstallation() {
        #expect(FilterInstallation.decision(installed: [], bundled: "1") == .install)
        #expect(FilterInstallation.decision(installed: ["11"], bundled: "11") == .enable)
        #expect(FilterInstallation.decision(installed: ["9"], bundled: "10") == .replace)
        #expect(FilterInstallation.decision(installed: ["10"], bundled: "9") == .decline)
        #expect(FilterInstallation.decision(installed: ["8", "9"], bundled: "10") == .decline)
        for invalid in ["", "0", "-1", "+1", "01", "2.0", "1\n", " 1", "unknown", "1000000000"] {
            #expect(FilterInstallation.decision(installed: [invalid], bundled: "100") == .decline)
            #expect(FilterInstallation.decision(installed: [], bundled: invalid) == .decline)
        }
    }

    @Test func installGuardsCoverHostsAndTruncatedEmulatorProcessNames() {
        for name in ["launchd_sim", "qemu-system-aarc", "qemu-system-x86_64", "emulator", "tether-hub", "tether", "tether-daemon"] {
            #expect(FilterInstallation.inUse(name))
        }
        for name in ["launchd", "TetherNetwork", "tether-fleet", "emulator-tools", "TetherFilterService"] {
            #expect(!FilterInstallation.inUse(name))
        }
    }

    @Test func noUnattendedOrRemoteInstallation() {
        #expect(FilterInstallation.localOperator(terminal: true, environment: [:]))
        #expect(!FilterInstallation.localOperator(terminal: false, environment: [:]))
        for key in ["SSH_TTY", "SSH_CLIENT", "SSH_CONNECTION"] {
            #expect(!FilterInstallation.localOperator(terminal: true, environment: [key: ""]))
        }
    }

    @Test func signingRequirementsAreDirectionalAndCompile() {
        let team = String(repeating: "A", count: 10)
        for provider in [true, false] {
            let rule = FilterIdentity.requirement(team: team, forProvider: provider)
            #expect(rule.contains("identifier \"\(FilterIdentity.provider)\"") == provider)
            #expect(rule.contains("identifier \"\(FilterIdentity.manager)\"") == !provider)
            #expect(rule.contains("subject.OU] = \"\(team)\""))
            #expect(!rule.contains(".debug"))
            var requirement: SecRequirement?
            #expect(SecRequirementCreateWithString(rule as CFString, [], &requirement) == errSecSuccess)
        }
    }
}
