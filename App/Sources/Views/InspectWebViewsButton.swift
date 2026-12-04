import SwiftUI
import TetherCore

/// Inspect Web Views…, in the Device menu and the mirror's More Device Controls menu: opens the
/// device's Web Views window, which lists its Safari pages and inspectable web views. Booted
/// iPhone and iPad simulators only; for other devices it is disabled and its help says why.
struct InspectWebViewsButton: View {
    let device: DeviceDescriptor?
    /// The app's models; the menu bar passes them, the window's menus take them from the
    /// environment.
    var model: AppModel?
    @Environment(AppModel.self) private var environmentModel: AppModel?

    var body: some View {
        let inspector = (model ?? environmentModel)?.environment.webInspector
        Button("Inspect Web Views…") {
            if let device { inspector?.showWebViews(of: device) }
        }
        .disabled(inspector == nil || device.map(WebInspectorUI.canInspect) != true)
        .help(help)
    }

    private var help: String {
        guard let device else { return "Shows the web views of the selected simulator." }
        if !WebInspectorUI.isSupported(device) { return "Web views can be inspected on simulators for now." }
        if !device.isBooted { return "Start \(device.name) to inspect its web views." }
        return "Shows the Safari pages and inspectable web views on \(device.name)."
    }
}
