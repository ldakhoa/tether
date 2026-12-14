import CoreAudio
import Foundation
import Synchronization
import TetherCore
import TetherSimulatorBridge

// How each setting is read and changed on an iOS simulator:
// - appearance and increase contrast: `simctl ui`.
// - text size and Liquid Glass: CoreDevice's appearance settings. Text size also uses `simctl ui`
//   on versions of Xcode that don't expose it through CoreDevice.
// - reduce motion, reduce transparency, show borders: the guest's com.apple.Accessibility
//   preference that Settings writes, then the Darwin notifications Settings posts so running apps
//   pick the change up at once (UIAccessibility's status notifications fire in apps).
// - slow animations: the Darwin notification state `com.apple.UIKit.SimulatorSlowMotionAnimationState`
//   (1 slow, 0 normal), the one Simulator and Device Hub set from their "Slow Animations" item.
//   Measured on iOS 26.3 with a probe app that times a 0.5 s UIView animation and reads
//   UIAnimationDragCoefficient(): state 1 and a post of the notification gave a coefficient of 10 and
//   a 5.0 s animation, state 0 and a post gave 1 and 0.5 s again. The state is only read when the
//   notification arrives or an app starts, so writing it without posting changes nothing in a
//   running app, and an app launched while it is 1 starts slow. `notifyutil -g` reads it back. It
//   lives in the simulator's notifyd, so a reboot resets it to normal.
// - audio output and input: CoreSimulator's audio routing port, the one behind Simulator.app's
//   I/O > Audio Output / Audio Input menus.
// - volume: the simulator's own volume, which its apps apply on top of the Mac's volume; read from
//   CoreSimulator's audio settings file and changed with the volume buttons: see `SimulatorVolume`.
// - VoiceOver and colour filters cannot be changed on a simulator: see
//   `SimulatorSettings.unsupportedReason(for:)`.

/// A switch in Accessibility settings, kept in the guest's com.apple.Accessibility preferences.
struct AccessibilitySwitch: Sendable, Equatable {
    var key: String
    /// Posted after writing: the first clears libAccessibility's cache, the rest are the status
    /// notifications apps listen to.
    var notifications: [String]

    static let reduceMotion = AccessibilitySwitch(
        key: "ReduceMotionEnabled",
        notifications: ["com.apple.accessibility.cache.reduce.motion", "com.apple.accessibility.reduce.motion.status"])
    static let reduceTransparency = AccessibilitySwitch(
        key: "EnhancedBackgroundContrastEnabled",
        notifications: ["com.apple.accessibility.cache.enhance.background.contrast", "com.apple.accessibility.enhance.background.contrast.status"])
    static let showBorders = AccessibilitySwitch(
        key: "ButtonShapesEnabled",
        notifications: ["com.apple.accessibility.cache.button.shapes.enabled", "com.apple.accessibility.button.shapes"])
}

enum SimulatorSettings {
    /// The notification UIKit watches for slow animations; its state is 1 while they are slow.
    static let slowAnimationsNotification = "com.apple.UIKit.SimulatorSlowMotionAnimationState"

    /// Reads the settings through `simctl ui`, the accessibility preferences and the audio port,
    /// concurrently. A setting the simulator cannot report stays nil.
    static func read(
        simctl: Simctl, guest: SimulatorGuest, audio: TSBAudioRoutes?, volume: (any SimulatorVolumeControl)?, location: GeoLocation?
    ) async throws -> DeviceSettingsState {
        let udid = guest.udid
        async let appearance = simctl.run(["ui", udid, "appearance"], timeout: .seconds(20))
        async let coreDevice = try? SimulatorAppearance(guest: guest).read()
        async let contrast = simctl.run(["ui", udid, "increase_contrast"], timeout: .seconds(20))
        async let accessibility = guest.exportDomain(SimulatorGuest.accessibilityDomain)
        async let slowAnimations = guest.notificationState(SimulatorSettings.slowAnimationsNotification)

        var state = DeviceSettingsState()
        state.appearance = parseAppearance(try await appearance)
        let appearanceSettings = await coreDevice
        state.contentSize = appearanceSettings?.contentSize
        if state.contentSize == nil { state.contentSize = try? await simctlContentSize(guest) }
        state.liquidGlass = appearanceSettings?.liquidGlass?.value
        state.liquidGlassControl = appearanceSettings?.liquidGlass?.control
        state.increaseContrast = parseIncreaseContrast(try await contrast)
        let preferences = try await accessibility
        state.reduceMotion = switchValue(.reduceMotion, in: preferences)
        state.reduceTransparency = switchValue(.reduceTransparency, in: preferences)
        state.showBorders = switchValue(.showBorders, in: preferences)
        state.slowAnimations = (try? await slowAnimations).map { $0 != 0 }
        if let audio {
            state.audioOutput = try? audioRoute(fromUID: audio.hostDeviceUID(forInput: false))
            state.audioInput = try? audioRoute(fromUID: audio.hostDeviceUID(forInput: true))
        }
        state.volume = volume?.level()
        state.simulatedLocation = location
        return state
    }

