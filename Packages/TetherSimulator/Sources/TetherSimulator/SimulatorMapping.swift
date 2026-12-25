import CoreGraphics
import Foundation
import TetherCore
import TetherSimulatorBridge

/// What CoreSimulator reports about one simulator, as plain values.
struct SimulatorRecord: Hashable, Sendable {
    var udid: String
    var name: String
    /// SimDeviceState: 0 creating, 1 shutdown, 2 booting, 3 booted, 4 shutting down.
    var state: UInt
    var isAvailable: Bool
    var runtimeIdentifier: String?
    var runtimeVersion: String?
    var runtimePlatformIdentifier: String?
    var deviceTypeIdentifier: String?
    var deviceTypeName: String?
    var productFamily: String?
    var modelIdentifier: String?
    var mainScreenScale: Double
    /// The architectures its runtime supports.
    var runtimeArchitectures: [String] = []
    /// The built-in screens of its device type; 0 when unknown.
    var integratedScreenCount: UInt = 0
    /// Whether this Mac has a Metal device, which every simulator draws with.
    var hasMetal: Bool = false
    /// This boot was started slim (recorded by Tether; CoreSimulator does not say).
    var isSlim: Bool = false
    var serviceTier: SimulatorServiceTier?
    /// This boot is in a sandbox and was checked from outside (`SimulatorSandboxCheck`).
    var isSandboxed: Bool = false
    /// An agent made this simulator for its own session (recorded by Tether).
    var isTemporary: Bool = false
    /// Whether its runtime has a shared cache, or `.restartNeeded` (`SimulatorSharedCache`).
    var sharedCache: SharedCacheStatus?
    /// A build of its runtime's shared cache is running in this process (`SharedCacheBuilds`).
    var sharedCacheBuilding: Bool = false
}

/// Pure conversions between CoreSimulator's vocabulary and TetherCore's.
enum SimulatorMapping {
    static let backendID = "simulator"

    // Display, HID, orientation and extra screens need a live session.
    static func inventoryCapabilities(for platform: DevicePlatform) -> DeviceCapabilities {
        var capabilities: DeviceCapabilities = [.uiTree, .apps, .openURL, .systemActions, .settings, .appData, .diagnosticReports, .logs]
        if platform != .tvOS { capabilities.insert(.location) }
        return capabilities
    }

    static func state(raw: UInt) -> DeviceState {
        switch raw {
        case 1: .shutdown
        case 2: .booting
        case 3: .booted
        case 4: .shuttingDown
        default: .unavailable  // 0 is "creating"; anything else is new to us
        }
    }

    /// The platform from the runtime, refined by the device family (iPads run iPadOS).
    static func platform(runtimeIdentifier: String?, platformIdentifier: String?, productFamily: String?) -> DevicePlatform? {
        let haystack = [runtimeIdentifier, platformIdentifier].compactMap { $0?.lowercased() }.joined(separator: " ")
        let family = productFamily?.lowercased() ?? ""
        if haystack.contains("watchos") || haystack.contains("watchsimulator") || family.contains("watch") { return .watchOS }
        if haystack.contains("tvos") || haystack.contains("appletvsimulator") || family.contains("tv") { return .tvOS }
        if haystack.contains("xros") || haystack.contains("visionos") || haystack.contains("xrsimulator") || family.contains("vision") {
            return .visionOS
        }
        if haystack.contains("ios") || haystack.contains("iphonesimulator") || family.contains("iphone") || family.contains("ipad") {
            return family.contains("ipad") ? .iPadOS : .iOS
        }
        return nil
    }

