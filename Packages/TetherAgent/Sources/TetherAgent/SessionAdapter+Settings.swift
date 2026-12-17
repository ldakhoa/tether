import Foundation
import TetherCore
internal import TetherCoreFFI

// The settings and location half of `FfiSessionHost`: `TetherCore.DeviceSession`'s `settings()`,
// `settingsSupport()`, `apply(_:)`, `setSimulatedLocation(_:)` and `playRoute(_:speed:)`. The audio
// routes have no agent tool, so they never cross: a state drops them and a support list omits them.

extension SessionAdapter {
    func settings() async throws -> FfiSettingsState {
        try await bridging { FfiSettingsState(try await session.settings()) }
    }

    func settingsSupport() async -> FfiSettingsSupport {
        FfiSettingsSupport(await session.settingsSupport())
    }

    func applySetting(setting: FfiDeviceSetting) async throws {
        let change = DeviceSetting(setting)
        try await bridging { try await session.apply(change) }
    }

    func setSimulatedLocation(location: FfiGeoLocation?) async throws {
        let place = location.map(GeoLocation.init)
        try await bridging { try await session.setSimulatedLocation(place) }
    }

    func playRoute(route: [FfiGeoLocation], speed: Double) async throws {
        let path = route.map(GeoLocation.init)
        try await bridging { try await session.playRoute(path, speed: speed) }
    }
}

// MARK: Conversions

extension GeoLocation {
    init(_ location: FfiGeoLocation) {
        self.init(latitude: location.latitude, longitude: location.longitude)
    }
}

extension FfiGeoLocation {
    init(_ location: GeoLocation) {
        self.init(latitude: location.latitude, longitude: location.longitude)
    }
}

extension Appearance {
    init(_ value: FfiAppearance) {
        self =
            switch value {
            case .light: .light
            case .dark: .dark
            }
    }
}

extension FfiAppearance {
    init(_ value: Appearance) {
        self =
            switch value {
            case .light: .light
            case .dark: .dark
            }
    }
}

extension ContentSize {
    init(_ value: FfiContentSize) {
        self =
            switch value {
            case .extraSmall: .extraSmall
            case .small: .small
            case .medium: .medium
            case .large: .large
            case .extraLarge: .extraLarge
            case .extraExtraLarge: .extraExtraLarge
            case .extraExtraExtraLarge: .extraExtraExtraLarge
            case .accessibilityMedium: .accessibilityMedium
            case .accessibilityLarge: .accessibilityLarge
            case .accessibilityExtraLarge: .accessibilityExtraLarge
            case .accessibilityExtraExtraLarge: .accessibilityExtraExtraLarge
            case .accessibilityExtraExtraExtraLarge: .accessibilityExtraExtraExtraLarge
            }
    }
}

extension FfiContentSize {
    init(_ value: ContentSize) {
        self =
            switch value {
            case .extraSmall: .extraSmall
            case .small: .small
            case .medium: .medium
            case .large: .large
            case .extraLarge: .extraLarge
            case .extraExtraLarge: .extraExtraLarge
            case .extraExtraExtraLarge: .extraExtraExtraLarge
            case .accessibilityMedium: .accessibilityMedium
            case .accessibilityLarge: .accessibilityLarge
            case .accessibilityExtraLarge: .accessibilityExtraLarge
            case .accessibilityExtraExtraLarge: .accessibilityExtraExtraLarge
            case .accessibilityExtraExtraExtraLarge: .accessibilityExtraExtraExtraLarge
            }
    }
}

extension ColorFilter {
    init(_ value: FfiColorFilter) {
        self =
            switch value {
            case .none: .none
            case .grayscale: .grayscale
            case .protanopia: .protanopia
            case .deuteranopia: .deuteranopia
            case .tritanopia: .tritanopia
            }
    }
}

