import CoreGraphics
import Observation
import SwiftUI
import TetherCore

/// What one window shows of its device: zoom, inspector and the Type Text panel. Every window
/// has its own, so two windows on two devices zoom independently.
@MainActor
@Observable
final class WindowState {
    var zoom: ZoomMode = .fit
    var showsInspector: Bool
    var inspectorTab: InspectorTab = DemoLaunchState.initialInspectorTab() ?? .info
    var isTypingText = false
    /// Keystrokes, shortcuts included, go to the device instead of the Mac.
    var capturesKeyboard = false
    /// The scale the mirror draws at now. The mirror view keeps it up to date.
    private(set) var effectiveScale: CGFloat = 1
    /// Bumped to ask the mirror view to resize its window around the device.
    private(set) var resizeRequest = 0
    /// A device window sizes itself to its device when it first shows it.
    let isDeviceWindow: Bool
    /// The device the window shows now.
    private(set) var deviceID: DeviceID?
    /// The device's settings, for the Device menu while this window is key.
    let deviceSettings = DeviceMenuSettings()
    /// Measure, the design image and highlights over this window's screen.
    let designTools = DesignToolsState()
    @ObservationIgnored var zoomMemory: ZoomMemory = .shared

    /// The compact window: the device and its action bar only.
    let isCompact: Bool

    init(isDeviceWindow: Bool, showsInspector: Bool, isCompact: Bool = false) {
        self.isDeviceWindow = isDeviceWindow
        self.showsInspector = showsInspector
        self.isCompact = isCompact
    }

    func setEffectiveScale(_ scale: CGFloat) {
        // Rounding keeps tiny layout jitter from churning the menus.
        let rounded = (scale * 1000).rounded() / 1000
        if rounded != effectiveScale { effectiveScale = rounded }
    }

    var canZoomIn: Bool { ZoomLevels.zoomIn(from: effectiveScale) != nil }
    var canZoomOut: Bool { ZoomLevels.zoomOut(from: effectiveScale) != nil }

    func zoomIn() {
        guard let scale = ZoomLevels.zoomIn(from: effectiveScale) else { return }
        setZoom(.scale(scale))
    }

    func zoomOut() {
        guard let scale = ZoomLevels.zoomOut(from: effectiveScale) else { return }
        setZoom(.scale(scale))
    }

    func actualSize() { setZoom(.scale(1)) }

    /// The device at its real size on this Mac's screen; `scale` comes from `PhysicalSize`.
    /// Nil (a screen that does not report its size) leaves the zoom as it is.
    func physicalSize(scale: CGFloat?) {
        guard let scale, scale > 0 else { return }
        setZoom(.scale(scale))
    }

    /// Follow the window's size from now on.
    func fitToWindow() {
        zoom = .fit
        remember()
    }

    /// Shows another device, at the zoom it was last shown at.
    func show(_ id: DeviceID?) {
        guard id != deviceID else { return }
        deviceID = id
        zoom = id.map { zoomMemory.zoom(for: $0) } ?? .fit
    }

    /// Choosing a zoom resizes the window around the device.
    private func setZoom(_ zoom: ZoomMode) {
        self.zoom = zoom
        resizeRequest += 1
        remember()
    }

    private func remember() {
        if let deviceID { zoomMemory.remember(zoom, for: deviceID) }
    }

    /// The person resized the window by hand: the device follows it.
    func windowWasResizedByHand() {
        if zoom != .fit {
            zoom = .fit
            remember()
        }
    }
}

/// The device and window the menu commands act on: the key window's.
struct CommandTarget {
    let deviceID: DeviceID?
    let window: WindowState
}

extension FocusedValues {
    @Entry var commandTarget: CommandTarget?
}
