import AppKit
import Foundation
import Observation
import TetherCore

/// The key window's device settings, for the Device menu's Appearance, Accessibility, Location
/// and Sound submenus. It reads them when the window's device changes and each time a menu
/// opens, so the checkmarks follow changes made in the inspector or by an agent.
@MainActor
@Observable
final class DeviceMenuSettings {
    /// What the device reported; nil until read, and while it cannot report settings. A nil
    /// field means the device cannot change that setting, so its menu item is left out.
    private(set) var state: DeviceSettingsState?
    /// Whether the device can be told where it is.
    private(set) var supportsLocation = false
    private(set) var deviceID: DeviceID?
    private var enabledOverlays: [DeviceID: Set<CADebugOption>] = [:]
    @ObservationIgnored private var registry: DeviceRegistry?
    @ObservationIgnored private var menuObserver: (any NSObjectProtocol)?

    /// Volume levels the Sound menu offers.
    static let volumeLevels: [Double] = [0, 0.25, 0.5, 0.75, 1]

    /// Reads the settings of `id`, or forgets them when it is nil or not running.
    func show(_ id: DeviceID?, isBooted: Bool, registry: DeviceRegistry) async {
        self.registry = registry
        guard let id, isBooted else {
            deviceID = nil
            state = nil
            supportsLocation = false
            return
        }
        if deviceID != id {
            deviceID = id
            state = nil
            supportsLocation = false
        }
        observeMenus()
        await refresh()
    }

    func refresh() async {
        guard let id = deviceID, let registry else { return }
        do {
            let session = try await registry.session(for: id)
            supportsLocation = session.capabilities.contains(.location)
            let current = session.capabilities.contains(.settings) ? try await session.settings() : nil
            if deviceID == id { state = current }
        } catch {
            if deviceID == id { state = nil }
        }
    }

    /// Changes one setting: the menu shows it at once, then the device is read back.
    func apply(_ setting: DeviceSetting) async {
        guard let id = deviceID, let registry, let previous = state else { return }
        state = previous.applying(setting)
        do {
            let session = try await registry.session(for: id)
            PersonInput.shared.note(id)
            try await session.apply(setting)
        } catch {
            if deviceID == id { state = previous }
        }
        await refresh()
    }

    /// Tells the device it is at `location`, or gives it its own location back (nil).
    func setLocation(_ location: GeoLocation?) async {
        guard let id = deviceID, let registry else { return }
        try? await registry.session(for: id).setSimulatedLocation(location)
        await refresh()
    }

    func isCADebugEnabled(_ option: CADebugOption) -> Bool {
        if option == .slowAnimations, let slow = state?.slowAnimations { return slow }
        return deviceID.flatMap { enabledOverlays[$0]?.contains(option) } ?? false
    }

    func setCADebug(_ option: CADebugOption, enabled: Bool) async throws {
        guard let id = deviceID, let registry else { return }
        try await registry.session(for: id).setCADebugOption(option, enabled: enabled)
        if enabled {
            enabledOverlays[id, default: []].insert(option)
        } else {
            enabledOverlays[id]?.remove(option)
        }
        if option == .slowAnimations { await refresh() }
    }

    /// The offered level closest to the device's volume.
    static func nearestVolumeLevel(to volume: Double) -> Double {
        volumeLevels.min { abs($0 - volume) < abs($1 - volume) } ?? 0
    }

    private func observeMenus() {
        guard menuObserver == nil else { return }
        menuObserver = NotificationCenter.default.addObserver(
            forName: NSMenu.didBeginTrackingNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                Task { await self.refresh() }
            }
        }
    }
}
