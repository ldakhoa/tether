import CoreGraphics
import Foundation
import TetherCore

/// Pure functions from devicectl's JSON to TetherCore's types. Everything here is unit-tested
/// against captured output.
public enum PhysicalMapping {
    public static let backendID = "physical"

    /// What the session needs to know about one device beyond its descriptor.
    struct DeviceRecord: Hashable, Sendable {
        var descriptor: DeviceDescriptor
        /// The hardware UDID, which `xcodebuild -destination id=` and `log collect` take.
        var udid: String?
        var features: Set<String>
        var isSimulator: Bool
        var transportType: String?
        /// The device's address on the CoreDevice tunnel when it was listed, where its own
        /// services (the HID service among them) can be reached.
        var tunnelAddress: String? = nil
    }

    // MARK: Devices

    /// Maps one entry of `devicectl list devices`. Simulators are left out unless
    /// `includeSimulators` is set (useful for exercising the devicectl paths without a phone);
    /// Macs are always left out.
    static func record(
        for device: DCDevice, includeSimulators: Bool = false, lockState: LockStateResult? = nil, isCabled: Bool = false
    ) -> DeviceRecord? {
        let hardware = device.hardware
        let isSimulator = hardware?.reality == "simulated" || device.visibilityClass == "simulators"
            || device.properties?.state?.visibilityClass == "simulators"
        if isSimulator && !includeSimulators { return nil }
        guard let platform = platform(deviceType: hardware?.deviceType, platform: hardware?.platform) else { return nil }

        let connection = device.properties?.connection
        let transport = connection?.transportType ?? device.connectionProperties?.transportType
        let name = device.properties?.state?.name ?? device.deviceProperties?.name ?? hardware?.marketingName ?? "Device"
        let osVersion = device.properties?.software?.osVersionNumber?.stringValue ?? device.deviceProperties?.osVersionNumber ?? ""
        let reason = unavailabilityReason(for: device, platform: platform, lockState: lockState, isCabled: isCabled)

        let descriptor = DeviceDescriptor(
            id: DeviceID(device.identifier),
            name: name,
            kind: isSimulator ? .simulator : .physical,
            platform: platform,
            osVersion: osVersion,
            modelName: hardware?.marketingName ?? hardware?.productType ?? platform.rawValue,
            modelIdentifier: hardware?.productType,
            state: reason == nil ? .booted : .unavailable,
            backendID: backendID,
            unavailabilityReason: reason,
            connection: isSimulator ? nil : connectionKind(transport),
            // Only a real device has these; devicectl's simulated devices report none that means anything.
            serialNumber: isSimulator ? nil : hardware?.serialNumber.flatMap { $0.isEmpty ? nil : $0 },
            enclosureColor: isSimulator ? nil : hardware?.enclosureColor.flatMap(enclosureColor)
        )
        return DeviceRecord(
            descriptor: descriptor,
            udid: hardware?.udid,
            features: device.featureIdentifiers,
            isSimulator: isSimulator,
            transportType: transport,
            tunnelAddress: isSimulator ? nil : tunnelAddress(of: device)
        )
    }

    /// The finish of a device's housing as `DeviceDescriptor.enclosureColor` has it, or nil for a
    /// form Tether does not know.
    static func enclosureColor(_ value: JSONValue) -> String? {
        if case .number(let index)? = value["index"], let index = Int(exactly: index) { return String(index) }
        guard case .array(let values)? = value["rgb"], values.count == 3 else { return nil }
        let parts = values.compactMap { value -> UInt8? in
            guard case .number(let part) = value else { return nil }
            return UInt8(exactly: part)
        }
        guard parts.count == 3 else { return nil }
        return String(format: "#%02X%02X%02X", parts[0], parts[1], parts[2])
    }

    /// The device's address on the CoreDevice tunnel, or nil while there is no tunnel.
    static func tunnelAddress(of device: DCDevice) -> String? {
        let address = device.properties?.connection?.tunnelIPAddressString ?? device.connectionProperties?.tunnelIPAddress
        guard let address, !address.isEmpty else { return nil }
        return address
    }