extension FfiColorFilter {
    init(_ value: ColorFilter) {
        self =
            switch value {
            case .none: .none
            case .grayscale: .grayscale
            case .protanopia: .protanopia
            case .deuteranopia: .deuteranopia
            case .tritanopia: .tritanopia
            }
    }
}

extension Charger {
    init(_ value: FfiCharger) {
        self =
            switch value {
            case .none: .none
            case .ac: .ac
            }
    }
}

extension FfiCharger {
    init(_ value: Charger) {
        self =
            switch value {
            case .none: .none
            case .ac: .ac
            }
    }
}

extension BatteryStatus {
    init(_ value: FfiBatteryStatus) {
        self =
            switch value {
            case .unknown: .unknown
            case .charging: .charging
            case .discharging: .discharging
            case .notCharging: .notCharging
            case .full: .full
            }
    }
}

extension FfiBatteryStatus {
    init(_ value: BatteryStatus) {
        self =
            switch value {
            case .unknown: .unknown
            case .charging: .charging
            case .discharging: .discharging
            case .notCharging: .notCharging
            case .full: .full
            }
    }
}

extension BatteryHealth {
    init(_ value: FfiBatteryHealth) {
        self =
            switch value {
            case .good: .good
            case .overheat: .overheat
            case .dead: .dead
            case .overvoltage: .overvoltage
            case .failure: .failure
            }
    }
}

extension FfiBatteryHealth {
    init(_ value: BatteryHealth) {
        self =
            switch value {
            case .good: .good
            case .overheat: .overheat
            case .dead: .dead
            case .overvoltage: .overvoltage
            case .failure: .failure
            }
    }
}

extension NetworkSpeed {
    init(_ value: FfiNetworkSpeed) {
        self.init(uploadKbps: value.uploadKbps, downloadKbps: value.downloadKbps)
    }
}

extension FfiNetworkSpeed {
    init(_ value: NetworkSpeed) {
        self.init(uploadKbps: value.uploadKbps, downloadKbps: value.downloadKbps)
    }
}

extension NetworkLatency {
    init(_ value: FfiNetworkLatency) {
        self.init(minimumMilliseconds: Int(value.minimumMs), maximumMilliseconds: Int(value.maximumMs))
    }
}

extension FfiNetworkLatency {
    init(_ value: NetworkLatency) {
        self.init(
            minimumMs: UInt32(clamping: value.minimumMilliseconds), maximumMs: UInt32(clamping: value.maximumMilliseconds))
    }
}

extension CellularState {
    init(_ value: FfiCellularState) {
        self =
            switch value {
            case .home: .home
            case .roaming: .roaming
            case .searching: .searching
            case .denied: .denied
            case .off: .off
            }
    }
}

extension FfiCellularState {
    init(_ value: CellularState) {
        self =
            switch value {
            case .home: .home
            case .roaming: .roaming
            case .searching: .searching
            case .denied: .denied
            case .off: .off
            }
    }
}

extension DeviceSetting {
    init(_ setting: FfiDeviceSetting) {
        self =
            switch setting {
            case .appearance(let value): .appearance(Appearance(value))
            case .contentSize(let value): .contentSize(ContentSize(value))
            case .increaseContrast(let on): .increaseContrast(on)
            case .reduceMotion(let on): .reduceMotion(on)
            case .reduceTransparency(let on): .reduceTransparency(on)
            case .showBorders(let on): .showBorders(on)
            case .voiceOver(let on): .voiceOver(on)
            case .slowAnimations(let on): .slowAnimations(on)
            case .colorFilter(let value): .colorFilter(ColorFilter(value))
            case .liquidGlass(let value): .liquidGlass(value)
            case .volume(let value): .volume(value)
            case .batteryLevel(let percent): .batteryLevel(Int(percent))
            case .charger(let value): .charger(Charger(value))
            case .batteryStatus(let value): .batteryStatus(BatteryStatus(value))
            case .batteryHealth(let value): .batteryHealth(BatteryHealth(value))
            case .networkSpeed(let value): .networkSpeed(NetworkSpeed(value))
            case .networkLatency(let value): .networkLatency(NetworkLatency(value))
            case .cellularData(let value): .cellularData(CellularState(value))
            case .cellularVoice(let value): .cellularVoice(CellularState(value))
            case .signalStrength(let level): .signalStrength(Int(level))
            case .airplaneMode(let on): .airplaneMode(on)
            }
    }
}