    /// The descriptor for an available simulator, or nil for one whose runtime is missing.
    static func descriptor(for record: SimulatorRecord) -> DeviceDescriptor? {
        guard record.isAvailable,
            let platform = platform(
                runtimeIdentifier: record.runtimeIdentifier,
                platformIdentifier: record.runtimePlatformIdentifier,
                productFamily: record.productFamily
            )
        else { return nil }
        let state = state(raw: record.state)
        let osVersion = record.runtimeVersion ?? osVersion(fromRuntimeIdentifier: record.runtimeIdentifier) ?? ""
        var descriptor = DeviceDescriptor(
            id: DeviceID(record.udid),
            name: record.name,
            kind: .simulator,
            platform: platform,
            osVersion: osVersion,
            modelName: record.deviceTypeName ?? record.name,
            modelIdentifier: record.modelIdentifier.flatMap { $0.isEmpty ? nil : $0 },
            state: state,
            backendID: backendID,
            unavailabilityReason: state == .unavailable ? "The simulator is being created." : nil,
            isSlim: record.isSlim && (state == .booted || state == .booting),
            serviceTier: state == .booted || state == .booting ? record.serviceTier : nil,
            slimOffered: SimulatorSlimBoot.supports(platform: platform.rawValue, runtimeVersion: osVersion),
            sharedCache: record.sharedCache,
            runtimeID: record.runtimeIdentifier,
            sharedCacheBuilding: record.sharedCacheBuilding,
            isTemporary: record.isTemporary,
            inventoryCapabilities: inventoryCapabilities(for: platform)
        )
        if record.isSandboxed, state == .booted {
            descriptor.inventoryCapabilities = SimulatorSandbox.capabilities(descriptor.inventoryCapabilities ?? [])
        }
        descriptor.facts = facts(for: record)
        return descriptor
    }

    static func facts(for record: SimulatorRecord) -> DeviceFacts {
        DeviceFacts(
            deviceType: record.deviceTypeIdentifier,
            form: form(productFamily: record.productFamily, integratedScreens: record.integratedScreenCount),
            architectures: record.runtimeArchitectures, metal: record.hasMetal)
    }

    /// The shape from the device type's product family; two built-in screens make a foldable. An
    /// iPhone or iPad whose screens could not be read may be one, so it has no form.
    static func form(productFamily: String?, integratedScreens: UInt) -> DeviceFacts.Form? {
        switch productFamily {
        case "iPhone", "iPad":
            switch integratedScreens {
            case 0: nil
            case 1: productFamily == "iPhone" ? .phone : .tablet
            default: .foldable
            }
        case "Apple Watch": .watch
        case "Apple TV": .tv
        case "Apple Vision": .headset
        default: nil
        }
    }

    /// Descriptors for every available simulator, sorted by name then newest OS first.
    static func descriptors(for records: [SimulatorRecord]) -> [DeviceDescriptor] {
        records.compactMap(descriptor(for:)).sorted { lhs, rhs in
            if lhs.name != rhs.name { return lhs.name.localizedStandardCompare(rhs.name) == .orderedAscending }
            if lhs.osVersion != rhs.osVersion {
                return lhs.osVersion.compare(rhs.osVersion, options: .numeric) == .orderedDescending
            }
            return lhs.id.rawValue < rhs.id.rawValue
        }
    }

    /// "com.apple.CoreSimulator.SimRuntime.iOS-26-3" → "26.3".
    static func osVersion(fromRuntimeIdentifier identifier: String?) -> String? {
        guard let identifier, let last = identifier.split(separator: ".").last else { return nil }
        let parts = last.split(separator: "-").dropFirst()
        guard !parts.isEmpty, parts.allSatisfy({ Int($0) != nil }) else { return nil }
        return parts.joined(separator: ".")
    }

    /// Points-to-pixels scale, from the device type when it knows, else guessed from the width.
    static func displayScale(reported: Double, pixelWidth: Double) -> Double {
        if reported > 0 { return reported }
        return pixelWidth >= 1000 ? 3 : 2
    }

    /// A `CGColorSpace` name for IOSurface colour tags (the CoreVideo names), or nil for sRGB and
    /// anything not recognised, which the contract reads as sRGB.
    ///
    /// The ordinary tag, "P3_D65" primaries with the "IEC_sRGB" transfer function, is read as
    /// sRGB, although it names Display P3. The simulator puts that tag on its framebuffer
    /// whatever it draws, but the bytes in the buffer are sRGB values. Measured on an iOS 26.3
    /// iPhone 17 simulator with a Safari page: `background: #0088FF` (sRGB) gives the bytes
    /// 0, 136, 255; `background: color(display-p3 0 0.53333 1)`, a different colour, gives
    /// 0, 139, 255, so the browser's P3 colour was converted to sRGB before it reached the
    /// buffer; and pure P3 red `color(display-p3 1 0 0)` comes out as 255, 0, 0, clipped to the
    /// sRGB gamut. A UIKit system blue button gives 0, 136, 255 as well, which is #0088FF.
    /// Reading those bytes as Display P3 would show every colour too saturated, give a colour
    /// picker the wrong hex, and write screenshots that differ from `simctl io screenshot`
    /// (which stores the same bytes as sRGB). Wide-gamut, HDR and linear tags still describe
    /// what they say and are mapped as written.
    static func colorSpaceName(primaries: String?, transferFunction: String?) -> String? {
        let transfer = transferFunction ?? "IEC_sRGB"
        switch (primaries, transfer) {
        case ("P3_D65", "IEC_sRGB"): return nil
        case ("P3_D65", "Linear"): return CGColorSpace.linearDisplayP3 as String
        case ("P3_D65", "ITU_R_2100_PQ"): return CGColorSpace.displayP3_PQ as String
        case ("P3_D65", "ITU_R_2100_HLG"): return CGColorSpace.displayP3_HLG as String
        case ("ITU_R_2020", "ITU_R_2100_PQ"): return CGColorSpace.itur_2100_PQ as String
        case ("ITU_R_2020", "ITU_R_2100_HLG"): return CGColorSpace.itur_2100_HLG as String
        case ("ITU_R_2020", _): return CGColorSpace.itur_2020 as String
        case ("ITU_R_709_2", "Linear"): return CGColorSpace.linearSRGB as String
        default: return nil
        }
    }

