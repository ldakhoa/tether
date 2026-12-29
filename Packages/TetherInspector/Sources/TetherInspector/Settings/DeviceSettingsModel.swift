import Foundation
import Observation
import TetherCore

extension ContentSize {
    /// The name the system's Text Size setting uses.
    public var title: String {
        switch self {
        case .extraSmall: "Extra Small"
        case .small: "Small"
        case .medium: "Medium"
        case .large: "Large (Default)"
        case .extraLarge: "Extra Large"
        case .extraExtraLarge: "Extra Extra Large"
        case .extraExtraExtraLarge: "Extra Extra Extra Large"
        case .accessibilityMedium: "Accessibility Medium"
        case .accessibilityLarge: "Accessibility Large"
        case .accessibilityExtraLarge: "Accessibility Extra Large"
        case .accessibilityExtraExtraLarge: "Accessibility XX Large"
        case .accessibilityExtraExtraExtraLarge: "Accessibility XXX Large"
        }
    }

    /// The font-size label for `platform`: Dynamic Type names on Apple platforms, font-scale
    /// percentages on Android.
    public func title(for platform: DevicePlatform) -> String {
        guard platform == .android else { return title }
        return switch self {
        case .extraSmall: "80%"
        case .small: "85%"
        case .medium: "90%"
        case .large: "100% (Default)"
        case .extraLarge: "115%"
        case .extraExtraLarge: "130%"
        case .extraExtraExtraLarge: "150%"
        case .accessibilityMedium: "170%"
        case .accessibilityLarge: "185%"
        case .accessibilityExtraLarge: "200%"
        case .accessibilityExtraExtraLarge: "225%"
        case .accessibilityExtraExtraExtraLarge: "250%"
        }
    }
}

/// A named place for the location presets.
public struct LocationPreset: Identifiable, Hashable, Sendable {
    public var name: String
    public var location: GeoLocation
    public var id: String { name }

    public init(name: String, location: GeoLocation) {
        self.name = name
        self.location = location
    }

    public static let all: [LocationPreset] = [
        LocationPreset(name: "Cupertino", location: GeoLocation(latitude: 37.3349, longitude: -122.0090)),
        LocationPreset(name: "New York", location: GeoLocation(latitude: 40.7580, longitude: -73.9855)),
        LocationPreset(name: "London", location: GeoLocation(latitude: 51.5072, longitude: -0.1276)),
        LocationPreset(name: "Paris", location: GeoLocation(latitude: 48.8584, longitude: 2.2945)),
        LocationPreset(name: "Tokyo", location: GeoLocation(latitude: 35.6812, longitude: 139.7671)),
        LocationPreset(name: "Sydney", location: GeoLocation(latitude: -33.8568, longitude: 151.2153)),
        LocationPreset(name: "São Paulo", location: GeoLocation(latitude: -23.5505, longitude: -46.6333)),
        LocationPreset(name: "Cape Town", location: GeoLocation(latitude: -33.9249, longitude: 18.4241)),
    ]
}

/// How fast a GPX route is played.
public struct RouteSpeed: Identifiable, Hashable, Sendable {
    public var name: String
    public var kilometresPerHour: Double
    public var id: String { name }

    public static let walking = RouteSpeed(name: "Walking", kilometresPerHour: 5)
    public static let cycling = RouteSpeed(name: "Cycling", kilometresPerHour: 18)
    public static let driving = RouteSpeed(name: "Driving", kilometresPerHour: 50)
    public static let presets: [RouteSpeed] = [.walking, .cycling, .driving]
}

/// State and actions behind the Device Settings tab.
@Observable @MainActor
public final class DeviceSettingsModel {
    public let session: any DeviceSession
    /// The Calls and Messages card, on an Android emulator.
    public let emulatorEvents: EmulatorEventsModel?
    /// The Snapshots card, on a running Android emulator whose snapshots Tether can reach.
    public let emulatorSnapshots: EmulatorSnapshotsModel?

    /// The settings as last read, with a change shown at once while it is applied.
    public var state: DeviceSettingsState? {
        guard var current = confirmedState else { return nil }
        if let inFlightSetting { current = current.applying(inFlightSetting) }
        return pendingSettings.reduce(current) { $0.applying($1) }
    }
    public private(set) var hasLoaded = false
    /// Settings being applied or waiting to be applied.
    public var applying: Set<SettingField> {
        var fields = Set(pendingSettings.map(SettingField.init))
        if let inFlightSetting { fields.insert(SettingField(inFlightSetting)) }
        return fields
    }
    public var errorMessage: String?