    static func platform(deviceType: String?, platform: String?) -> DevicePlatform? {
        switch (deviceType?.lowercased(), platform?.lowercased()) {
        case ("ipad", _): .iPadOS
        case ("iphone", _), ("ipod", _): .iOS
        case ("applewatch", _), (_, "watchos"): .watchOS
        case ("appletv", _), (_, "tvos"): .tvOS
        case ("realitydevice", _), ("applevisionpro", _), (_, "xros"), (_, "visionos"): .visionOS
        case (_, "ios"): .iOS
        default: nil  // Macs and anything unknown.
        }
    }

    static func connectionKind(_ transportType: String?) -> DeviceConnection? {
        switch transportType {
        case "wired": .usb
        case "localNetwork": .wifi
        default: nil
        }
    }

    /// Nil when the device can be used. The text names the cause and the fix. `isCabled` is whether
    /// USB sees the device, which it also does while CoreDevice cannot reach it.
    static func unavailabilityReason(
        for device: DCDevice, platform: DevicePlatform, lockState: LockStateResult?, isCabled: Bool = false
    ) -> String? {
        let connection = device.properties?.connection
        let pairing = connection?.pairingState ?? device.connectionProperties?.pairingState
        if let pairing, pairing != "paired" {
            return DeviceDescriptor.notPairedReason
        }
        let state = connection?.state
        let transport = connection?.transportType ?? device.connectionProperties?.transportType
        if state == "unavailable" || transport == nil {
            // Asking for a cable would not help here: there is one.
            if isCabled { return pairing == nil ? DeviceDescriptor.notPairedReason : DeviceDescriptor.cabledButNotReadyReason }
            return platform == .watchOS
                ? "Not reachable: keep the paired iPhone connected and unlocked, and the watch on its charger nearby."
                : "Not connected: connect it with a cable, or put it on the same Wi-Fi network as this Mac."
        }
        if let developerMode = developerModeStatus(device), developerMode != "enabled" {
            return "Developer Mode is off: turn it on in Settings › Privacy & Security › Developer Mode, then restart the device."
        }
        let bootState = device.properties?.state?.bootState ?? device.deviceProperties?.bootState
        if let bootState, bootState != "booted" {
            return "Starting up or shutting down: wait for it to finish booting."
        }
        if lockState?.unlockedSinceBoot == false {
            return "Locked since it restarted: unlock it once with the passcode."
        }
        return nil
    }

    /// "enabled", "disabled" or another status word, from either JSON form.
    static func developerModeStatus(_ device: DCDevice) -> String? {
        if let status = device.properties?.state?.developerModeStatus {
            if let text = status.stringValue { return text }
            return status.objectKeys.first
        }
        return device.deviceProperties?.developerModeStatus
    }

    // MARK: Capabilities

    /// Whether these are the features of a device whose connection is down. `devicectl list
    /// devices` then lists only what can be done before connecting (connect, unpair, tags), not
    /// what the device can do; the full list appears once a command has connected it.
    static func wasListedBeforeConnecting(features: Set<String>) -> Bool {
        features.contains("com.apple.coredevice.feature.connectdevice")
    }

    /// What the device can do through devicectl alone, from the CoreDevice features it reports.
    /// Input and the UI tree come from the device's HID service or the driver and are added by
    /// the session (`liveInputCapabilities`).
    static func capabilities(features: Set<String>) -> DeviceCapabilities {
        var result: DeviceCapabilities = []
        func has(_ suffix: String) -> Bool { features.contains("com.apple.coredevice.feature.\(suffix)") }
        if has("capturescreenshot") { result.insert(.display) }
        if has("launchapplication") || has("applicationcontrol") || has("processcontrol") {
            result.insert(.apps)
            result.insert(.openURL)
        }
        if has("transferFiles") || has("filesystemoperation") { result.insert(.appData) }
        if has("listFiles") || has("filesystemoperation") { result.insert(.diagnosticReports) }
        if has("remote.devicecontrol.orientation") { result.insert(.rotation) }
        if has("customizeappearancesettings") || has("customizeuistyle") { result.insert(.settings) }
        if has("simulatelocation") { result.insert(.location) }
        return result
    }

