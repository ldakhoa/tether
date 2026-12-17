import Foundation

// Settings Tether changes on the device itself, for checking an app in Dark Mode, with large
// text, or at another place on the map.

public enum Appearance: String, Sendable, Codable, CaseIterable {
    case light
    case dark
}

/// The system text size. Raw values are the names the platform tools use.
public enum ContentSize: String, Sendable, Codable, CaseIterable, Comparable {
    case extraSmall = "extra-small"
    case small
    case medium
    /// The system default.
    case large
    case extraLarge = "extra-large"
    case extraExtraLarge = "extra-extra-large"
    case extraExtraExtraLarge = "extra-extra-extra-large"
    case accessibilityMedium = "accessibility-medium"
    case accessibilityLarge = "accessibility-large"
    case accessibilityExtraLarge = "accessibility-extra-large"
    case accessibilityExtraExtraLarge = "accessibility-extra-extra-large"
    case accessibilityExtraExtraExtraLarge = "accessibility-extra-extra-extra-large"

    public static func < (lhs: ContentSize, rhs: ContentSize) -> Bool { lhs.step < rhs.step }

    /// Position from smallest (0) to largest.
    public var step: Int { Self.allCases.firstIndex(of: self) ?? 0 }

    /// True for the larger sizes behind "Larger Accessibility Sizes".
    public var isAccessibilitySize: Bool { self >= .accessibilityMedium }
}

public struct GeoLocation: Hashable, Sendable, Codable {
    public var latitude: Double
    public var longitude: Double

    public init(latitude: Double, longitude: Double) {
        self.latitude = latitude
        self.longitude = longitude
    }

    public var isValid: Bool {
        (-90...90).contains(latitude) && (-180...180).contains(longitude)
    }
}

/// A colour filter the device applies to everything it draws, for checking a design against
/// the common kinds of colour blindness.
public enum ColorFilter: String, Sendable, Codable, CaseIterable {
    case none
    case grayscale
    /// Red-weak.
    case protanopia
    /// Green-weak.
    case deuteranopia
    /// Blue-weak.
    case tritanopia
}

/// The choices the device exposes for Liquid Glass.
public enum LiquidGlassControl: String, Sendable, Codable {
    case opacity
    case clearOrTinted
}

/// What an emulated battery is plugged into. The emulator's battery has only a mains (AC)
/// charger: it reports a USB or wireless one as AC.
public enum Charger: String, Sendable, Codable, CaseIterable {
    case none
    case ac
}

/// What an emulated battery says it is doing.
public enum BatteryStatus: String, Sendable, Codable, CaseIterable {
    case unknown
    case charging
    case discharging
    case notCharging = "not-charging"
    case full
}

/// The health an emulated battery reports, with the names Android's battery service uses.
public enum BatteryHealth: String, Sendable, Codable, CaseIterable {
    case good
    case overheat
    case dead
    case overvoltage
    /// An unspecified failure.
    case failure
}

/// How an emulator's cellular radio is registered, for data or for voice.
public enum CellularState: String, Sendable, Codable, CaseIterable {
    /// On the SIM's own network.
    case home
    case roaming
    case searching
    /// The network refused the registration.
    case denied
    /// Not registered at all.
    case off

    /// The signal strengths an emulator can be told to report, in Android's levels from none up.
    public static let signalStrengths = 0...4
}

/// How fast an Android emulator's own network link carries all of its traffic, in kilobits per
/// second each way. 0 means no limit. This is the emulator's link, not the capture proxy's
/// conditions, which slow only captured requests.
public struct NetworkSpeed: Hashable, Sendable, Codable {
    public var uploadKbps: Double
    public var downloadKbps: Double

    public init(uploadKbps: Double, downloadKbps: Double) {
        self.uploadKbps = uploadKbps
        self.downloadKbps = downloadKbps
    }

    /// The fastest speed the emulator accepts, in kbps.
    public static let maximumKbps: Double = 10_000_000

