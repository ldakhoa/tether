import CoreGraphics
import Observation
import SwiftUI
import TetherCore

/// What one window shows of its device: zoom, inspector and the Type Text panel. Every window
/// has its own, so two windows on two devices zoom independently.
@MainActor
@Observable
final class WindowState {
    private(set) var zoom: ZoomMode = .fit
    var showsInspector: Bool
    var inspectorTab: InspectorTab = DemoLaunchState.initialInspectorTab() ?? .info
    var isTypingText = false
    /// Keystrokes, shortcuts included, go to the device instead of the Mac.
    var capturesKeyboard = false
    /// The scale that fits the current canvas, even while a fixed zoom is selected.
    private(set) var effectiveScale: CGFloat = 1
    var isZoomedBeyondFit = false
    /// Compact windows use the zoom commands to resize around the device.
    private(set) var compactResizeRequest = 0
    /// A device window sizes itself to its device when it first shows it.
    let isDeviceWindow: Bool
    /// The device the window shows now.
    private(set) var deviceID: DeviceID?
    /// The device's settings, for the Device menu while this window is key.
    let deviceSettings = DeviceMenuSettings()
    /// Measure, the design image and highlights over this window's screen.
    let designTools = DesignToolsState()
    @ObservationIgnored var zoomMemory: ZoomMemory = .shared
    @ObservationIgnored private var hasHandledInitialSizing = false

    /// The compact window: the device and its action bar only.
    let isCompact: Bool

    init(isDeviceWindow: Bool, showsInspector: Bool, isCompact: Bool = false) {
        self.isDeviceWindow = isDeviceWindow
        self.showsInspector = showsInspector
        self.isCompact = isCompact
    }

    func setEffectiveScale(_ scale: CGFloat) {
        if scale != effectiveScale { effectiveScale = scale }
    }

    /// A reopened mirror in the same device window keeps that window's size.
    func claimInitialDeviceSizing() -> Bool {
        guard isDeviceWindow, !hasHandledInitialSizing else { return false }
        hasHandledInitialSizing = true
        return true
    }

    private var scaleForZoomStep: CGFloat {
        if !isCompact, case .scale(let selected) = zoom { return selected }
        return effectiveScale
    }

    var canZoomIn: Bool { ZoomLevels.zoomIn(from: scaleForZoomStep) != nil }
    var canZoomOut: Bool { ZoomLevels.zoomOut(from: scaleForZoomStep) != nil }

    func zoomIn() {
        guard let scale = ZoomLevels.zoomIn(from: scaleForZoomStep) else { return }
        setZoom(.scale(scale))
    }

    func zoomOut() {
        guard let scale = ZoomLevels.zoomOut(from: scaleForZoomStep) else { return }
        setZoom(.scale(scale))
    }

    func actualSize() { setZoom(.scale(1)) }

    /// The device at its real size on this Mac's screen; `scale` comes from `PhysicalSize`.
    /// Nil (a screen that does not report its size) leaves the zoom as it is.
    func physicalSize(scale: CGFloat?) {
        guard let scale, scale.isFinite, scale > 0 else { return }
        setZoom(.scale(scale))
    }

    /// Follow the window's size from now on.
    func fitToWindow() { setZoom(.fit) }

    /// Shows another device, at the zoom it was last shown at.
    func show(_ id: DeviceID?) {
        guard id != deviceID else { return }
        deviceID = id
        isZoomedBeyondFit = false
        zoom = !isCompact ? id.map { zoomMemory.zoom(for: $0) } ?? .fit : .fit
    }

    private func setZoom(_ zoom: ZoomMode) {
        self.zoom = zoom
        if isCompact {
            if case .scale = zoom { compactResizeRequest += 1 }
        } else {
            // A zoom command may arrive before a new window's first sizing has settled.
            hasHandledInitialSizing = true
            remember()
        }
    }

    private func remember() {
        if !isCompact, let deviceID { zoomMemory.remember(zoom, for: deviceID) }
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