    // MARK: Input

    /// A display point as a 0…1 fraction of the display, clamped to its edges.
    static func ratio(for point: CGPoint, in pointSize: CGSize) -> CGPoint {
        DigitizerFrame.ratio(for: point, in: pointSize)
    }

    /// The device has no cancel: a cancelled touch lifts the finger like an ended one.
    static func touchPhase(_ phase: TouchPhase) -> TSBTouchPhase {
        switch phase {
        case .began: .began
        case .moved: .moved
        case .ended, .cancelled: .ended
        }
    }

    static func digitizerEvent(_ event: DigitizerFrame.Event) -> TSBDigitizerEvent {
        switch event {
        case .start: .start
        case .position: .position
        case .end: .end
        }
    }

    /// A touch near the bottom of the upright picture can start the system Home gesture.
    static func digitizerHomeEdge(for point: CGPoint, in size: CGSize, orientation: DeviceOrientation) -> TSBDigitizerEdge {
        TSBDigitizerEdge(rawValue: UInt(DigitizerFrame.homeEdge(for: point, in: size, orientation: orientation).rawValue)) ?? .none
    }

    // MARK: Accessibility

    /// "AXButton" → "Button". Roles from the translator are macOS roles.
    static func role(fromAX role: String?) -> String {
        guard let role, !role.isEmpty else { return "Unknown" }
        return role.hasPrefix("AX") ? String(role.dropFirst(2)) : role
    }

    /// The label and value of a text field that has a placeholder. A SwiftUI field has no label
    /// and the translator gives its placeholder as the value while it is empty, so the field
    /// could be named only until something was typed. The placeholder names a field without a
    /// label, and the value is only what was typed: nil for an empty field.
    static func fieldText(label: String?, value: String?, placeholder: String?) -> (label: String?, value: String?) {
        guard let placeholder, !placeholder.isEmpty else { return (label, value) }
        return (label ?? placeholder, value == placeholder ? nil : value)
    }

    /// Traits worth showing an agent, from the subrole and state flags.
    static func traits(subrole: String?, selected: Bool, focused: Bool = false, verifiedFieldText: Bool = false) -> [String] {
        var traits: [String] = []
        if let subrole, !subrole.isEmpty {
            let trimmed = role(fromAX: subrole)
            let name = trimmed.prefix(1).lowercased() + trimmed.dropFirst()
            if name != "focused" && name != "nonSecure" { traits.append(name) }
        }
        if selected { traits.append("selected") }
        if focused { traits.append("focused") }
        if subrole == "AXSecureTextField" {
            traits.append("secure")
        } else if focused && verifiedFieldText && (subrole == nil || subrole == "AXSearchField") {
            traits.append("nonSecure")
        }
        return traits
    }

    // MARK: Apps

    /// One app from CoreSimulator's installed-apps dictionary.
    static func appInfo(bundleID: String, properties: [String: Any], processID: Int32? = nil) -> AppInfo {
        let name =
            nonEmpty(properties["CFBundleDisplayName"]) ?? nonEmpty(properties["CFBundleName"])
            ?? nonEmpty(properties["CFBundleExecutable"]) ?? bundleID
        let version = nonEmpty(properties["CFBundleShortVersionString"]) ?? nonEmpty(properties["CFBundleVersion"])
        let type = nonEmpty(properties["ApplicationType"])?.lowercased()
        let isSystem = type == "system" || type == "hidden" || (type == nil && bundleID.hasPrefix("com.apple."))
        // CoreSimulator says "1"/"0" (as strings) for apps installed with `simctl install` or
        // Xcode, and whether SpringBoard would let the user delete the app.
        let isDeveloper = flag(properties["IsDeveloperApp"]) ?? false
        let isRemovable = flag(properties["IsRemovable"])
        return AppInfo(
            bundleID: bundleID, name: name, version: version, isSystemApp: isSystem, processID: processID,
            isDeveloperApp: isDeveloper, isRemovable: isRemovable)
    }