    private var confirmedState: DeviceSettingsState?
    private var inFlightSetting: DeviceSetting?
    private var pendingSettings: [DeviceSetting] = []
    @ObservationIgnored private var settingsTask: Task<Void, Never>?
    @ObservationIgnored private var settingsRevision = 0
    @ObservationIgnored private var signalCheck: Task<Void, Never>?
    /// How long after a new signal strength the settings are read again: the device can take
    /// half a minute to show it, and may not keep it.
    @ObservationIgnored var signalCheckDelay = Duration.seconds(31)

    public var latitudeText = ""
    public var longitudeText = ""
    /// Route speed in kilometres per hour, as typed.
    public var speedText = "5"
    public private(set) var isChangingLocation = false
    /// What the last route did, e.g. "Playing Commute.gpx: 120 points at 18 km/h".
    public private(set) var routeStatus: String?

    /// One field of `DeviceSettingsState` that a control changes.
    public enum SettingField: Hashable, Sendable, CaseIterable {
        case appearance, liquidGlass, colorFilter, contentSize, reduceMotion, increaseContrast
        case showBorders, reduceTransparency, voiceOver, slowAnimations, volume, audioOutput, audioInput
        case batteryLevel, charger, batteryStatus, batteryHealth, networkSpeed, networkLatency
        case cellularData, cellularVoice, signalStrength
        case airplaneMode

        public init(_ setting: DeviceSetting) {
            switch setting {
            case .appearance: self = .appearance
            case .liquidGlass: self = .liquidGlass
            case .colorFilter: self = .colorFilter
            case .contentSize: self = .contentSize
            case .reduceMotion: self = .reduceMotion
            case .increaseContrast: self = .increaseContrast
            case .showBorders: self = .showBorders
            case .reduceTransparency: self = .reduceTransparency
            case .voiceOver: self = .voiceOver
            case .slowAnimations: self = .slowAnimations
            case .volume: self = .volume
            case .audioOutput: self = .audioOutput
            case .audioInput: self = .audioInput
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
            }
        }

        /// Whether the device reports this field, so its control can change it.
        public func isReported(in state: DeviceSettingsState) -> Bool {
            switch self {
            case .appearance: state.appearance != nil
            case .liquidGlass: state.liquidGlass != nil
            case .colorFilter: state.colorFilter != nil
            case .contentSize: state.contentSize != nil
            case .reduceMotion: state.reduceMotion != nil
            case .increaseContrast: state.increaseContrast != nil
            case .showBorders: state.showBorders != nil
            case .reduceTransparency: state.reduceTransparency != nil
            case .voiceOver: state.voiceOver != nil
            case .slowAnimations: state.slowAnimations != nil
            case .volume: state.volume != nil
            case .audioOutput: state.audioOutput != nil
            case .audioInput: state.audioInput != nil
            case .batteryLevel: state.batteryLevel != nil
            case .charger: state.charger != nil
            case .batteryStatus: state.batteryStatus != nil
            case .batteryHealth: state.batteryHealth != nil
            case .networkSpeed: state.networkSpeed != nil
            case .networkLatency: state.networkLatency != nil
            case .cellularData: state.cellularData != nil
            case .cellularVoice: state.cellularVoice != nil
            case .signalStrength: state.signalStrength != nil
            case .airplaneMode: state.airplaneMode != nil
            }
        }
    }

    public let audioDevices: any AudioDeviceProvider
    /// The Mac's output and input devices, read on `refresh()`.
    public private(set) var outputDevices: [AudioDevice] = []
    public private(set) var inputDevices: [AudioDevice] = []
    /// The name of the GPX file being played, while the device follows it.
    public private(set) var routeName: String?

    public init(session: any DeviceSession, audioDevices: any AudioDeviceProvider = CoreAudioDeviceProvider()) {
        emulatorEvents = session.capabilities.contains(.emulatorEvents) ? EmulatorEventsModel(session: session) : nil
        emulatorSnapshots =
            if let snapshots = session as? any EmulatorSnapshotSession,
               session.device.kind == .emulator, snapshots.snapshotsUnsupportedReason == nil {
                EmulatorSnapshotsModel(session: snapshots)
            } else {
                nil
            }
        self.session = session
        self.audioDevices = audioDevices
    }