    /// The emulator's named speeds, slowest first; `full` is no limit.
    public static let presets: [(name: String, speed: NetworkSpeed)] = [
        ("gsm", NetworkSpeed(uploadKbps: 14.4, downloadKbps: 14.4)),
        ("hscsd", NetworkSpeed(uploadKbps: 14.4, downloadKbps: 57.6)),
        ("gprs", NetworkSpeed(uploadKbps: 28.8, downloadKbps: 57.6)),
        ("umts", NetworkSpeed(uploadKbps: 384, downloadKbps: 384)),
        ("edge", NetworkSpeed(uploadKbps: 473.6, downloadKbps: 473.6)),
        ("hsdpa", NetworkSpeed(uploadKbps: 5760, downloadKbps: 13980)),
        ("lte", NetworkSpeed(uploadKbps: 58000, downloadKbps: 173000)),
        ("evdo", NetworkSpeed(uploadKbps: 75000, downloadKbps: 280000)),
        ("full", NetworkSpeed(uploadKbps: 0, downloadKbps: 0)),
    ]

    public static let unlimited = NetworkSpeed(uploadKbps: 0, downloadKbps: 0)

    public static func preset(_ name: String) -> NetworkSpeed? {
        let name = name == "5g" ? "full" : name
        return presets.first { $0.name == name }?.speed
    }

    /// The preset these speeds match, if any.
    public var presetName: String? {
        Self.presets.first {
            abs($0.speed.uploadKbps - uploadKbps) < 0.05 && abs($0.speed.downloadKbps - downloadKbps) < 0.05
        }?.name
    }

    /// Each way is 0 (no limit) or from 1 kbps up to `maximumKbps`.
    public var isValid: Bool {
        func valid(_ kbps: Double) -> Bool { kbps == 0 || (1...Self.maximumKbps).contains(kbps) }
        return valid(uploadKbps) && valid(downloadKbps)
    }
}

/// The delay an Android emulator's own network link adds to all of its traffic: each packet
/// waits between the minimum and the maximum, in milliseconds.
public struct NetworkLatency: Hashable, Sendable, Codable {
    public var minimumMilliseconds: Int
    public var maximumMilliseconds: Int

    public init(minimumMilliseconds: Int, maximumMilliseconds: Int) {
        self.minimumMilliseconds = minimumMilliseconds
        self.maximumMilliseconds = maximumMilliseconds
    }

    /// The longest delay the emulator accepts, in milliseconds.
    public static let maximumMilliseconds = 10_000

    /// The emulator's named delays, shortest first; `none` adds no delay.
    public static let presets: [(name: String, latency: NetworkLatency)] = [
        ("none", NetworkLatency(minimumMilliseconds: 0, maximumMilliseconds: 0)),
        ("umts", NetworkLatency(minimumMilliseconds: 35, maximumMilliseconds: 200)),
        ("edge", NetworkLatency(minimumMilliseconds: 80, maximumMilliseconds: 400)),
        ("gsm", NetworkLatency(minimumMilliseconds: 150, maximumMilliseconds: 550)),
    ]

    public static let none = NetworkLatency(minimumMilliseconds: 0, maximumMilliseconds: 0)

    public static func preset(_ name: String) -> NetworkLatency? {
        presets.first { $0.name == name }?.latency
    }

    public var presetName: String? { Self.presets.first { $0.latency == self }?.name }

    public var isValid: Bool {
        minimumMilliseconds >= 0 && minimumMilliseconds <= maximumMilliseconds
            && maximumMilliseconds <= Self.maximumMilliseconds
    }
}

/// The Mac audio device a simulator or emulator plays through or listens to.
public enum AudioRoute: Hashable, Sendable, Codable {
    /// Whatever the Mac's system default is, following it when it changes.
    case system
    /// One audio device, by its Core Audio unique identifier.
    case device(uid: String)
}

/// One setting to change.
public enum DeviceSetting: Hashable, Sendable, Codable {
    case appearance(Appearance)
    case contentSize(ContentSize)
    case increaseContrast(Bool)
    case reduceMotion(Bool)
    case reduceTransparency(Bool)
    /// Outlines around buttons and controls ("Show Borders" in Accessibility).
    case showBorders(Bool)
    case voiceOver(Bool)
    /// Plays the device's animations about ten times slower, so a transition can be watched
    /// ("Slow Animations" in Simulator and Device Hub).
    case slowAnimations(Bool)
    case colorFilter(ColorFilter)
    /// How strongly the system's glass material is tinted, 0 (clear) to 1 (most opaque).
    case liquidGlass(Double)
    /// The device's sound volume, 0 to 1.
    case volume(Double)
    case audioOutput(AudioRoute)
    case audioInput(AudioRoute)
    /// An emulated battery's charge, 0 to 100 percent.
    case batteryLevel(Int)
    case charger(Charger)
    case batteryStatus(BatteryStatus)
    case batteryHealth(BatteryHealth)
    /// An Android emulator's own network link, which every connection goes through.
    case networkSpeed(NetworkSpeed)
    case networkLatency(NetworkLatency)
    /// An Android emulator's cellular radio, as data registers on it.
    case cellularData(CellularState)
    case cellularVoice(CellularState)
    /// An emulated signal strength, one of `CellularState.signalStrengths`.
    case signalStrength(Int)
    /// An Android device's airplane mode. The device keeps it through a restart, so it stays off
    /// the network until this is turned off again.
    case airplaneMode(Bool)
}

