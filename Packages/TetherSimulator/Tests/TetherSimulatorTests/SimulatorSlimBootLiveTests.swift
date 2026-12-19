import Foundation
import Testing
import TetherCore

@testable import TetherSimulator

@Suite(.enabled(if: LiveSimulator.enabled && ProcessInfo.processInfo.environment["TETHER_SIM_SERVICE_TESTS"] == "1"))
struct SimulatorServiceTierLiveTests {
    @Test func requestedServicesLastOnlyForTheCurrentBoot() async throws {
        let id = DeviceID(try #require(LiveSimulator.udid))
        let backend = SimulatorBackend(bootsSlim: { true })
        let device = try #require(try await backend.devices().first { $0.id == id })
        try #require(device.name.hasPrefix("TetherTest-Services-"))
        try #require(ProcessInfo.processInfo.environment["TETHER_SIM_UDIDS"] == id.rawValue)
        try #require(SimulatorServiceTier.supports(platform: device.platform, version: device.osVersion))
        let store = SimulatorSlimBoot.storeURL(udid: id.rawValue)
        let simctl = try await backend.simctlOrThrow()
        let registry = DeviceRegistry(backends: [backend])
        await registry.refresh()
        let tiers = [
            SimulatorServiceTier(.slim, keep: [.push, .photos]), .init(.slim, keep: [.widgets]), .init(.lean), .init(.stock),
        ]
        for tier in tiers {
            try await registry.shutdown(id)
            let original = FileManager.default.contents(atPath: store.path)
            try await registry.boot(id, options: BootOptions(serviceTier: tier))
            #expect(try await registry.serviceTierMatches(tier, on: id, running: true))
            #expect(FileManager.default.contents(atPath: store.path) == original)
            let current = try #require(try await SimulatorBackend().devices().first { $0.id == id })
            #expect(current.isSlim == (tier.name != .stock))
            #expect(current.serviceTier == (tier.name == .stock ? nil : tier))
            let output = try await simctl.check(["spawn", id.rawValue, "launchctl", "print-disabled", "system"], operation: "launchctl").standardOutput
            #expect(SimulatorSlimBoot.isCanaryDisabled(printDisabledOutput: output) == (tier.name != .stock))
            let disabled = output.split(separator: "\n").filter { $0.contains("=> disabled") || $0.contains("=> true") }
            for label in ["apsd", "assetsd", "storekitd", "contactsd", "siriactionsd", "triald", "linkd"] {
                let expected = SimulatorSlimBoot.services(for: tier).contains("com.apple.\(label)")
                #expect(disabled.contains { $0.contains("\"com.apple.\(label)\"") } == expected, "\(tier.name) · \(label)")
            }
            for label in SimulatorSlimBoot.neverDisabled {  // share sheets, dictation, UI test launches
                #expect(!disabled.contains { $0.contains("\"\(label)\"") }, "\(tier.name) · \(label)")
            }
            if tier.name == .lean || tier.keep.contains(.widgets) {  // a widget's button runs an App Intent through linkd
                #expect(!disabled.contains { $0.contains("\"com.apple.linkd\"") }, "\(tier.name) · linkd")
            }
        }
        try await registry.shutdown(id)
        SimulatorBootState.shared.forget(id.rawValue)
    }
}

/// Shuts the device in `TETHER_SIM_UDID` down and boots it slim, then full. The other live suites
/// use the same device at the same time, so this one only runs with `TETHER_SIM_SLIM_TESTS=1` as
/// well, on its own (`--filter SimulatorSlimBootLiveTests`). The device must be an iPhone or iPad
/// on iOS or iPadOS 18.5 or later (`SimulatorSlimBoot.supports`).
@Suite(
    .enabled(
        if: LiveSimulator.enabled && LiveSimulator.udid != nil && ProcessInfo.processInfo.environment["TETHER_SIM_SLIM_TESTS"] == "1",
        "set TETHER_SIM_SLIM_TESTS=1 as well to reboot the test simulator"))
struct SimulatorSlimBootLiveTests {
    @Test func aSlimBootLeavesServicesOffForThatBootOnly() async throws {
        let id = DeviceID(try #require(LiveSimulator.udid))
        let backend = SimulatorBackend()
        let store = SimulatorSlimBoot.storeURL(udid: id.rawValue)
        try await backend.shutdown(id)
        let before = FileManager.default.contents(atPath: store.path)

        try await backend.boot(id, options: BootOptions(slim: true))
        var device = try #require(try await SimulatorBackend().devices().first { $0.id == id })
        #expect(device.state == .booted)
        #expect(device.isSlim)
        #expect(FileManager.default.contents(atPath: store.path) == before)  // Xcode's next boot is full
        // A disabled job never starts by itself, but an XPC service a running app asks for does
        // (the Spotlight app on iPads and the iPhone Duo asks for the Siri context service).
        let running = try await runningLabels(id)
        var strays: [String] = []
        for label in running.intersection(SimulatorSlimBoot.disabledServices).sorted() {
            let service = (try? await launchctl(id, ["print", "user/501/\(label)"])) ?? ""
            if !service.contains("type = XPCService") { strays.append(label) }
        }
        #expect(strays.isEmpty, "still running: \(strays)")
        // Widget buttons (linkd), share sheets (sharingd), dictation (assistantd) and UI test
        // launches (gamed) keep working on a slim boot. Some of them start on demand, so what is
        // checked is that none is disabled.
        let disabledOutput = try await printDisabled(id)
        for label in ["com.apple.linkd"] + SimulatorSlimBoot.neverDisabled.sorted() {
            #expect(!Self.isDisabled(label, in: disabledOutput), "\(label) is disabled")
        }
        let session = try await backend.openSimulatorSession(for: id)
        #expect(try await session.uiTree().flattened().contains { $0.label != nil })
        await session.invalidate()

        try await backend.shutdown(id)
        try await backend.boot(id)
        device = try #require(try await SimulatorBackend().devices().first { $0.id == id })
        #expect(!device.isSlim)
        #expect(!SimulatorSlimBoot.isCanaryDisabled(printDisabledOutput: try await printDisabled(id)))
        #expect(try await runningLabels(id).contains(SimulatorSlimBoot.canary))
    }

    private static func isDisabled(_ label: String, in printDisabledOutput: String) -> Bool {
        printDisabledOutput.split(separator: "\n").contains { $0.contains("\"\(label)\"") && ($0.contains("=> disabled") || $0.contains("=> true")) }
    }

    private func launchctl(_ id: DeviceID, _ arguments: [String]) async throws -> String {
        let simctl = try await SimulatorBackend().simctlOrThrow()
        return try await simctl.check(["spawn", id.rawValue, "launchctl"] + arguments, operation: "launchctl").standardOutput
    }

    private func printDisabled(_ id: DeviceID) async throws -> String {
        try await launchctl(id, ["print-disabled", "system"])
    }

    /// Labels of jobs that have a process (`launchctl list` rows whose PID is not "-").
    private func runningLabels(_ id: DeviceID) async throws -> Set<String> {
        let rows = try await launchctl(id, ["list"]).split(separator: "\n").dropFirst()
        return Set(rows.compactMap { row in
            let fields = row.split(separator: "\t")
            return fields.count == 3 && fields[0] != "-" ? String(fields[2]) : nil
        })
    }
}