    /// Whether the device reported a value for this control.
    public func canChange(_ field: SettingField) -> Bool {
        guard let state else { return false }
        return field.isReported(in: state)
    }

    /// What the Location pop-up shows: "None", a preset's name, the route's file name, or "Custom".
    public var locationSummary: String {
        guard let location = state?.simulatedLocation else { return "None" }
        if let routeName { return routeName }
        if let preset = LocationPreset.all.first(where: { $0.location == location }) { return preset.name }
        return "Custom"
    }

    public var isAndroid: Bool { session.device.platform == .android }
    public var supportsSettings: Bool { session.capabilities.contains(.settings) }
    public var supportsLocation: Bool { session.capabilities.contains(.location) }
    var showsSplitView: Bool {
        guard session.capabilities.contains(.uiTree) else { return false }
        return session.device.platform == .iPadOS
            || (session.device.platform == .iOS && session.capabilities.contains(.foldable))
    }

    public var isSupported: Bool { supportsSettings || supportsLocation || session.supportsUtilities || showsSplitView }

    /// Display & accessibility rows relevant to this device's platform. Android leaves out
    /// Apple-only controls (Liquid Glass, Show Borders, Reduce Transparency, VoiceOver).
    public var visibleDisplayFields: [SettingField] {
        if isAndroid {
            [.appearance, .colorFilter, .contentSize, .reduceMotion, .increaseContrast, .slowAnimations]
        } else {
            [
                .appearance, .liquidGlass, .colorFilter, .contentSize, .reduceMotion,
                .increaseContrast, .showBorders, .reduceTransparency, .voiceOver, .slowAnimations,
            ]
        }
    }

    /// Display & accessibility rows reported as available by this device. Unavailable fields
    /// are omitted rather than shown disabled.
    public var availableDisplayFields: [SettingField] {
        guard supportsSettings else { return [] }
        return visibleDisplayFields.filter { canChange($0) }
    }

    /// Sound & audio-route rows reported as available by this device.
    public var availableSoundFields: [SettingField] {
        guard supportsSettings else { return [] }
        let candidates: [SettingField] = showsAudioRoutes ? [.volume, .audioOutput, .audioInput] : [.volume]
        return candidates.filter { canChange($0) }
    }

    /// The emulated battery's rows, on an Android emulator.
    public var availableBatteryFields: [SettingField] {
        guard supportsSettings else { return [] }
        return [SettingField.batteryLevel, .charger, .batteryStatus, .batteryHealth].filter { canChange($0) }
    }

    /// The emulator's own network link: its speed and latency, on an Android emulator.
    public var availableNetworkLinkFields: [SettingField] {
        guard supportsSettings else { return [] }
        return [SettingField.networkSpeed, .networkLatency].filter { canChange($0) }
    }

    /// The emulator's cellular radio: how data and voice are registered, and its signal strength.
    public var availableCellularFields: [SettingField] {
        guard supportsSettings else { return [] }
        return [SettingField.cellularData, .cellularVoice, .signalStrength].filter { canChange($0) }
    }

    /// Airplane mode, on an Android device Tether would still reach with it on.
    public var availableConnectionFields: [SettingField] {
        guard supportsSettings else { return [] }
        return [SettingField.airplaneMode].filter { canChange($0) }
    }

    /// Whether the Location card is shown: omitted whenever the device cannot simulate location.
    public var showsLocationCard: Bool { supportsLocation }

    /// Mac audio Output/Input routing is simulator-only; Android controls media volume only.
    public var showsAudioRoutes: Bool { !isAndroid }

    /// Whether at least one setting or location control is available to show.
    public var hasAvailableControls: Bool {
        !availableDisplayFields.isEmpty || showsLocationCard || !availableSoundFields.isEmpty
            || !availableBatteryFields.isEmpty || !availableNetworkLinkFields.isEmpty || !availableCellularFields.isEmpty
            || !availableConnectionFields.isEmpty
            || emulatorEvents != nil || emulatorSnapshots != nil || session.supportsUtilities || showsSplitView
    }

