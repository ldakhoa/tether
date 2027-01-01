import Foundation
import TetherAndroid
import TetherCore
import TetherCoreTesting
import TetherPhysical
import Testing
@testable import TetherDaemonCore

/// The real iPhones, iPads and Android devices connected to the Mac: served unless
/// `--no-real-devices`, and left out by a Mac that joins a hub unless `--real-devices`. The demo's
/// fake phone stands for them, so nothing here touches a real device.
@Suite("Real devices left out")
struct RealDevicesTests {
    private let hub = "https://fleet.example.com"
    private let token = ["TETHER_HUB_TOKEN": "thub_host_env"]

    @Test(arguments: [
        (["--real-devices", "--no-real-devices"], "cannot be used together"),
        (["--no-real-devices", "--physical-simulator", "00000000-0000-0000-0000-00000000B001"], "--no-real-devices leaves out"),
        (["--hub", "https://fleet.example.com", "--physical-simulator", "00000000-0000-0000-0000-00000000B001"], "unless --real-devices"),
    ])
    func refusesWhatContradictsItself(arguments: [String], message: String) throws {
        do {
            _ = try DaemonOptions.parse(arguments, environment: token)
            Issue.record("\(arguments) was accepted")
        } catch let error as DaemonOptionError {
            #expect(error.message.contains(message), "\(error.message)")
        }
    }

    @Test func theRealDeviceBackendsAreLeftOutOfAJoinedMac() throws {
        let state = URL(filePath: NSTemporaryDirectory()).appending(path: "tether-real-devices-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: state) }
        let settings = DaemonAppControl(file: state.appending(path: "Settings.json"))
        func backends(_ arguments: [String]) throws -> [any DeviceBackend] {
            let options = try DaemonOptions.parse(arguments, environment: token)
            let physical = options.realDevices
                ? DaemonPhysicalDevices(state: state, options: options, interactive: false, project: nil) : nil
            return Daemon.backends(for: options, state: state, settings: settings, physical: physical)
        }
        func hasRealDevices(_ list: [any DeviceBackend]) -> Bool {
            list.contains { $0 is PhysicalDeviceBackend || $0 is AndroidPhysicalBackend }
        }
        #expect(hasRealDevices(try backends([])))
        #expect(hasRealDevices(try backends(["--real-devices"])))
        #expect(!hasRealDevices(try backends(["--hub", hub])))
        #expect(hasRealDevices(try backends(["--hub", hub, "--real-devices"])))
        #expect(!hasRealDevices(try backends(["--hub", hub, "--no-real-devices"])))
        #expect(!hasRealDevices(try backends(["--no-real-devices"])))
        #expect(!hasRealDevices(try backends(["--android-only", "--no-real-devices"])))
        #expect(hasRealDevices(try backends(["--android-only"])))
    }

    @Test func theDemoLeavesOutItsPhoneToo() async throws {
        let state = URL(filePath: NSTemporaryDirectory()).appending(path: "tether-real-devices-\(UUID().uuidString)")
        let settings = DaemonAppControl(file: state.appending(path: "Settings.json"))
        for (arguments, phone) in [(["--demo"], true), (["--demo", "--no-real-devices"], false)] {
            let options = try DaemonOptions.parse(arguments, environment: [:])
            let list = Daemon.backends(for: options, state: state, settings: settings, physical: nil)
            let devices = try await list.first?.devices() ?? []
            #expect(devices.contains { $0.kind == .physical } == phone)
            #expect(devices.contains { $0.name == "Fake iPhone" })
        }
    }

    @Test func aDemoEmulatorKeepsItsGenerationOnlyWithinOneBackend() async throws {
        let state = URL(filePath: NSTemporaryDirectory()).appending(path: "tether-demo-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: state) }
        let settings = DaemonAppControl(file: state.appending(path: "Settings.json"))
        let options = try DaemonOptions.parse(["--demo", "--android-only"], environment: [:])
        func makeBackend() throws -> any DeviceBackend {
            let list = Daemon.backends(for: options, state: state, settings: settings, physical: nil)
            return try #require(list.first)
        }
        let backend = try makeBackend()
        let devices = try await backend.devices()
        let phone = try #require(devices.first { $0.isBooted })
        let tablet = try #require(devices.first { !$0.isBooted })
        let phoneGeneration = try #require(phone.emulatorGeneration)
        let tabletGeneration = try #require(tablet.emulatorGeneration)
        #expect(!phoneGeneration.isEmpty && !tabletGeneration.isEmpty && phoneGeneration != tabletGeneration)
        try await backend.boot(tablet.id)
        let session = try await backend.openEmulatorSession(for: tablet.id, generation: tabletGeneration)
        #expect(session.device.emulatorGeneration == tabletGeneration)
        let next = try makeBackend()
        await #expect(throws: DeviceError.deviceNotFound(phone.id.rawValue)) {
            try await next.openEmulatorSession(for: phone.id, generation: phoneGeneration)
        }
    }

    @Test func theJoiningLineSaysWhetherTheyAreOffered() {
        var leftOut = DaemonHub.StatusReporter(hub: hub, realDevices: false)
        let line = leftOut.next(.connecting)
        #expect(line?.1.hasSuffix("Real iPhones, iPads and Android devices connected to this Mac are left out; --real-devices offers them to the hub's members.") == true)
        #expect(line?.2["real_devices"] == "left_out")
        var offered = DaemonHub.StatusReporter(hub: hub, realDevices: true)
        let offeredLine = offered.next(.connecting)
        #expect(offeredLine?.1.hasSuffix("Real iPhones, iPads and Android devices connected to this Mac are offered to the hub's members.") == true)
        #expect(offeredLine?.2["real_devices"] == "offered")
    }

    /// A demo daemon joined to a hub that is not there: it keeps trying, says real devices are left
    /// out, and agents are not offered the phone either.
    @Test func aJoinedDaemonServesNoRealDeviceToAgents() async throws {
        let daemon = try TestDaemon(
            arguments: ["--hub", "http://127.0.0.1:9", "--web-port", "0"], environment: token
        )
        let joining = try await daemon.event("hub_connecting")
        #expect(joining["real_devices"] == "left_out")
        _ = try await daemon.event("started")
        let client = try TestMCP(socket: daemon.socket)
        _ = try client.initialize()
        let devices = String(decoding: try JSONSerialization.data(withJSONObject: try client.call("list_devices")), as: UTF8.self)
        #expect(devices.contains("Fake iPhone"))
        #expect(!devices.contains("Fake Phone"))
        try await daemon.stop()
    }
}
