import AVFoundation
import Foundation
import Synchronization
import TetherAgent
import TetherCore
import TetherPhysical

/// Real iPhones and iPads in the standalone host: the physical-device backend, who consented to
/// control, and where the test runner's project comes from.
///
/// - Mirroring needs nothing more than the device paired with this Mac. A device that offers
///   CoreDevice's display stream is mirrored live over USB and Wi-Fi. For any other, the live stream
///   over USB is behind camera access, which macOS gives the app the daemon runs under (the
///   terminal, or whatever started `tether serve`), not the daemon itself; without it the mirror is
///   a series of screenshots, and the daemon says so once (`cameraNotice`).
/// - Control is allowed only on a device named to `tether control on` (`set_up_device_control`);
///   the choice is kept in `DeviceControl.json` in the state folder, with the team, and
///   `tether control off` takes it away again. Touches, keys and buttons then go to the device's
///   own HID service, which installs nothing and needs no team. The device can also provide
///   live accessibility. A signed test runner provides a fallback for either service.
///   Simulators listed through this backend for tests need no consent.
final class DaemonPhysicalDevices: Sendable {
    let backend: PhysicalDeviceBackend
    let consent: DeviceControlConsent
    private let stages = Mutex<[DeviceID: DeviceControlStage]>([:])
    /// Where the runner's project is built from, or nil to use the one beside the sources.
    let project: DriverProjectCopy?

    /// What a device without consent tells an agent or the browser page.
    static let setupHint =
        "control is not set up: run `tether control on <device>` to allow Tether to control it"
    /// What a device controlled live without a team tells an agent asking for a runner-only operation.
    static let runnerHint =
        "it needs Tether's test runner, which is set up only with your Apple developer team: run `tether control on <device> --team <team ID>`"

    /// - Parameter labUDIDs: with `--lab-devices`, the hardware UDIDs of the enrolled phones,
    ///   read at every listing: no other device is listed, asked about or opened.
    /// - Parameter driverStarted: told what input goes through each time it starts on a device.
    init(
        state: URL, options: DaemonOptions, interactive: Bool, project: DriverProjectCopy? = DaemonPhysicalDevices.carriedProject(),
        labUDIDs: (@Sendable () -> Set<String>)? = nil,
        driverStarted: @escaping @Sendable (DeviceID, PhysicalBackendOptions.DriverBackend) -> Void = { _, _ in }
    ) {
        let consent = DeviceControlConsent(
            storage: DeviceControlFile(url: state.appending(path: "DeviceControl.json")), setupHint: Self.setupHint,
            runnerHint: Self.runnerHint
        )
        let project = project.map {
            DriverProjectCopy(source: $0.source, destination: state.appending(path: "DriverProject", directoryHint: .isDirectory), version: $0.version)
        }
        self.consent = consent
        self.project = project
        let simulators = options.physicalSimulators
        backend = PhysicalDeviceBackend(options: PhysicalBackendOptions(
            includeSimulators: !simulators.isEmpty,
            onlyUDIDs: simulators.isEmpty ? nil : Set(simulators),
            listedUDIDs: labUDIDs,
            driverPolicy: .consented(consent),
            // Read when a session opens on a device with consent; copies the project then.
            driverConfiguration: { consent.configuration(projectURL: try? project?.prepare()) },
            // A lab phone enrolled while the host runs is listed within one check.
            pollInterval: labUDIDs == nil ? .seconds(30) : .seconds(10),
            mirror: .automatic,
            // The prompt is the terminal's, so only a daemon someone is watching shows it.
            asksForCameraAccess: interactive,
            driverStarted: driverStarted
        ))
    }

    /// Read only the listed device and an already open session. Polling the sheet
    /// must never open a connection, build a runner or disclose signing identities.
    struct ControlStatus: Encodable {
        let enabled: Bool
        let live: Bool
        let hasTeam: Bool
        var locked: Bool?
        var stage: Int?
        var runner: String?

        init(enabled: Bool, live: Bool, hasTeam: Bool, state: DeviceControlRunnerState?) {
            self.enabled = enabled
            self.live = live
            self.hasTeam = hasTeam
            switch state {
            case .notSetUp: runner = "notSetUp"
            case .startsOnFirstUse: runner = "installed"
            case .building: runner = "building"
            case .starting: runner = "starting"
            case .running: runner = "running"
            case .failed: runner = "failed" // The underlying build log belongs on the Mac.
            case nil: break
            }
        }
    }

