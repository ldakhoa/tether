import AVFoundation
import Foundation
import TetherAgent
import TetherCore
import TetherPhysical
import Testing
@testable import TetherDaemonCore

/// Real iPhones and iPads in the standalone host, without a device: what it says about the
/// camera, where it finds the test runner's project, how `--physical-simulator` is read, and
/// that control is offered only by a host that serves real devices.
@Suite("Real devices in the standalone host")
struct DaemonPhysicalDevicesTests {
    @Test func browserReportsRunnerProgressAndFailureWithoutSigningDetails() throws {
        for (state, label) in [(DeviceControlRunnerState.building, "building"), (.starting, "starting"),
                               (.running, "running"), (.failed("Signing failed for ABCDE12345"), "failed")] {
            let status = DaemonPhysicalDevices.ControlStatus(enabled: true, live: true, hasTeam: true, state: state)
            #expect(status.runner == label)
            let text = String(decoding: try JSONEncoder().encode(status), as: UTF8.self)
            #expect(!text.contains("ABCDE12345"))
        }
    }

    private func scratch() throws -> URL {
        let url = URL(filePath: NSTemporaryDirectory()).appending(path: "tether-daemon-physical-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    @Test func theCameraNoticeSaysWhatToDoOrNothingWhenTheMirrorIsLive() {
        #expect(DaemonPhysicalDevices.cameraNotice(.authorized, interactive: false) == nil)
        #expect(DaemonPhysicalDevices.cameraNotice(.authorized, interactive: true) == nil)
        let asking = DaemonPhysicalDevices.cameraNotice(.notDetermined, interactive: true)
        #expect(asking?.contains("answer the macOS prompt") == true)
        let detached = DaemonPhysicalDevices.cameraNotice(.notDetermined, interactive: false)
        #expect(detached?.contains("uses screenshots") == true)
        #expect(detached?.contains("runs in a terminal") == true)
        for status in [AVAuthorizationStatus.denied, .restricted] {
            let refused = DaemonPhysicalDevices.cameraNotice(status, interactive: true)
            #expect(refused?.contains("Privacy & Security ▸ Camera") == true)
        }
    }

    @Test func theRunnersProjectIsFoundBesideTheBinFolderOnly() throws {
        let prefix = try scratch()
        defer { try? FileManager.default.removeItem(at: prefix) }
        let executable = prefix.appending(path: "bin/tether-daemon")
        try FileManager.default.createDirectory(at: executable.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data().write(to: executable)
        #expect(DaemonPhysicalDevices.carriedProject(executable: executable) == nil)

        let project = prefix.appending(path: "driver/\(DriverProjectCopy.projectName)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        try Data("// project".utf8).write(to: project.appending(path: "project.pbxproj"))
        let carried = try #require(DaemonPhysicalDevices.carriedProject(executable: executable))
        #expect(carried.source.standardizedFileURL == prefix.appending(path: "driver", directoryHint: .isDirectory).standardizedFileURL)
        #expect(!carried.version.isEmpty)

        // A build from source runs from a folder that is not `bin`.
        let elsewhere = prefix.appending(path: "debug/tether-daemon")
        #expect(DaemonPhysicalDevices.carriedProject(executable: elsewhere) == nil)
    }

    @Test func theProjectIsCopiedIntoTheStateFolder() throws {
        let state = try scratch()
        defer { try? FileManager.default.removeItem(at: state) }
        let source = state.appending(path: "carried", directoryHint: .isDirectory)
        let options = try DaemonOptions.parse(["--physical-simulator", "00000000-0000-0000-0000-00000000B001"], environment: [:])
        let physical = DaemonPhysicalDevices(
            state: state, options: options, interactive: false,
            project: DriverProjectCopy(source: source, destination: source, version: "1")
        )
        #expect(physical.project?.destination.standardizedFileURL == state.appending(path: "DriverProject", directoryHint: .isDirectory).standardizedFileURL)
        #expect(physical.backend.options.includeSimulators)
        #expect(physical.backend.options.onlyUDIDs == ["00000000-0000-0000-0000-00000000B001"])
        #expect(!physical.backend.options.asksForCameraAccess)
        // Nothing is set up until `tether control on` names a device.
        #expect(physical.consent.deviceIDs.isEmpty)
        #expect(physical.consent.setupHint.contains("tether control on"))
        #expect(physical.consent.runnerHint.contains("--team"))
    }

    @Test func settingUpSaysWhatWorksWithAndWithoutATeam() {
        let withTeam = DaemonPhysicalDevices.setUpMessage(route: .live(installsRunner: true), deviceName: "Test iPhone")
        #expect(withTeam.contains("in the background"))
        #expect(withTeam.contains("describe_ui"))
        let withoutTeam = DaemonPhysicalDevices.setUpMessage(route: .live(installsRunner: false), deviceName: "Test iPhone")
        #expect(withoutTeam.contains("Nothing was installed"))
        #expect(withoutTeam.contains("not available"))
        #expect(withoutTeam.contains("describe_ui needs the test runner"))
        for installsRunner in [false, true] {
            let live = DaemonPhysicalDevices.setUpMessage(
                route: .live(installsRunner: installsRunner), deviceName: "Test iPhone", liveAccessibility: true)
            #expect(live.contains("describe_ui can read the screen through live accessibility without a test runner"))
            #expect(live.contains("Nothing was installed") == !installsRunner)
            #expect(!live.contains("describe_ui needs the test runner"))
        }
        #expect(withoutTeam.contains("tether control on \"Test iPhone\" --team <team ID>"))
        let driver = DaemonPhysicalDevices.setUpMessage(route: .driver, deviceName: "Test iPhone")
        #expect(driver.contains("describe_ui work"))
    }

    @Test func aDaemonSomeoneWatchesAsksForTheCameraAndListsEveryRealDevice() throws {
        let state = try scratch()
        defer { try? FileManager.default.removeItem(at: state) }
        let physical = DaemonPhysicalDevices(state: state, options: try DaemonOptions.parse([], environment: [:]), interactive: true, project: nil)
        #expect(physical.backend.options.asksForCameraAccess)
        #expect(!physical.backend.options.includeSimulators)
        #expect(physical.backend.options.onlyUDIDs == nil)
    }

    @Test func physicalSimulatorsAreRepeatableAndNotForTheDemo() throws {
        let options = try DaemonOptions.parse(
            ["--physical-simulator", "00000000-0000-0000-0000-00000000B001", "--physical-simulator", "00000000-0000-0000-0000-00000000B002"],
            environment: [:]
        )
        #expect(options.physicalSimulators == ["00000000-0000-0000-0000-00000000B001", "00000000-0000-0000-0000-00000000B002"])
        #expect(try DaemonOptions.parse([], environment: [:]).physicalSimulators.isEmpty)
        for arguments in [["--physical-simulator"], ["--physical-simulator", "X", "--demo"], ["--physical-simulator", "X", "--android-only"]] {
            #expect(throws: DaemonOptionError.self) { try DaemonOptions.parse(arguments, environment: [:]) }
        }
    }

    @Test func controlIsOfferedOnlyByAHostWithRealDevices() async throws {
        let state = try scratch()
        defer { try? FileManager.default.removeItem(at: state) }
        let settings = DaemonAppControl(file: state.appending(path: "Settings.json"))
        #expect(!settings.offersDeviceControl)
        await #expect(throws: AgentAppRefusal.self) {
            _ = try await settings.setUpDeviceControl(deviceID: "PHONE", team: nil, bundlePrefix: nil)
        }

        let options = try DaemonOptions.parse(["--physical-simulator", "00000000-0000-0000-0000-00000000B001"], environment: [:])
        let physical = DaemonPhysicalDevices(state: state, options: options, interactive: false, project: nil)
        let registry = DeviceRegistry(backends: [physical.backend])
        settings.attach(physical, registry: registry)
        #expect(settings.offersDeviceControl)
        await #expect(throws: AgentAppRefusal.self) {
            _ = try await settings.controlStatus(deviceID: "UNKNOWN")
        }
        #expect(physical.consent.deviceIDs.isEmpty)
    }

    @Test(arguments: [false, true])
    func setupOnlyRollsBackItsOwnConsent(alreadyControlled: Bool) async throws {
        let state = try scratch()
        defer { try? FileManager.default.removeItem(at: state) }
        let physical = DaemonPhysicalDevices(state: state, options: try DaemonOptions.parse([], environment: [:]), interactive: false, project: nil)
        let registry = DeviceRegistry(backends: [])
        let udid = "00000000-0000-0000-0000-00000000A001"
        let device = DeviceDescriptor(
            id: DeviceID("PHONE"), name: "Test iPhone", kind: .physical, platform: .iOS,
            osVersion: "27.1", modelName: "iPhone", state: .booted, backendID: PhysicalMapping.backendID
        )
        if alreadyControlled { physical.consent.grant(udid: udid, deviceID: device.id) }
        await #expect(throws: AgentAppRefusal.self) {
            try await physical.withSetupConsent(for: device, udid: udid, in: registry) {
                #expect(physical.consent.isSetUp(device.id))
                throw AgentAppRefusal("Runner build failed.")
            }
        }
        #expect(physical.consent.isSetUp(device.id) == alreadyControlled)
        let cancelled = Task {
            try await physical.withSetupConsent(for: device, udid: udid, in: registry) {
                withUnsafeCurrentTask { $0?.cancel() }
                return .driver
            }
        }
        await #expect(throws: CancellationError.self) { try await cancelled.value }
        #expect(physical.consent.isSetUp(device.id) == alreadyControlled)
        _ = try await physical.withSetupConsent(for: device, udid: udid, in: registry) { .live(installsRunner: false) }
        #expect(physical.consent.isSetUp(device.id))
    }

    @Test func aUSBDeviceIsWhatTheCameraMattersFor() {
        func device(_ kind: DeviceKind, _ connection: DeviceConnection?, backend: String = PhysicalMapping.backendID) -> DeviceDescriptor {
            DeviceDescriptor(
                id: DeviceID("00000000-0000-0000-0000-00000000A001"), name: "Test iPhone", kind: kind, platform: .iOS,
                osVersion: "27.1", modelName: "iPhone", state: .booted, backendID: backend, connection: connection
            )
        }
        #expect(DaemonPhysicalDevices.hasDeviceOnUSB([device(.physical, .usb)]))
        #expect(!DaemonPhysicalDevices.hasDeviceOnUSB([device(.physical, .wifi)]))
        #expect(!DaemonPhysicalDevices.hasDeviceOnUSB([device(.simulator, nil)]))
        #expect(!DaemonPhysicalDevices.hasDeviceOnUSB([device(.physical, .usb, backend: "android")]))
    }
}