    /// Platform-idiomatic row title for `field`.
    public func title(for field: SettingField) -> String {
        if isAndroid {
            return switch field {
            case .appearance: "Theme"
            case .liquidGlass: "Liquid Glass"
            case .colorFilter: "Color Correction"
            case .contentSize: "Font Size"
            case .reduceMotion: "Remove Animations"
            case .increaseContrast: "High Contrast Text"
            case .showBorders: "Show Borders"
            case .reduceTransparency: "Reduce Transparency"
            case .voiceOver: "TalkBack"
            case .slowAnimations: "Slow Animations"
            case .volume: "Media Volume"
            case .audioOutput: "Output"
            case .audioInput: "Input"
            case .batteryLevel: "Level"
            case .charger: "Charger"
            case .batteryStatus: "Status"
            case .batteryHealth: "Health"
            case .networkSpeed: "Speed"
            case .networkLatency: "Latency"
            case .cellularData: "Data"
            case .cellularVoice: "Voice"
            case .signalStrength: "Signal"
            case .airplaneMode: "Airplane Mode"
            }
        }
        return switch field {
        case .appearance: "Appearance"
        case .liquidGlass: "Liquid Glass"
        case .colorFilter: "Color Filter"
        case .contentSize: "Text Size"
        case .reduceMotion: "Reduce Motion"
        case .increaseContrast: "Increase Contrast"
        case .showBorders: "Show Borders"
        case .reduceTransparency: "Reduce Transparency"
        case .voiceOver: "VoiceOver"
        case .slowAnimations: "Slow Animations"
        case .volume: "Sound"
        case .audioOutput: "Output"
        case .audioInput: "Input"
        case .batteryLevel: "Level"
        case .charger: "Charger"
        case .batteryStatus: "Status"
        case .batteryHealth: "Health"
        case .networkSpeed: "Speed"
        case .networkLatency: "Latency"
        case .cellularData: "Data"
        case .cellularVoice: "Voice"
        case .signalStrength: "Signal"
        case .airplaneMode: "Airplane Mode"
        }
    }

    // MARK: Emulated cellular radio

    /// "Home", "Roaming", "Searching", "Denied" or "Off".
    public static func title(for state: CellularState) -> String {
        switch state {
        case .home: "Home"
        case .roaming: "Roaming"
        case .searching: "Searching"
        case .denied: "Denied"
        case .off: "Off"
        }
    }

    /// "0 (None)" to "4 (Great)", with Android's names for the levels.
    public static func signalTitle(_ level: Int) -> String {
        let names = ["None", "Poor", "Moderate", "Good", "Great"]
        guard names.indices.contains(level) else { return String(level) }
        return "\(level) (\(names[level]))"
    }

    // MARK: Emulated network link

    /// Custom speeds in kbps and latencies in milliseconds, as typed.
    public var uploadKbpsText = ""
    public var downloadKbpsText = ""
    public var minimumLatencyText = ""
    public var maximumLatencyText = ""

    /// The typed speeds, when each is 0 (no limit) or 1 to the emulator's maximum.
    public var enteredNetworkSpeed: NetworkSpeed? {
        guard let upload = Self.number(uploadKbpsText), let download = Self.number(downloadKbpsText) else { return nil }
        let speed = NetworkSpeed(uploadKbps: upload, downloadKbps: download)
        return speed.isValid ? speed : nil
    }

    public var networkSpeedValidationMessage: String? {
        if uploadKbpsText.isEmpty && downloadKbpsText.isEmpty { return nil }
        return enteredNetworkSpeed == nil
            ? "Each speed is 0 (no limit) or 1 to \(Int(NetworkSpeed.maximumKbps).formatted()) kbps." : nil
    }

    /// The typed latencies, when both are whole milliseconds within the emulator's limit and
    /// the minimum is no more than the maximum.
    public var enteredNetworkLatency: NetworkLatency? {
        guard let minimum = Int(minimumLatencyText.trimmingCharacters(in: .whitespaces)),
            let maximum = Int(maximumLatencyText.trimmingCharacters(in: .whitespaces))
        else { return nil }
        let latency = NetworkLatency(minimumMilliseconds: minimum, maximumMilliseconds: maximum)
        return latency.isValid ? latency : nil
    }

    public var networkLatencyValidationMessage: String? {
        if minimumLatencyText.isEmpty && maximumLatencyText.isEmpty { return nil }
        return enteredNetworkLatency == nil
            ? "Enter whole milliseconds from 0 to \(NetworkLatency.maximumMilliseconds.formatted()), the minimum no more than the maximum." : nil
    }