    func controlStatus(of id: DeviceID, in registry: DeviceRegistry, checkLock: Bool) async throws -> ControlStatus {
        guard let device = await registry.devices().first(where: { $0.id == id && $0.backendID == backend.id }),
              device.kind == .physical, device.platform == .iOS || device.platform == .iPadOS else {
            throw AgentAppRefusal("Connect the iPhone or iPad, unlock it and trust this Mac.")
        }
        let enabled = consent.isSetUp(id)
        let state = enabled ? await DeviceControlSetup.runnerState(of: device, in: registry) : nil
        var status = ControlStatus(
            enabled: enabled, live: await backend.offersLiveInput(id),
            hasTeam: consent.configuration(projectURL: nil).developmentTeam != nil, state: state
        )
        status.stage = stages.withLock { $0[id]?.rawValue }
        // The sidebar reads consent from disk. Only the device's own sheet
        // asks CoreDevice for its lock state on open and Check Again.
        if checkLock && !enabled && device.isBooted && !device.isNotPaired {
            status.locked = await backend.isLocked(id)
        }
        return status
    }

    // MARK: Setting up and removing control

    /// `set_up_device_control` (`tether control on`): remembers the team and prefix given, grants
    /// consent for this one device, then connects to its HID service, or, when the device has
    /// none that opens, builds, installs, starts and checks the runner, through the steps the
    /// app's Set Up Control… takes (`DeviceControlSetup`). A team is needed only for the runner:
    /// with one, a device controlled live gets the runner built and installed in the background;
    /// without one, nothing is installed and the answer says what is not available. A failure
    /// takes back only newly granted consent. The person has already approved.
    func setUpControl(
        of id: DeviceID, team: String?, bundlePrefix: String?, in registry: DeviceRegistry,
        environment: [String: String] = ProcessInfo.processInfo.environment
    ) async throws -> String {
        let device = try await listed(id, in: registry)
        try Task.checkCancellation()
        if let team { consent.teamID = team }
        if let bundlePrefix { consent.customBundlePrefix = bundlePrefix }
        let isSimulator = await backend.isSimulator(id)
        let hasTeam = consent.configuration(projectURL: nil, environment: environment).developmentTeam != nil
        if !isSimulator, !hasTeam, await !backend.offersLiveInput(id) {
            throw AgentAppRefusal(
                "Signing Tether's test runner needs your Apple developer team: run `tether control on \"\(device.name)\" --team <team ID>` (Xcode shows the ID under Signing & Capabilities), or set \(DriverConfiguration.teamVariable) where tether serve runs."
            )
        }
        guard let udid = await backend.hardwareUDID(for: id) else {
            throw AgentAppRefusal("Tether can't find \(device.name): connect it, unlock it and try again.")
        }
        let route: DeviceControlRoute
        do {
            route = try await withSetupConsent(for: device, udid: udid, in: registry) {
                try await DeviceControlSetup.setUp(device, in: registry, progress: { stage in
                    self.stages.withLock { $0[id] = stage }
                })
            }
        } catch is CancellationError {
            throw CancellationError()
        } catch {
            let teamAdvice = !isSimulator && !hasTeam
                ? " Without its input service, Tether needs to install its test runner, signed with your Apple developer team: run `tether control on \"\(device.name)\" --team <team ID>`."
                : ""
            throw AgentAppRefusal("Could not set up control of \(device.name): \(error.localizedDescription)\(teamAdvice)")
        }
        let session = await registry.openedSession(for: id) as? PhysicalDeviceSession
        return Self.setUpMessage(route: route, deviceName: device.name, liveAccessibility: session?.hasLiveAccessibility == true)
    }

    /// Installing the optional runner reopens a live session. Its existing control must
    /// survive a failed or cancelled build, just as it does in the Mac app.
    func withSetupConsent(
        for device: DeviceDescriptor, udid: String, in registry: DeviceRegistry,
        connect: () async throws -> DeviceControlRoute
    ) async throws -> DeviceControlRoute {
        try Task.checkCancellation()
        let id = device.id
        try stages.withLock { stages in
            guard stages[id] == nil else { throw AgentAppRefusal("Control setup is already in progress on \(device.name).") }
            stages[id] = .connecting
        }
        defer { stages.withLock { $0[id] = nil } }
        let existing = consent.allowsDriver(onDeviceWithUDID: udid)
        if !existing { consent.grant(udid: udid, deviceID: id) }
        do {
            let route = try await connect()
            try Task.checkCancellation()
            return route
        } catch {
            if !existing {
                consent.revoke(udid: udid, deviceID: id)
                await DeviceControlSetup.reset(device, in: registry)
            }
            throw error
        }
    }