extension FfiSettingsState {
    init(_ state: DeviceSettingsState) {
        self.init(
            appearance: state.appearance.map(FfiAppearance.init),
            contentSize: state.contentSize.map(FfiContentSize.init),
            increaseContrast: state.increaseContrast,
            reduceMotion: state.reduceMotion,
            reduceTransparency: state.reduceTransparency,
            showBorders: state.showBorders,
            voiceOver: state.voiceOver,
            slowAnimations: state.slowAnimations,
            colorFilter: state.colorFilter.map(FfiColorFilter.init),
            liquidGlass: state.liquidGlass,
            liquidGlassTintOnly: state.liquidGlassControl == .clearOrTinted,
            volume: state.volume,
            batteryLevel: state.batteryLevel.map { UInt8(clamping: $0) },
            charger: state.charger.map(FfiCharger.init),
            batteryStatus: state.batteryStatus.map(FfiBatteryStatus.init),
            batteryHealth: state.batteryHealth.map(FfiBatteryHealth.init),
            networkSpeed: state.networkSpeed.map(FfiNetworkSpeed.init),
            networkLatency: state.networkLatency.map(FfiNetworkLatency.init),
            cellularData: state.cellularData.map(FfiCellularState.init),
            cellularVoice: state.cellularVoice.map(FfiCellularState.init),
            signalStrength: state.signalStrength.map { UInt8(clamping: $0) },
            airplaneMode: state.airplaneMode,
            wifiOnInAirplaneMode: state.wifiOnInAirplaneMode,
            simulatedLocation: state.simulatedLocation.map(FfiGeoLocation.init)
        )
    }
}

extension FfiSettingKey {
    /// The key the core knows; nil for the audio routes, which it leaves out.
    init?(_ key: DeviceSettingKey) {
        switch key {
        case .appearance: self = .appearance
        case .contentSize: self = .contentSize
        case .increaseContrast: self = .increaseContrast
        case .reduceMotion: self = .reduceMotion
        case .reduceTransparency: self = .reduceTransparency
        case .showBorders: self = .showBorders
        case .voiceOver: self = .voiceOver
        case .slowAnimations: self = .slowAnimations
        case .colorFilter: self = .colorFilter
        case .liquidGlass: self = .liquidGlass
        case .volume: self = .volume
        case .batteryLevel: self = .batteryLevel
        case .charger: self = .charger
        case .batteryStatus: self = .batteryStatus
        case .batteryHealth: self = .batteryHealth
        case .networkSpeed: self = .networkSpeed
        case .networkLatency: self = .networkLatency
        case .cellularData: self = .cellularData
        case .cellularVoice: self = .cellularVoice
        case .signalStrength: self = .signalStrength
        case .airplaneMode: self = .airplaneMode
        case .simulatedLocation: self = .simulatedLocation
        case .audioOutput, .audioInput: return nil
        }
    }
}

extension FfiSettingsSupport {
    init(_ support: DeviceSettingsSupport) {
        // Every key is listed, so the fallback only covers keys added later.
        let entries: [FfiSettingSupport] = DeviceSettingKey.allCases.compactMap { key in
            guard let ffiKey = FfiSettingKey(key) else { return nil }
            let entry = support[key]
            return FfiSettingSupport(key: ffiKey, supported: entry.isSupported, reason: entry.reason)
        }
        self.init(entries: entries, fallbackReason: support.fallbackReason)
    }
}