/// What the device's settings are now. A nil field means the device cannot report or change it.
public struct DeviceSettingsState: Hashable, Sendable, Codable {
    public var appearance: Appearance?
    public var contentSize: ContentSize?
    public var increaseContrast: Bool?
    public var reduceMotion: Bool?
    /// The place the device is told it is at; nil when it uses its real (or default) location.
    public var simulatedLocation: GeoLocation?
    public var reduceTransparency: Bool?
    public var showBorders: Bool?
    public var voiceOver: Bool?
    public var slowAnimations: Bool?
    public var colorFilter: ColorFilter?
    public var liquidGlass: Double?
    public var liquidGlassControl: LiquidGlassControl?
    public var volume: Double?
    public var audioOutput: AudioRoute?
    public var audioInput: AudioRoute?
    /// An emulated battery's charge in percent.
    public var batteryLevel: Int?
    public var charger: Charger?
    public var batteryStatus: BatteryStatus?
    public var batteryHealth: BatteryHealth?
    public var networkSpeed: NetworkSpeed?
    public var networkLatency: NetworkLatency?
    public var cellularData: CellularState?
    public var cellularVoice: CellularState?
    /// The signal level the device shows, one of `CellularState.signalStrengths`.
    public var signalStrength: Int?
    public var airplaneMode: Bool?
    /// Airplane mode is on but the device's Wi-Fi is on too, so it is still on the network.
    public var wifiOnInAirplaneMode: Bool

    public init(
        appearance: Appearance? = nil,
        contentSize: ContentSize? = nil,
        increaseContrast: Bool? = nil,
        reduceMotion: Bool? = nil,
        simulatedLocation: GeoLocation? = nil,
        reduceTransparency: Bool? = nil,
        showBorders: Bool? = nil,
        voiceOver: Bool? = nil,
        slowAnimations: Bool? = nil,
        colorFilter: ColorFilter? = nil,
        liquidGlass: Double? = nil,
        volume: Double? = nil,
        audioOutput: AudioRoute? = nil,
        audioInput: AudioRoute? = nil,
        liquidGlassControl: LiquidGlassControl? = nil,
        batteryLevel: Int? = nil,
        charger: Charger? = nil,
        batteryStatus: BatteryStatus? = nil,
        batteryHealth: BatteryHealth? = nil,
        networkSpeed: NetworkSpeed? = nil,
        networkLatency: NetworkLatency? = nil,
        cellularData: CellularState? = nil,
        cellularVoice: CellularState? = nil,
        signalStrength: Int? = nil,
        airplaneMode: Bool? = nil,
        wifiOnInAirplaneMode: Bool = false
    ) {
        self.appearance = appearance
        self.contentSize = contentSize
        self.increaseContrast = increaseContrast
        self.reduceMotion = reduceMotion
        self.simulatedLocation = simulatedLocation
        self.reduceTransparency = reduceTransparency
        self.showBorders = showBorders
        self.voiceOver = voiceOver
        self.slowAnimations = slowAnimations
        self.colorFilter = colorFilter
        self.liquidGlass = liquidGlass
        self.liquidGlassControl = liquidGlassControl
        self.volume = volume
        self.audioOutput = audioOutput
        self.audioInput = audioInput
        self.batteryLevel = batteryLevel
        self.charger = charger
        self.batteryStatus = batteryStatus
        self.batteryHealth = batteryHealth
        self.networkSpeed = networkSpeed
        self.networkLatency = networkLatency
        self.cellularData = cellularData
        self.cellularVoice = cellularVoice
        self.signalStrength = signalStrength
        self.airplaneMode = airplaneMode
        self.wifiOnInAirplaneMode = wifiOnInAirplaneMode
    }