    /// A CoreSimulator boolean: a number, a Bool, or "1"/"0"/"YES"/"NO" as a string.
    static func flag(_ value: Any?) -> Bool? {
        switch value {
        case let value as Bool: return value
        case let value as NSNumber: return value.boolValue
        case let value as String: return SimulatorGuest.bool(fromDefaults: value)
        default: return nil
        }
    }

    /// Where the app's bundle is on this Mac, from CoreSimulator's "Path" (or "Bundle" URL).
    static func bundleURL(fromProperties properties: [String: Any]) -> URL? {
        if let path = properties["Path"] as? String, !path.isEmpty { return URL(filePath: path, directoryHint: .isDirectory) }
        if let bundle = properties["Bundle"] as? String, let url = URL(string: bundle), url.isFileURL { return url }
        if let url = properties["Bundle"] as? URL, url.isFileURL { return url }
        return nil
    }

    /// Apps sorted by name, dropping entries that are not app dictionaries.
    static func appInfos(from installed: [String: [String: Any]]) -> [AppInfo] {
        installed.map { appInfo(bundleID: $0.key, properties: $0.value) }
            .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }

    /// Process identifier to bundle identifier for running apps, from `launchctl list` inside the
    /// simulator. App jobs are labelled "UIKitApplication:<bundle id>[<hex>][rb-legacy]".
    static func runningApps(fromLaunchctlList output: String) -> [Int32: String] {
        var result: [Int32: String] = [:]
        for line in output.split(whereSeparator: \.isNewline) {
            let columns = line.split(separator: "\t", omittingEmptySubsequences: false)
            guard columns.count >= 3, let pid = Int32(columns[0].trimmingCharacters(in: .whitespaces)) else { continue }
            let label = columns[2].trimmingCharacters(in: .whitespaces)
            guard let bundleID = bundleID(fromJobLabel: label) else { continue }
            result[pid] = bundleID
        }
        return result
    }

    static func appProcessID(bundleID: String, fromLaunchctlList output: String) throws -> Int32? {
        guard output.hasPrefix("PID\tStatus\tLabel"), output.contains("\n") else {
            throw DeviceError.operationFailed("Could not read running apps.")
        }
        let matches = runningApps(fromLaunchctlList: output).filter { $0.value == bundleID }
        guard matches.count <= 1, matches.keys.allSatisfy({ $0 > 0 }) else {
            throw DeviceError.operationFailed("Could not identify a single app process.")
        }
        return matches.keys.first
    }

    /// The bundle identifiers of the running apps, once each, in order.
    static func runningBundleIDs(fromLaunchctlList output: String) -> [String] {
        let running = runningApps(fromLaunchctlList: output)
        return Set(running.values).sorted()
    }

    static func bundleID(fromJobLabel label: String) -> String? {
        let prefix = "UIKitApplication:"
        guard label.hasPrefix(prefix) else { return nil }
        let rest = label.dropFirst(prefix.count)
        let bundleID = rest.prefix { $0 != "[" }
        return bundleID.isEmpty ? nil : String(bundleID)
    }

    /// `simctl launch` prints "<bundle id>: <pid>".
    static func processID(fromLaunchOutput output: String) -> Int32? {
        for line in output.split(whereSeparator: \.isNewline).reversed() {
            if let value = line.split(separator: ":").last.flatMap({ Int32($0.trimmingCharacters(in: .whitespaces)) }) {
                return value
            }
        }
        return nil
    }

    /// Environment for `simctl launch`: variables prefixed SIMCTL_CHILD_ are passed to the app.
    static func launchEnvironment(_ environment: [String: String]) -> [String: String] {
        Dictionary(uniqueKeysWithValues: environment.map { ("SIMCTL_CHILD_" + $0.key, $0.value) })
    }

    private static func nonEmpty(_ value: Any?) -> String? {
        guard let string = value as? String, !string.isEmpty else { return nil }
        return string
    }
}