    static func apply(
        _ setting: DeviceSetting, simctl: Simctl, guest: SimulatorGuest, volume: (any SimulatorVolumeControl)?, audio: () async throws -> TSBAudioRoutes
    ) async throws {
        let udid = guest.udid
        switch setting {
        case .appearance(let value):
            try await simctl.check(["ui", udid, "appearance", value.rawValue], timeout: .seconds(20), operation: "to set the appearance")
        case .contentSize(let value):
            try await setContentSize(value, guest: guest)
        case .increaseContrast(let value):
            try await simctl.check(["ui", udid, "increase_contrast", value ? "enabled" : "disabled"], timeout: .seconds(20), operation: "to set Increase Contrast")
        case .reduceMotion(let value):
            try await set(.reduceMotion, to: value, guest: guest)
        case .reduceTransparency(let value):
            try await set(.reduceTransparency, to: value, guest: guest)
        case .showBorders(let value):
            try await set(.showBorders, to: value, guest: guest)
        case .slowAnimations(let value):
            try await guest.setNotificationState(SimulatorSettings.slowAnimationsNotification, to: value ? 1 : 0)
        case .audioOutput(let route):
            try await setAudio(route, input: false, routes: try await audio())
        case .audioInput(let route):
            try await setAudio(route, input: true, routes: try await audio())
        case .liquidGlass(let value):
            try await SimulatorAppearance(guest: guest).setLiquidGlass(value)
        case .volume(let value):
            guard let volume else { throw DeviceError.unsupported(noVolumeReason) }
            try await SimulatorVolume.set(value, control: volume)
        case .voiceOver, .colorFilter:
            throw DeviceError.unsupported(unsupportedReason(for: setting) ?? "this setting")
        case .batteryLevel, .charger, .batteryStatus, .batteryHealth, .networkSpeed, .networkLatency,
            .cellularData, .cellularVoice, .signalStrength:
            throw DeviceError.unsupported("an emulated battery, network link or cellular radio (only Android emulators have them)")
        case .airplaneMode:
            throw DeviceError.unsupported(SimulatorSettings.noAirplaneModeReason)
        }
    }

    /// Why a setting cannot be changed on a simulator, or nil when it can.
    static func unsupportedReason(for setting: DeviceSetting) -> String? {
        switch setting {
        case .voiceOver:
            // Writing VoiceOverTouchEnabled makes UIAccessibility.isVoiceOverRunning true in apps,
            // but the VoiceOverTouch process never starts: nothing is spoken and taps still go
            // straight to controls, so it would only fake the state.
            "VoiceOver (the iOS Simulator cannot run the screen reader; use Accessibility Inspector)"
        case .colorFilter:
            // GrayscaleDisplay and the MediaAccessibility filter keys reach apps, but the
            // simulator's display does not apply filters and its Settings has no Color Filters.
            "colour filters (the iOS Simulator's display does not apply them)"
        default:
            nil
        }
    }

    /// Which settings this simulator can change, from a settings read: the ones the simulator
    /// cannot change at all say why, and the rest are supported when they could be read.
    /// Why a simulator without volume buttons (Apple Watch, Apple TV) cannot change its volume.
    static let noVolumeReason = "the volume (only iPhone and iPad simulators have volume buttons, which set it)"

    /// Why a simulator has no airplane mode: it has no network connection of its own to cut.
    static let noAirplaneModeReason =
        "A simulator uses the Mac’s network connection. Cutting it off needs a system network extension, which Tether does not have."