    /// Whether the device's CoreDevice display service can stream its screen (iOS 27 onward).
    static func offersDisplayStream(features: Set<String>) -> Bool {
        features.contains("com.apple.coredevice.feature.startmediastream")
    }

    /// Whether the device offers the HID service live input goes to (dtuhidd's digitizer).
    static func offersLiveInput(features: Set<String>) -> Bool {
        features.contains(RemoteHIDInput.digitizerFeature)
    }

    /// What live input over the device's HID service gives, from the features it reports: the
    /// digitizer's touch (two fingers, so multi-touch, and the system's edge swipes), the
    /// hardware buttons, and the keyboard.
    static func liveInputCapabilities(features: Set<String>) -> DeviceCapabilities {
        guard offersLiveInput(features: features) else { return [] }
        var result: DeviceCapabilities = [.touch, .multiTouch, .systemActions]
        func has(_ suffix: String) -> Bool { features.contains("com.apple.coredevice.feature.\(suffix)") }
        if has("remote.hid.button") { result.insert(.hardwareButtons) }
        if has("remote.hid.keyboard") { result.insert(.keyboard) }
        return result
    }

    // MARK: Display

    static func screenState(displays: DisplaysResult?, lock: LockStateResult?) -> DeviceScreenState? {
        let light = displays?.backlightState ?? displays?.activePanel?.backlightState ?? displays?.primary?.backlightState
        let locked = lock?.passcodeRequired
        if light == "off" { return .asleep(locked: locked == true) }
        guard let locked else { return nil }
        if !locked { return .available }
        return light == "activeOn" || light == "activeDimmed" ? .locked : .asleep(locked: true)
    }

    static func displayInfo(_ result: DisplaysResult, fallbackScale: Double = 3) -> DisplayInfo? {
        guard let display = result.primary else { return nil }
        return displayInfo(display, fallbackScale: fallbackScale)
    }

    static func panel(_ display: DisplaysResult.Display) -> ActiveDisplay? {
        var panel = display
        panel.nativeSize = display.bounds?.last ?? display.nativeSize
        guard let id = display.displayId, let info = displayInfo(panel) else { return nil }
        let cover = display.primary == true
        return ActiveDisplay(id: id, name: cover ? "Cover" : "Inner", info: info, foldAxis: cover ? nil : .horizontal, isCover: cover)
    }

    private static func displayInfo(_ display: DisplaysResult.Display, fallbackScale: Double = 3) -> DisplayInfo? {
        guard let size = display.nativeSize, size.count == 2, size[0] > 0, size[1] > 0 else {
            return nil
        }
        // Native orientation is portrait for every iPhone and iPad screen Tether shows.
        let width = min(size[0], size[1])
        let height = max(size[0], size[1])
        return DisplayInfo(
            pixelSize: CGSize(width: width, height: height),
            scale: display.pointScale ?? fallbackScale,
            colorSpaceName: CGColorSpace.displayP3 as String
        )
    }

    // MARK: Orientation

    /// Maps devicectl's orientation names. Face up and face down keep the last upright
    /// orientation, which is what the interface shows.
    static func orientation(_ name: String?) -> DeviceOrientation? {
        switch name {
        case "portrait", "rot0": .portrait
        case "portraitUpsideDown", "rot180": .portraitUpsideDown
        case "landscapeLeft", "rot90": .landscapeLeft
        case "landscapeRight", "rot270": .landscapeRight
        default: nil
        }
    }