    /// Fills the custom fields with what the emulator uses now.
    public func fillNetworkLink() {
        if let speed = state?.networkSpeed {
            uploadKbpsText = Self.format(speed.uploadKbps)
            downloadKbpsText = Self.format(speed.downloadKbps)
        }
        if let latency = state?.networkLatency {
            minimumLatencyText = String(latency.minimumMilliseconds)
            maximumLatencyText = String(latency.maximumMilliseconds)
        }
    }

    /// "LTE", "No Limit", or "1,000 ↑ 500 ↓ kbps".
    public static func title(for speed: NetworkSpeed) -> String {
        if let name = speed.presetName { return speedPresetTitle(name) }
        let up = speed.uploadKbps == 0 ? "∞" : format(speed.uploadKbps)
        let down = speed.downloadKbps == 0 ? "∞" : format(speed.downloadKbps)
        return "\(up) ↑ \(down) ↓ kbps"
    }

    /// "None", "GSM", or "100–300 ms".
    public static func title(for latency: NetworkLatency) -> String {
        if let name = latency.presetName { return latencyPresetTitle(name) }
        if latency.minimumMilliseconds == latency.maximumMilliseconds { return "\(latency.minimumMilliseconds) ms" }
        return "\(latency.minimumMilliseconds)–\(latency.maximumMilliseconds) ms"
    }

    public static func speedPresetTitle(_ name: String) -> String {
        name == "full" ? "No Limit" : name.uppercased()
    }

    public static func latencyPresetTitle(_ name: String) -> String {
        name == "none" ? "None" : name.uppercased()
    }

    // MARK: Settings

    public func refresh() async {
        defer { hasLoaded = true }
        if showsAudioRoutes && outputDevices.isEmpty && inputDevices.isEmpty {
            let provider = audioDevices
            (outputDevices, inputDevices) = await Task.detached(priority: .userInitiated) {
                (provider.outputDevices(), provider.inputDevices())
            }.value
        }
        guard applying.isEmpty, !Task.isCancelled else { return }
        settingsRevision += 1
        let revision = settingsRevision
        do {
            let current = try await session.settings()
            guard revision == settingsRevision, !Task.isCancelled else { return }
            confirmedState = current
            if latitudeText.isEmpty, longitudeText.isEmpty, let location = current.simulatedLocation {
                fill(location)
            }
        } catch is CancellationError {
        } catch {
            if revision == settingsRevision, !Task.isCancelled, supportsSettings { errorMessage = describe(error) }
        }
    }

    /// Shows the change at once, applies it, then reads the settings back. When the device
    /// refuses, the control goes back to what it was and the error is shown.
    public func apply(_ setting: DeviceSetting) async {
        let field = SettingField(setting)
        guard let state, field.isReported(in: state), state.applying(setting) != state else { return }

        settingsRevision += 1
        errorMessage = nil
        pendingSettings.removeAll { $0.key == setting.key }
        pendingSettings.append(setting)
        if settingsTask == nil {
            settingsTask = Task { await applyPendingSettings() }
        }
        await settingsTask?.value
    }

    private func applyPendingSettings() async {
        defer { settingsTask = nil }
        repeat {
            while !pendingSettings.isEmpty {
                let setting = pendingSettings.removeFirst()
                inFlightSetting = setting
                do {
                    PersonInput.shared.note(session.device.id)
                    try await session.apply(setting)
                    confirmedState = confirmedState?.applying(setting)
                    if setting.key == .signalStrength { checkSignalLater() }
                } catch {
                    errorMessage = describe(error)
                }
                inFlightSetting = nil
            }
            await refresh()
        } while !pendingSettings.isEmpty
    }

    /// Reads the settings again once the device has had time to take a new signal strength.
    private func checkSignalLater() {
        signalCheck?.cancel()
        let delay = signalCheckDelay
        signalCheck = Task { [weak self] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled else { return }
            await self?.refresh()
        }
    }

    // MARK: Location

    public enum CoordinateError: Equatable, Sendable {
        case empty
        case notANumber
        case outOfRange

        func message(for axis: String, range: String) -> String {
            switch self {
            case .empty: "Enter a \(axis)."
            case .notANumber: "The \(axis) must be a number."
            case .outOfRange: "The \(axis) must be between \(range)."
            }
        }
    }