    /// What `tether control on` and `set_up_device_control` answer once control is set up: what
    /// works now, and, for a device controlled live, where its test runner is.
    static func setUpMessage(route: DeviceControlRoute, deviceName name: String, liveAccessibility: Bool = false) -> String {
        let off = "The choice is kept in the standalone state folder; `tether control off \"\(name)\"` removes it."
        let live = "Tether can now control \(name). Touches, keys and buttons go to it live for agents, the tether command and the browser page."
        let screen = liveAccessibility
            ? "describe_ui can read the screen through live accessibility without a test runner."
            : "Live accessibility is not available. describe_ui needs the test runner."
        switch route {
        case .live(installsRunner: true):
            return "\(live) \(screen) Tether is building and installing its test runner in the background with your team. It provides fallback screen reads, foreground app detection and arbitrary text entry. The first build takes a few minutes. \(off)"
        case .live(installsRunner: false):
            return "\(live) Nothing was installed. \(screen) Foreground app detection and arbitrary text entry need the test runner. Add it with `tether control on \"\(name)\" --team <team ID>`. \(off)"
        case .driver:
            return "Tether can now control \(name): touches, typing, buttons and describe_ui work there for agents, the tether command and the browser page. \(off)"
        }
    }

    /// `remove_device_control` (`tether control off`): forgets the consent, stops the runner and
    /// uninstalls it from the device. A diagnostic here means only the uninstall failed.
    func removeControl(of id: DeviceID, in registry: DeviceRegistry) async throws -> String? {
        let device = try await listed(id, in: registry)
        let udid = await backend.hardwareUDID(for: id)
        consent.revoke(udid: udid, deviceID: id)
        do {
            try await DeviceControlSetup.remove(
                device, in: registry, backend: backend, configuration: consent.configuration(projectURL: try? project?.prepare())
            )
        } catch {
            return error.localizedDescription
        }
        return nil
    }

    /// The device as this backend lists it now.
    private func listed(_ id: DeviceID, in registry: DeviceRegistry) async throws -> DeviceDescriptor {
        guard let device = await registry.refresh().first(where: { $0.id == id && $0.backendID == backend.id }) else {
            throw AgentAppRefusal("Tether does not list that device as a real iPhone or iPad now: connect it, unlock it and try again.")
        }
        return device
    }

    /// The runner's project the standalone tools carry, in `driver/` beside their `bin` folder,
    /// or nil when there is none (a build from source uses the project beside the sources).
    static func carriedProject(executable: URL? = Bundle.main.executableURL) -> DriverProjectCopy? {
        guard let bin = executable?.resolvingSymlinksInPath().deletingLastPathComponent(), bin.lastPathComponent == "bin" else {
            return nil
        }
        let source = bin.deletingLastPathComponent().appending(path: "driver", directoryHint: .isDirectory)
        guard DriverProjectCopy.isProjectFolder(source) else { return nil }
        return DriverProjectCopy(source: source, destination: source, version: DriverProjectCopy.fingerprint(of: source))
    }

    /// One sentence for the daemon's output when the app the daemon runs under has no camera access;
    /// nil when it has. Without it, a real device on USB is mirrored with screenshots unless it
    /// offers CoreDevice's display stream.
    static func cameraNotice(_ status: AVAuthorizationStatus, interactive: Bool) -> String? {
        let fix = "allow camera access for the app tether serve runs in (System Settings ▸ Privacy & Security ▸ Camera), then restart it"
        switch status {
        case .authorized: return nil
        case .notDetermined where interactive:
            return "The live mirror of an iPhone or iPad on USB needs camera access unless the device offers CoreDevice's display stream; answer the macOS prompt, or the mirror of a device without it uses screenshots."
        case .notDetermined:
            return "The mirror of an iPhone or iPad on USB that does not offer CoreDevice's display stream uses screenshots: the live stream needs camera access, which macOS asks about only when tether serve runs in a terminal; run it there once and allow it."
        case .denied, .restricted:
            return "The mirror of an iPhone or iPad on USB that does not offer CoreDevice's display stream uses screenshots: \(fix)."
        @unknown default:
            return "The mirror of an iPhone or iPad on USB that does not offer CoreDevice's display stream uses screenshots: \(fix)."
        }
    }

    /// Whether `devices` has a real device on USB, which is when the camera matters.
    static func hasDeviceOnUSB(_ devices: [DeviceDescriptor]) -> Bool {
        devices.contains { $0.kind == .physical && $0.connection == .usb && $0.isBooted && $0.backendID == PhysicalMapping.backendID }
    }
}