    static func orientation(from result: OrientationResult) -> DeviceOrientation? {
        orientation(result.deviceOrientationNonFlat) ?? orientation(result.deviceOrientation)
    }

    static func devicectlName(_ orientation: DeviceOrientation) -> String {
        switch orientation {
        case .portrait: "portrait"
        case .portraitUpsideDown: "portraitUpsideDown"
        case .landscapeLeft: "landscapeLeft"
        case .landscapeRight: "landscapeRight"
        }
    }

    // MARK: Apps

    static func appInfo(_ app: DCApp, runningPIDs: [String: Int32] = [:]) -> AppInfo {
        AppInfo(
            bundleID: app.bundleIdentifier,
            name: app.name ?? app.bundleIdentifier,
            version: app.version,
            isSystemApp: app.defaultApp == true || app.url.map(isSystemPath) == true,
            processID: runningPIDs[app.bundleIdentifier],
            // Only apps installed for development expose their data container to devicectl.
            isDeveloperApp: app.builtByDeveloper == true,
            isRemovable: app.removable
        )
    }

    /// Apps the user installs live in the data volume's bundle containers; the rest ship with
    /// the OS.
    private static func isSystemPath(_ url: String) -> Bool {
        !url.contains("/containers/Bundle/Application/")
    }

    /// Bundle identifier → process identifier, by matching each running executable to the app
    /// bundle that contains it.
    static func runningApps(_ processes: ProcessesResult, apps: [DCApp]) -> [String: Int32] {
        var bundles: [(prefix: String, bundleID: String)] = []
        for app in apps {
            guard let url = app.url else { continue }
            let prefix = url.hasSuffix("/") ? url : url + "/"
            bundles.append((prefix, app.bundleIdentifier))
        }
        // Longest prefix first, so an extension inside an app matches itself, not its app.
        bundles.sort { $0.prefix.count > $1.prefix.count }
        var result: [String: Int32] = [:]
        for process in processes.runningProcesses {
            guard let executable = process.executable else { continue }
            let normalized = executable.replacingOccurrences(of: "file:///private/var/", with: "file:///var/")
            for bundle in bundles {
                let prefix = bundle.prefix.replacingOccurrences(of: "file:///private/var/", with: "file:///var/")
                if normalized.hasPrefix(prefix) {
                    // An app's main executable sits directly inside the bundle.
                    if !normalized.dropFirst(prefix.count).contains("/") {
                        result[bundle.bundleID] = process.processIdentifier
                    }
                    break
                }
            }
        }
        return result
    }

    // MARK: Settings

    static func settings(from appearance: AppearanceResult) -> DeviceSettingsState {
        DeviceSettingsState(
            appearance: appearance.userInterfaceStyle.flatMap { Appearance(rawValue: $0.lowercased()) },
            contentSize: appearance.textSize.flatMap(contentSize),
            increaseContrast: appearance.increaseContrast,
            reduceMotion: appearance.reduceMotion?.enabled,
            reduceTransparency: appearance.reduceTransparency?.enabled,
            showBorders: appearance.showBorders?.enabled,
            colorFilter: appearance.colorFilter.flatMap(colorFilter),
            liquidGlass: appearance.liquidGlassOpacity
        )
    }

    static func colorFilter(_ state: AppearanceResult.ColorFilterState) -> ColorFilter? {
        guard let enabled = state.enabled else { return nil }
        guard enabled else { return ColorFilter.none }
        return state.type.flatMap { ColorFilter(rawValue: $0.lowercased()) }
    }

    /// devicectl reports the text size as a display name ("Large", "Accessibility Medium") and
    /// takes the hyphenated names `ContentSize` uses.
    static func contentSize(_ name: String) -> ContentSize? {
        func normalized(_ text: String) -> String { text.lowercased().filter(\.isLetter) }
        let key = normalized(name)
        return ContentSize.allCases.first { normalized($0.rawValue) == key }
    }

