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
        liquidGlassControl: LiquidGlassControl? = nil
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

    public init(engine: String? = nil, mirror: String? = nil, quality: String? = nil, input: String? = nil) {
        self.engine = engine
        self.mirror = mirror
        self.quality = quality
        self.input = input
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
