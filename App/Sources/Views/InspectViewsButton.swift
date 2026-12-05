import SwiftUI
import TetherCore

/// Inspect Views…, beside Inspect Web Views… in the Device menu and the mirror's More Device
/// Controls menu: opens the device's View Inspector window, which takes the app in front apart
/// layer by layer: on iPhone and iPad simulators its views, once Tether has relaunched it to
/// inspect it; otherwise its accessibility elements. Disabled, with help that says why, for devices that are not
/// running or whose session cannot read the accessibility tree.
struct InspectViewsButton: View {
    let device: DeviceDescriptor?
    /// The open session's capabilities, from the mirror; nil before one is open.
    var capabilities: DeviceCapabilities?
    /// The app's models; the menu bar passes them, the window's menus take them from the
    /// environment.
    var model: AppModel?
    @Environment(AppModel.self) private var environmentModel: AppModel?

    /// The menu item's symbol: layers stacked in depth, the front one filled.
    static let systemImage = "square.3.layers.3d.top.filled"

    var body: some View {
        let inspector = (model ?? environmentModel)?.environment.viewInspector
        Button {
            if let device { inspector?.showViews(of: device) }
        } label: {
            Label("Inspect Views…", systemImage: Self.systemImage)
        }
        .disabled(!Self.isEnabled(device: device, capabilities: capabilities, hasInspector: inspector != nil))
        .help(Self.help(for: device, capabilities: capabilities))
    }

    /// Whether the item can be chosen: there is a View Inspector and the device can be inspected.
    static func isEnabled(device: DeviceDescriptor?, capabilities: DeviceCapabilities? = nil, hasInspector: Bool) -> Bool {
        guard hasInspector, let device else { return false }
        return ViewInspectorUI.canInspect(device, capabilities: capabilities)
    }

    /// The item's help tag, which says why it is disabled when it is.
    static func help(for device: DeviceDescriptor?, capabilities: DeviceCapabilities? = nil) -> String {
        guard let device else { return "Shows the app in front on the selected device, layer by layer." }
        if !ViewInspectorUI.isSupported(device, capabilities: capabilities) {
            return device.kind == .physical
                ? "Install the input driver on \(device.name) to inspect its accessibility elements."
                : "Tether can’t read the screen of \(device.name)."
        }
        if !device.isBooted { return "Start \(device.name) to inspect its views." }
        if ViewInspectorUI.triesLookin(device) {
            return "Shows the app in front on \(device.name), layer by layer: its views, "
                + "or its accessibility elements until Tether relaunches it to inspect it."
        }
        return "Shows the app in front on \(device.name) as its accessibility elements, layer by layer."
    }
}