    /// devicectl arguments for `settings appearance`.
    static func appearanceArguments(_ setting: DeviceSetting) -> [String] {
        switch setting {
        case .appearance(let appearance):
            ["--mode", appearance.rawValue]
        case .contentSize(let size):
            size.isAccessibilitySize
                ? ["--larger-accessibility-sizes", "on", "--text-size", size.rawValue]
                : ["--text-size", size.rawValue]
        case .increaseContrast(let on):
            ["--increase-contrast", on ? "on" : "off"]
        case .reduceMotion(let on):
            ["--reduce-motion", on ? "on" : "off"]
        case .reduceTransparency(let on):
            ["--reduce-transparency", on ? "on" : "off"]
        case .showBorders(let on):
            ["--show-borders", on ? "on" : "off"]
        case .liquidGlass(let value):
            ["--liquid-glass-opacity", String(min(max(value, 0), 1))]
        case .colorFilter(let filter):
            filter == .none ? ["--color-filter", "off"] : ["--color-filter", "on", "--color-filter-type", filter.rawValue]
        // VoiceOver, slow animations, volume, audio routes, airplane mode and the emulator's
        // battery, network link and cellular radio have no devicectl setting.
        case .voiceOver, .slowAnimations, .volume, .audioOutput, .audioInput,
            .batteryLevel, .charger, .batteryStatus, .batteryHealth, .networkSpeed, .networkLatency,
            .cellularData, .cellularVoice, .signalStrength, .airplaneMode:
            []
        }
    }

    // MARK: Crash reports

    /// Maps the `systemCrashLogs` listing to reports, newest first. Directories and files that
    /// are not reports are left out.
    static func diagnosticReports(_ files: FilesResult) -> [DiagnosticReport] {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        let plainFormatter = ISO8601DateFormatter()
        var reports: [DiagnosticReport] = []
        for file in files.files {
            if file.resources?.isDirectory == true { continue }
            let path = file.relativePath ?? file.name
            let name = (path as NSString).lastPathComponent
            let lowered = name.lowercased()
            guard lowered.hasSuffix(".ips") || lowered.hasSuffix(".crash") || lowered.hasSuffix(".ips.ca.synced") else { continue }
            let date = file.metadata?.lastModDate.flatMap { formatter.date(from: $0) ?? plainFormatter.date(from: $0) } ?? .distantPast
            let bugType = file.metadata?.extendedAttributes?["bug_type"]
            // devicectl supplies file modification time, not the event time.
            // A later sync must not expose a previous session's report.
            var report = DiagnosticReport(
                id: path, kind: reportKind(bugType: bugType, name: name), name: name,
                processName: processName(fromReportName: name), date: date)
            report.dateIsEstimated = true
            reports.append(report)
        }
        return reports.sorted { $0.date > $1.date }
    }

    /// The `bug_type` written in every .ips header. 109 and 309 are crashes; 288 (stackshots of
    /// spins) and 409 are hangs, as is any report named after a hang. Everything else (298
    /// JetsamEvent, 202 resource limits, 308 user faults, analytics) is diagnostic. Seen on a
    /// phone: 145, 202, 206, 298, 305, 308, 309, 313, 509.
    static func reportKind(bugType: String?, name: String) -> DiagnosticReport.Kind {
        let lowered = name.lowercased()
        if lowered.contains("hang") || lowered.contains("spin") { return .hang }
        switch bugType {
        case "109", "309": return .crash
        case "288", "409": return .hang
        case .some: return .diagnostic
        case nil: return lowered.hasSuffix(".crash") ? .crash : .diagnostic
        }
    }

    /// "MyApp-2026-12-03-101500.ips" → "MyApp".
    static func processName(fromReportName name: String) -> String {
        // The date ends the process name; dots before it belong to the name (bundle IDs).
        if let range = name.range(of: #"-\d{4}-\d{2}-\d{2}-\d{6}"#, options: .regularExpression) {
            return String(name[..<range.lowerBound])
        }
        return name.components(separatedBy: ".").first ?? name
    }
}
