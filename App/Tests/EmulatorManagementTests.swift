import AppKit
import Foundation
import SwiftUI
import Testing
import TetherCore
import TetherCoreTesting
import TetherTheme
@testable import Tether

/// The sidebar's items for managing an Android emulator, on fake devices. Nothing is shown in
/// Finder and no emulator is touched: the fake backend only records what it was asked.
@MainActor
struct EmulatorManagementTests {
    private static func device(_ id: String, kind: DeviceKind, platform: DevicePlatform = .iOS, state: DeviceState = .shutdown) -> DeviceDescriptor {
        DeviceDescriptor(
            id: DeviceID(id), name: "Test \(id)", kind: kind, platform: platform, osVersion: "15",
            modelName: "Model", state: state, backendID: "fake"
        )
    }

    private func model() async -> (AppModel, FakeBackend) {
        let backend = FakeBackend(devices: [
            Self.device("EMU", kind: .emulator, platform: .android),
            Self.device("RUNNING", kind: .emulator, platform: .android, state: .booted),
            Self.device("SIM", kind: .simulator),
            Self.device("PHONE", kind: .physical, state: .booted),
        ])
        let model = AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: [backend]), agentServer: FakeAgentServer(), approvals: ApprovalCenter()
        ))
        await model.devices.reload()
        await model.devices.loadCatalogs()
        return (model, backend)
    }

    private func eventually(_ condition: () -> Bool) async throws {
        for _ in 0..<200 where !condition() {
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    @Test func showInFinderIsOfferedForEmulatorsAndRevealsTheirFolder() async throws {
        let (model, backend) = await model()
        let devices = model.devices
        func offered(_ id: String) throws -> Bool { devices.offersShowInFinder(try #require(devices.device(DeviceID(id)))) }
        #expect(try offered("EMU"))
        #expect(try offered("RUNNING"))
        #expect(try !offered("SIM"))
        #expect(try !offered("PHONE"))

        var revealed: [URL] = []
        devices.revealInFinder = { revealed.append($0) }
        let folder = URL(filePath: "/Users/someone/.android/avd/Test_EMU.avd", directoryHint: .isDirectory)
        backend.setFolder(folder, for: "EMU")
        devices.showInFinder("EMU")
        try await eventually { !revealed.isEmpty }
        #expect(revealed == [folder])
        #expect(devices.errorMessage == nil)

        // An emulator whose files Tether cannot find says so instead.
        devices.showInFinder("RUNNING")
        try await eventually { devices.errorMessage != nil }
        #expect(devices.errorMessage?.contains("Test RUNNING") == true)
        #expect(revealed.count == 1)
    }

    @Test func coldBootIsOfferedForAndroidEmulatorsAndBootsWithoutTheSavedState() async throws {
        let (model, backend) = await model()
        let devices = model.devices
        func offered(_ id: String) throws -> Bool { devices.offersColdBoot(try #require(devices.device(DeviceID(id)))) }
        #expect(try offered("EMU"))
        #expect(try !offered("SIM"))
        #expect(try !offered("PHONE"))

        devices.coldBoot("EMU")
        try await eventually { backend.bootOptions["EMU"] != nil }
        #expect(backend.bootOptions["EMU"]?.coldBoot == true)
        devices.boot("SIM")
        try await eventually { backend.bootOptions["SIM"] != nil }
        #expect(backend.bootOptions["SIM"]?.coldBoot == false)
    }
}