    /// The state after `setting` is applied.
    public func applying(_ setting: DeviceSetting) -> DeviceSettingsState {
        var copy = self
        switch setting {
        case .appearance(let value): copy.appearance = value
        case .contentSize(let value): copy.contentSize = value
        case .increaseContrast(let value): copy.increaseContrast = value
        case .reduceMotion(let value): copy.reduceMotion = value
        case .reduceTransparency(let value): copy.reduceTransparency = value
        case .showBorders(let value): copy.showBorders = value
        case .voiceOver(let value): copy.voiceOver = value
        case .slowAnimations(let value): copy.slowAnimations = value
        case .colorFilter(let value): copy.colorFilter = value
        case .liquidGlass(let value):
            copy.liquidGlass = liquidGlassControl == .clearOrTinted ? (value >= 0.5 ? 1 : 0) : min(max(value, 0), 1)
        case .volume(let value): copy.volume = min(max(value, 0), 1)
        case .audioOutput(let value): copy.audioOutput = value
        case .audioInput(let value): copy.audioInput = value
        case .batteryLevel(let value): copy.batteryLevel = min(max(value, 0), 100)
        case .charger(let value): copy.charger = value
        case .batteryStatus(let value): copy.batteryStatus = value
        case .batteryHealth(let value): copy.batteryHealth = value
        case .networkSpeed(let value): copy.networkSpeed = value
        case .networkLatency(let value): copy.networkLatency = value
        case .cellularData(let value): copy.cellularData = value
        case .cellularVoice(let value): copy.cellularVoice = value
        case .signalStrength(let value):
            copy.signalStrength = min(max(value, CellularState.signalStrengths.lowerBound), CellularState.signalStrengths.upperBound)
        case .airplaneMode(let value):
            copy.airplaneMode = value
            // Turning airplane mode on turns Wi-Fi off; only a later read can say otherwise.
            copy.wifiOnInAirplaneMode = false
        }
        return copy
    }
}

/// How a session reaches its device, in words for the Info inspector. A nil field is not shown.
public struct SessionDiagnostics: Hashable, Sendable, Codable {
    /// What drives the device, e.g. "iOS Simulator".
    public var engine: String?
    /// Where the picture comes from, e.g. "CoreSimulator framebuffer" or "Screen capture · USB".
    public var mirror: String?
    /// e.g. "Lossless · native resolution".
    public var quality: String?
    /// "Ready", or the reason touches and keys cannot be sent right now.
    public var input: String?
    /// How the screen's elements are read, when a device has more than one way, e.g.
    /// "uiautomator dump (TetherAndroidAgent.dex not found)".
    public var uiReader: String?

    public init(
        engine: String? = nil, mirror: String? = nil, quality: String? = nil, input: String? = nil,
        uiReader: String? = nil
    ) {
        self.engine = engine
        self.mirror = mirror
        self.quality = quality
        self.input = input
        self.uiReader = uiReader
    }
}

// MARK: - Which settings a device supports

/// Names one setting, for asking a device whether it supports it.
public enum DeviceSettingKey: String, Sendable, Codable, CodingKeyRepresentable, CaseIterable {
    case appearance
    case contentSize
    case increaseContrast
    case reduceMotion
    case reduceTransparency
    case showBorders
    case voiceOver
    case slowAnimations
    case colorFilter
    case liquidGlass
    case volume
    case audioOutput
    case audioInput
    case batteryLevel
    case charger
    case batteryStatus
    case batteryHealth
    case networkSpeed
    case networkLatency
    case cellularData
    case cellularVoice
    case signalStrength
    case airplaneMode
    /// `setSimulatedLocation(_:)` and `playRoute(_:speed:)`.
    case simulatedLocation
}

extension DeviceSetting {
    /// Which setting this changes.
    public var key: DeviceSettingKey {
        switch self {
        case .appearance: .appearance
        case .contentSize: .contentSize
        case .increaseContrast: .increaseContrast
        case .reduceMotion: .reduceMotion
        case .reduceTransparency: .reduceTransparency
        case .showBorders: .showBorders
        case .voiceOver: .voiceOver
        case .slowAnimations: .slowAnimations
        case .colorFilter: .colorFilter
        case .liquidGlass: .liquidGlass
        case .volume: .volume
        case .audioOutput: .audioOutput
        case .audioInput: .audioInput
        case .batteryLevel: .batteryLevel
        case .charger: .charger
        case .batteryStatus: .batteryStatus
        case .batteryHealth: .batteryHealth
        case .networkSpeed: .networkSpeed
        case .networkLatency: .networkLatency
        case .cellularData: .cellularData
        case .cellularVoice: .cellularVoice
        case .signalStrength: .signalStrength
        case .airplaneMode: .airplaneMode
        }
    }
}