    public var latitudeError: CoordinateError? { Self.validate(latitudeText, limit: 90) }
    public var longitudeError: CoordinateError? { Self.validate(longitudeText, limit: 180) }

    /// A message for the first problem with the typed coordinates, nil when both are fine.
    /// Fields left empty are not reported until something is typed in one of them.
    public var locationValidationMessage: String? {
        if latitudeText.isEmpty && longitudeText.isEmpty { return nil }
        if let error = latitudeError { return error.message(for: "latitude", range: "−90 and 90") }
        if let error = longitudeError { return error.message(for: "longitude", range: "−180 and 180") }
        return nil
    }

    /// The typed coordinates, when both are valid.
    public var enteredLocation: GeoLocation? {
        guard latitudeError == nil, longitudeError == nil,
            let latitude = Self.number(latitudeText), let longitude = Self.number(longitudeText)
        else { return nil }
        return GeoLocation(latitude: latitude, longitude: longitude)
    }

    public func fill(_ location: GeoLocation) {
        latitudeText = Self.format(location.latitude)
        longitudeText = Self.format(location.longitude)
    }

    /// Sends the typed coordinates to the device. Does nothing while they are invalid.
    public func setLocation() async {
        guard let location = enteredLocation else { return }
        await changeLocation { try await $0.setSimulatedLocation(location) }
        if errorMessage == nil {
            routeStatus = nil
            routeName = nil
        }
    }

    public func setLocation(_ preset: LocationPreset) async {
        fill(preset.location)
        await setLocation()
    }

    /// Gives the device its own location back and stops any route.
    public func clearLocation() async {
        await changeLocation { try await $0.setSimulatedLocation(nil) }
        if errorMessage == nil {
            routeStatus = nil
            routeName = nil
        }
    }

    // MARK: Routes

    public var speedKilometresPerHour: Double? {
        guard let value = Self.number(speedText), value > 0, value <= 1_000 else { return nil }
        return value
    }

    public var speedValidationMessage: String? {
        speedKilometresPerHour == nil ? "Enter a speed above 0 km/h." : nil
    }

    public func useSpeed(_ speed: RouteSpeed) {
        speedText = Self.format(speed.kilometresPerHour)
    }

    /// Reads the GPX file and moves the device along its points at the typed speed.
    public func playGPX(at url: URL) async {
        guard let speed = speedKilometresPerHour else {
            errorMessage = speedValidationMessage
            return
        }
        let points: [GeoLocation]
        do {
            points = try await Task.detached(priority: .userInitiated) { try GPXParser.points(at: url) }.value
        } catch {
            errorMessage = "Couldn’t read \(url.lastPathComponent): \(describe(error))"
            return
        }
        await playRoute(points, speedKilometresPerHour: speed, name: url.lastPathComponent)
    }

    public func playRoute(_ points: [GeoLocation], speedKilometresPerHour speed: Double, name: String) async {
        await changeLocation { try await $0.playRoute(points, speed: speed / 3.6) }
        if errorMessage == nil {
            routeStatus = "Playing \(name): \(points.count.formatted()) points at \(Self.format(speed)) km/h"
            routeName = name
            if let first = points.first { fill(first) }
        }
    }

    // MARK: Private

    private func changeLocation(_ action: (any DeviceSession) async throws -> Void) async {
        isChangingLocation = true
        errorMessage = nil
        defer { isChangingLocation = false }
        do {
            try await action(session)
        } catch {
            errorMessage = describe(error)
        }
        await refresh()
    }

    static func number(_ text: String) -> Double? {
        var cleaned = text.trimmingCharacters(in: .whitespaces)
            .replacingOccurrences(of: "−", with: "-")
        if !cleaned.contains("."), cleaned.filter({ $0 == "," }).count == 1 {
            cleaned = cleaned.replacingOccurrences(of: ",", with: ".")
        }
        guard let value = Double(cleaned), value.isFinite else { return nil }
        return value
    }

    static func validate(_ text: String, limit: Double) -> CoordinateError? {
        if text.trimmingCharacters(in: .whitespaces).isEmpty { return .empty }
        guard let value = number(text) else { return .notANumber }
        return abs(value) <= limit ? nil : .outOfRange
    }

    static func format(_ value: Double) -> String {
        value.formatted(.number.precision(.fractionLength(0...6)).grouping(.never).locale(Locale(identifier: "en_US_POSIX")))
    }
}
