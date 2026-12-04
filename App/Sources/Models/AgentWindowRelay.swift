import AppKit
import Foundation
import TetherAgent
import TetherCore

/// What agents and the `tether` command ask Tether's window to do: select a device, start, stop
/// and reconnect its mirror, remove it from the list, and unpair it from this Mac. Each action works on the same models
/// the sidebar, the toolbar and the context menu use, and answers with a sentence for the agent,
/// which says so when no window shows the device.
///
/// The core has already checked what it can (a mirror needs a running device; real devices stay
/// in the list); this checks again against the app's own state, which may be a moment newer.
@MainActor
final class AgentWindowRelay: AgentWindowControl {
    /// The app's models. Set by `AppModel` when it is made; until then every action is refused.
    weak var model: AppModel?
    /// Whether Tether's main window is open, which shows the selected device.
    var mainWindowIsOpen: () -> Bool

    init(mainWindowIsOpen: (() -> Bool)? = nil) {
        self.mainWindowIsOpen = mainWindowIsOpen ?? { AgentWindowRelay.anyMainWindowIsVisible() }
    }

    func perform(_ action: AgentWindowAction, on id: DeviceID) async throws -> String {
        guard let model else { throw AgentWindowRefusal("Tether is still starting; try again in a moment.") }
        guard let device = model.devices.device(id) else {
            throw AgentWindowRefusal("Tether does not list \(id.rawValue); list_devices shows what it has.")
        }
        switch action {
        case .selectDevice: return try select(device, in: model)
        case .startMirroring: return try startMirroring(device, in: model)
        case .stopMirroring: return try stopMirroring(device, in: model)
        case .reconnectMirroring: return try reconnect(device, in: model)
        case .removeFromList: return try remove(device, in: model)
        case .unpairDevice: return try await unpair(device, in: model)
        case .openWebInspector: return try await openWebInspector(on: id, page: nil)
        }
    }

    /// `open_web_inspector`: opens (or brings forward) the Web Inspector window for the page, and
    /// answers with the window's title.
    func openWebInspector(on id: DeviceID, page: String?) async throws -> String {
        guard let model else { throw AgentWindowRefusal("Tether is still starting; try again in a moment.") }
        guard let device = model.devices.device(id) else {
            throw AgentWindowRefusal("Tether does not list \(id.rawValue); list_devices shows what it has.")
        }
        guard let inspector = model.environment.webInspector else {
            throw AgentWindowRefusal("This Tether cannot show a Web Inspector window.")
        }
        let title: String
        do {
            title = try await inspector.open(page, on: device)
        } catch let refusal as AgentWindowRefusal {
            throw refusal
        } catch {
            throw AgentWindowRefusal(error.localizedDescription)
        }
        return "Opened the Web Inspector window “\(title)” for the user. To measure the page, use inspect_webview_element."
    }

    // MARK: Actions

    private func select(_ device: DeviceDescriptor, in model: AppModel) throws -> String {
        guard model.devices.listedDevices.contains(where: { $0.id == device.id }) else {
            throw AgentWindowRefusal(
                "\(device.name) is removed from Tether's list, so it cannot be selected; the user can put it back in Settings ▸ Simulators ▸ Removed Devices, and it shows while it runs."
            )
        }
        model.devices.selection = device.id
        if mainWindowIsOpen() {
            return "Selected \(device.name) in Tether's window."
        }
        return "Selected \(device.name) in Tether's sidebar; Tether's window is closed, so it shows when the user opens the window."
    }

    private func startMirroring(_ device: DeviceDescriptor, in model: AppModel) throws -> String {
        let mirror = try mirror(of: device, in: model)
        switch mirror.phase {
        case .live, .connecting:
            return "\(device.name) is already mirroring in Tether.\(shown(mirror, device))"
        case .failed:
            mirror.retry()
        case .idle, .stopped:
            mirror.connect()
        }
        return "Started mirroring \(device.name).\(shown(mirror, device))"
    }

    private func stopMirroring(_ device: DeviceDescriptor, in model: AppModel) throws -> String {
        let mirror = try mirror(of: device, in: model)
        if mirror.phase == .stopped || mirror.phase == .idle {
            return "\(device.name) is not mirroring in Tether; it keeps running, and every tool still works on it."
        }
        mirror.stopMirroring()
        return "Stopped mirroring \(device.name). It keeps running, and every tool still works on it; start_mirroring starts the mirror again."
    }

    private func reconnect(_ device: DeviceDescriptor, in model: AppModel) throws -> String {
        let mirror = try mirror(of: device, in: model)
        mirror.reconnect()
        return "Reconnecting the mirror of \(device.name); the device and its apps keep running.\(shown(mirror, device))"
    }

    private func remove(_ device: DeviceDescriptor, in model: AppModel) throws -> String {
        guard device.kind != .physical else {
            throw AgentWindowRefusal(
                "\(device.name) is a real device, and only simulators and emulators can be removed from Tether's list; a real device leaves the list when it is unplugged."
            )
        }
        guard model.devices.canHide(device) else {
            return "\(device.name) is already removed from Tether's list. The user can put it back in Settings ▸ Simulators ▸ Removed Devices."
        }
        model.devices.hide(device.id)
        let running = device.isBooted ? " It is running, so the list shows it until it shuts down." : ""
        return "Removed \(device.name) from Tether's list. It is not deleted: list_devices still shows it, and the user can put it back in Settings ▸ Simulators ▸ Removed Devices.\(running)"
    }

    /// The core has asked the person and checked the device is a paired real one; the window does
    /// what Unpair… does, which closes the mirror and the session first.
    private func unpair(_ device: DeviceDescriptor, in model: AppModel) async throws -> String {
        do {
            try await model.unpairDevice(device.id)
        } catch {
            throw AgentWindowRefusal(error.localizedDescription)
        }
        return "Unpaired \(device.name): this Mac no longer trusts it, and its mirror and session are closed. To use it again, connect it with a cable, unlock it and tap Trust on the device."
    }

    // MARK: Helpers

    private func mirror(of device: DeviceDescriptor, in model: AppModel) throws -> MirrorModel {
        guard device.isBooted else {
            throw AgentWindowRefusal("\(device.name) is not running, so it has no mirror; boot_device starts it.")
        }
        return model.existingMirror(for: device.id) ?? model.mirror(for: device)
    }

    /// The sentence that says whether a window shows the mirror, with a space in front; empty
    /// when one does.
    private func shown(_ mirror: MirrorModel, _ device: DeviceDescriptor) -> String {
        if mirror.isShown { return "" }
        return " No Tether window shows \(device.name) now; select_device shows it in the main window."
    }

    /// Whether a main window is on screen.
    static func anyMainWindowIsVisible() -> Bool {
        NSApp?.windows.contains {
            $0.isVisible && $0.identifier?.rawValue.hasPrefix(WindowID.main) == true
        } ?? false
    }
}