    static func support(state: DeviceSettingsState, audioAvailable: Bool, volumeAvailable: Bool, locationReason: String?) -> DeviceSettingsSupport {
        var support = DeviceSettingsSupport([:], fallbackReason: "The simulator did not report this setting.")
        let readable: [DeviceSettingKey: String] = [
            .appearance: "`simctl ui` could not read the appearance on this runtime.",
            .contentSize: "Xcode could not read the text size on this simulator runtime.",
            .liquidGlass: "Xcode did not report a Liquid Glass setting for this simulator runtime.",
            .increaseContrast: "`simctl ui` could not read Increase Contrast on this runtime.",
            .reduceMotion: "The simulator's accessibility preferences could not be read.",
            .reduceTransparency: "The simulator's accessibility preferences could not be read.",
            .showBorders: "The simulator's accessibility preferences could not be read.",
            .slowAnimations: "The simulator's Darwin notification state could not be read.",
        ]
        for (key, reason) in readable {
            support[key] = state.reports(key) ? .supported : .unsupported(reason: reason)
        }
        for key in [DeviceSettingKey.audioOutput, .audioInput] {
            support[key] = audioAvailable && state.reports(key)
                ? .supported : .unsupported(reason: "This version of Xcode has no audio routing for simulators.")
        }
        if !volumeAvailable {
            support[.volume] = .unsupported(reason: "Only iPhone and iPad simulators have volume buttons, which set the volume.")
        } else {
            support[.volume] = state.reports(.volume)
                ? .supported : .unsupported(reason: "CoreSimulator has not written this simulator's audio settings; it does once the simulator has booted.")
        }
        for key in [DeviceSettingKey.voiceOver, .colorFilter] {
            support[key] = .unsupported(reason: unsupportedSentence(for: key))
        }
        for key in DeviceSettingsSupport.emulatorOnlyKeys {
            support[key] = .unsupported(reason: DeviceSettingsSupport.noEmulatedBatteryReason)
        }
        support[.airplaneMode] = .unsupported(reason: noAirplaneModeReason)
        support[.simulatedLocation] = locationReason.map { .unsupported(reason: $0) } ?? .supported
        return support
    }

    /// The reason a setting can never be changed on a simulator, as a sentence.
    static func unsupportedSentence(for key: DeviceSettingKey) -> String {
        switch key {
        case .voiceOver: "The iOS Simulator cannot run the VoiceOver screen reader. Use Accessibility Inspector instead."
        case .colorFilter: "The iOS Simulator's display does not apply colour filters."
        default: "The simulator cannot change this setting."
        }
    }

    // MARK: Parsing