extension DeviceSettingsState {
    /// Whether the field for `key` has a value. The simulated location is nil whenever the device
    /// uses its own location, so for it this says only whether one is set.
    public func reports(_ key: DeviceSettingKey) -> Bool {
        switch key {
        case .appearance: appearance != nil
        case .contentSize: contentSize != nil
        case .increaseContrast: increaseContrast != nil
        case .reduceMotion: reduceMotion != nil
        case .reduceTransparency: reduceTransparency != nil
        case .showBorders: showBorders != nil
        case .voiceOver: voiceOver != nil
        case .slowAnimations: slowAnimations != nil
        case .colorFilter: colorFilter != nil
        case .liquidGlass: liquidGlass != nil
        case .volume: volume != nil
        case .audioOutput: audioOutput != nil
        case .audioInput: audioInput != nil
        case .batteryLevel: batteryLevel != nil
        case .charger: charger != nil
        case .batteryStatus: batteryStatus != nil
        case .batteryHealth: batteryHealth != nil
        case .networkSpeed: networkSpeed != nil
        case .networkLatency: networkLatency != nil
        case .cellularData: cellularData != nil
        case .cellularVoice: cellularVoice != nil
        case .signalStrength: signalStrength != nil
        case .airplaneMode: airplaneMode != nil
        case .simulatedLocation: simulatedLocation != nil
        }
    }
}

/// Whether a device can change one setting, and if not, why.
public enum SettingSupport: Hashable, Sendable, Codable {
    case supported
    /// `reason` is one user-facing sentence, e.g. "The iOS Simulator's display does not apply colour filters."
    case unsupported(reason: String)

    public var isSupported: Bool {
        if case .supported = self { true } else { false }
    }

    /// Why the setting cannot be changed; nil when it can.
    public var reason: String? {
        if case .unsupported(let reason) = self { reason } else { nil }
    }
}

/// Which settings a device can change, with a reason for each one it cannot.
public struct DeviceSettingsSupport: Hashable, Sendable, Codable {
    /// Settings missing from here are unsupported with `fallbackReason`.
    public var entries: [DeviceSettingKey: SettingSupport]
    public var fallbackReason: String

    public init(_ entries: [DeviceSettingKey: SettingSupport] = [:], fallbackReason: String = "This device does not report this setting.") {
        self.entries = entries
        self.fallbackReason = fallbackReason
    }

    public subscript(key: DeviceSettingKey) -> SettingSupport {
        get { entries[key] ?? .unsupported(reason: fallbackReason) }
        set { entries[key] = newValue }
    }

    public func isSupported(_ key: DeviceSettingKey) -> Bool { self[key].isSupported }

    /// Why `key` cannot be changed; nil when it can.
    public func reason(for key: DeviceSettingKey) -> String? { self[key].reason }

    public var supportedKeys: [DeviceSettingKey] { DeviceSettingKey.allCases.filter(isSupported) }

    /// The emulated battery, network link and cellular radio, which only an Android emulator has.
    public static let emulatorOnlyKeys: [DeviceSettingKey] = [
        .batteryLevel, .charger, .batteryStatus, .batteryHealth, .networkSpeed, .networkLatency,
        .cellularData, .cellularVoice, .signalStrength,
    ]

    /// Why a device that is not an Android emulator cannot change `emulatorOnlyKeys`.
    public static let noEmulatedBatteryReason = "Only an Android emulator has an emulated battery, network link and cellular radio."

    /// Every setting unsupported for the same reason.
    public static func none(reason: String) -> DeviceSettingsSupport {
        DeviceSettingsSupport([:], fallbackReason: reason)
    }

    /// What can be inferred from a settings read: a field with a value is supported, a nil one is
    /// not (with `fallbackReason`). The simulated location goes by `supportsLocation` instead,
    /// because its field is nil whenever no location is set.
    public static func inferred(
        from state: DeviceSettingsState,
        supportsLocation: Bool,
        fallbackReason: String = "This device does not report this setting."
    ) -> DeviceSettingsSupport {
        var support = DeviceSettingsSupport([:], fallbackReason: fallbackReason)
        for key in DeviceSettingKey.allCases where key != .simulatedLocation && state.reports(key) {
            support[key] = .supported
        }
        support[.simulatedLocation] = supportsLocation ? .supported : .unsupported(reason: "This device cannot simulate a location.")
        return support
    }
}