    static func parseAppearance(_ output: ProcessOutput) -> Appearance? {
        guard output.succeeded else { return nil }
        return Appearance(rawValue: output.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    static func parseContentSize(_ output: ProcessOutput) -> ContentSize? {
        guard output.succeeded else { return nil }
        return ContentSize(rawValue: output.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    static func parseIncreaseContrast(_ output: ProcessOutput) -> Bool? {
        guard output.succeeded else { return nil }
        switch output.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines) {
        case "enabled": return true
        case "disabled": return false
        default: return nil  // "unsupported" or "unknown"
        }
    }

    /// A switch's value in an exported preference domain. A key that was never written is off,
    /// as in Settings.
    static func switchValue(_ setting: AccessibilitySwitch, in preferences: [String: Any]?) -> Bool? {
        guard let preferences else { return false }
        switch preferences[setting.key] {
        case nil: return false
        case let value as Bool: return value
        case let value as NSNumber: return value.boolValue
        default: return nil
        }
    }

    static func audioRoute(fromUID uid: String) -> AudioRoute {
        uid == TSBAudioSystemDefaultUID ? .system : .device(uid: uid)
    }

    // MARK: Changing

    private static func simctlContentSize(_ guest: SimulatorGuest) async throws -> ContentSize? {
        let output = try await guest.simctl.run(["ui", guest.udid, "content_size"], timeout: .seconds(20))
        return parseContentSize(output)
    }

    private static func setContentSize(_ size: ContentSize, guest: SimulatorGuest) async throws {
        let appearance = SimulatorAppearance(guest: guest)
        if (try? await appearance.setContentSize(size)) != nil,
           (try? await appearance.read())?.contentSize == size {
            return
        }

        try Task.checkCancellation()
        try await guest.simctl.check(["ui", guest.udid, "content_size", size.rawValue], timeout: .seconds(20), operation: "to set the text size")
        let current = try? await appearance.read()
        let reported: ContentSize?
        if let size = current?.contentSize {
            reported = size
        } else {
            reported = try await simctlContentSize(guest)
        }
        guard reported == size else {
            throw DeviceError.operationFailed("The simulator did not apply the requested text size.")
        }
    }

    private static func set(_ setting: AccessibilitySwitch, to value: Bool, guest: SimulatorGuest) async throws {
        try await guest.writeBool(value, domain: SimulatorGuest.accessibilityDomain, key: setting.key)
        try await guest.post(setting.notifications)
    }

    private static func setAudio(_ route: AudioRoute, input: Bool, routes: TSBAudioRoutes) async throws {
        let uid: String
        switch route {
        case .system:
            uid = TSBAudioSystemDefaultUID
        case .device(let requested):
            // CoreSimulator quietly uses the Mac's default device for a UID it does not know.
            guard HostAudio.hasDevice(uid: requested, input: input) else {
                let kind = input ? "input" : "output"
                throw DeviceError.operationFailed("No Mac audio \(kind) device has the UID \"\(requested)\". Available: \(HostAudio.devices(input: input).map(\.uid).joined(separator: ", ")).")
            }
            uid = requested
        }
        try await awaitBridge(timeout: .seconds(8), operation: "the audio route change") { (resume: @escaping @Sendable (Result<Void, any Error>) -> Void) in
            routes.routeInput(input, toHostDeviceUID: uid, timeout: 5) { error in
                resume(error.map { .failure(DeviceError.from($0, operation: "changing the audio route")) } ?? .success(()))
            }
        }
        let now = try routes.hostDeviceUID(forInput: input)
        guard now == uid else {
            throw DeviceError.operationFailed("The simulator kept its audio \(input ? "input" : "output") on \(now).")
        }
    }
}

extension SimulatorGuest {
    /// A whole preference domain, or nil when it does not exist yet.
    func exportDomain(_ domain: String) async throws -> [String: Any]? {
        let output = try await simctl.run(["spawn", udid, "defaults", "export", domain, "-"], timeout: .seconds(30))
        guard output.succeeded else {
            if SimulatorGuest.isMissingDefault(output.failureMessage) { return nil }
            throw DeviceError.operationFailed("Failed to read \(domain): \(output.failureMessage)")
        }
        return SimulatorGuest.dictionary(fromPlist: output.standardOutput)
    }

    static func dictionary(fromPlist text: String) -> [String: Any]? {
        guard let data = text.data(using: .utf8), !data.isEmpty,
            let plist = try? PropertyListSerialization.propertyList(from: data, format: nil)
        else { return nil }
        return plist as? [String: Any]
    }
}

/// The Mac's audio devices, through Core Audio.
enum HostAudio {
    struct Device: Sendable, Hashable {
        var uid: String
        var name: String
    }

    static func devices(input: Bool) -> [Device] {
        ids().compactMap { id in
            guard hasStreams(id, input: input), let uid = string(kAudioDevicePropertyDeviceUID, of: id) else { return nil }
            return Device(uid: uid, name: string(kAudioObjectPropertyName, of: id) ?? uid)
        }
    }

    static func ids() -> [AudioObjectID] {
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyDevices, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
        var size: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(AudioObjectID(kAudioObjectSystemObject), &address, 0, nil, &size) == noErr else { return [] }
        var ids = [AudioObjectID](repeating: 0, count: Int(size) / MemoryLayout<AudioObjectID>.size)
        guard AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &address, 0, nil, &size, &ids) == noErr else { return [] }
        return ids
    }

    static func hasDevice(uid: String, input: Bool) -> Bool {
        devices(input: input).contains { $0.uid == uid }
    }

    static func hasStreams(_ id: AudioObjectID, input: Bool) -> Bool {
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyStreams,
            mScope: input ? kAudioObjectPropertyScopeInput : kAudioObjectPropertyScopeOutput,
            mElement: kAudioObjectPropertyElementMain)
        var size: UInt32 = 0
        return AudioObjectGetPropertyDataSize(id, &address, 0, nil, &size) == noErr && size > 0
    }

    static func string(_ selector: AudioObjectPropertySelector, of id: AudioObjectID) -> String? {
        var address = AudioObjectPropertyAddress(mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
        var value: Unmanaged<CFString>?
        var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        guard AudioObjectGetPropertyData(id, &address, 0, nil, &size, &value) == noErr, let value else { return nil }
        return value.takeRetainedValue() as String
    }
}

// MARK: - Simulated location

/// Where Tether last told each simulator it is. The simulator has no way to read its simulated
/// location back, so Tether remembers what it set: in `SimulatorBootState`'s file for the
/// current boot, so another process sees it too, and in memory when the boot cannot be
/// identified.
final class SimulatedLocations: Sendable {
    static let shared = SimulatedLocations(store: .shared)

    enum Entry: Sendable, Equatable {
        case fixed(GeoLocation)
        case route(LocationRoute)
    }

    let store: SimulatorBootState
    private let entries = Mutex<[String: Entry]>([:])

    init(store: SimulatorBootState) {
        self.store = store
    }

    func set(_ entry: Entry?, for udid: String, bootTime: String?) {
        guard let bootTime else {
            entries.withLock { $0[udid] = entry }
            return
        }
        store.update(udid: udid, bootTime: bootTime) { $0.location = entry.map(SimulatorBootState.StoredLocation.init) }
    }

    func entry(for udid: String, bootTime: String?) -> Entry? {
        guard let bootTime else { return entries.withLock { $0[udid] } }
        return store.record(udid: udid, bootTime: bootTime)?.location?.entry
    }

    func location(for udid: String, bootTime: String?, at date: Date = Date()) -> GeoLocation? {
        switch entry(for: udid, bootTime: bootTime) {
        case nil: nil
        case .fixed(let location): location
        case .route(let route): route.position(at: date)
        }
    }
}

/// A route the simulator is moving along at a constant speed, as `simctl location start` plays it.
struct LocationRoute: Sendable, Equatable {
    var waypoints: [GeoLocation]
    /// Metres per second.
    var speed: Double
    var start: Date

    /// Where the device is along the route at `date`: interpolated between waypoints by distance
    /// travelled, then the last waypoint once the route is done.
    func position(at date: Date) -> GeoLocation? {
        guard var previous = waypoints.first else { return nil }
        var remaining = max(0, date.timeIntervalSince(start)) * speed
        for next in waypoints.dropFirst() {
            let leg = Self.distance(previous, next)
            if remaining <= leg, leg > 0 {
                let fraction = remaining / leg
                return GeoLocation(
                    latitude: previous.latitude + (next.latitude - previous.latitude) * fraction,
                    longitude: previous.longitude + (next.longitude - previous.longitude) * fraction)
            }
            remaining -= leg
            previous = next
        }
        return previous
    }

    /// Great-circle distance in metres.
    static func distance(_ a: GeoLocation, _ b: GeoLocation) -> Double {
        let radius = 6_371_000.0
        let φ1 = a.latitude * .pi / 180, φ2 = b.latitude * .pi / 180
        let Δφ = (b.latitude - a.latitude) * .pi / 180, Δλ = (b.longitude - a.longitude) * .pi / 180
        let h = sin(Δφ / 2) * sin(Δφ / 2) + cos(φ1) * cos(φ2) * sin(Δλ / 2) * sin(Δλ / 2)
        return 2 * radius * asin(min(1, sqrt(h)))
    }
}

enum SimulatorLocation {
    /// "lat,lon" as simctl wants it: '.' decimals whatever the Mac's locale.
    static func argument(_ location: GeoLocation) -> String {
        String(format: "%.7f,%.7f", locale: Locale(identifier: "en_US_POSIX"), location.latitude, location.longitude)
    }

    static func validate(_ location: GeoLocation) throws {
        guard location.isValid else {
            throw DeviceError.operationFailed("\(location.latitude), \(location.longitude) is not a valid location: latitude must be within ±90 and longitude within ±180.")
        }
    }
}

/// The settings support worked out from a recent read of a simulator's settings. Reading them takes a
/// second or more (`simctl ui` twice, the accessibility preferences, the audio port), and
/// `set_device_setting` asks for the support before every change, so a read made moments earlier,
/// such as the one before a Mute, answers instead of a new one.
struct SimulatorSettingsSupportCache {
    /// How long a read stays good. What a simulator can report changes only when it boots or its
    /// runtime changes, which ends the session; the limit covers the audio settings file appearing
    /// shortly after boot.
    static let lifetime: Duration = .seconds(30)

    private var entry: (support: DeviceSettingsSupport, at: ContinuousClock.Instant)?

    mutating func record(_ support: DeviceSettingsSupport, at now: ContinuousClock.Instant) {
        entry = (support, now)
    }

    func support(at now: ContinuousClock.Instant) -> DeviceSettingsSupport? {
        guard let entry, now - entry.at < Self.lifetime, now >= entry.at else { return nil }
        return entry.support
    }
}
