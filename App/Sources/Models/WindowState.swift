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
    var isEditingHingeTimeline = false
    /// Keystrokes, shortcuts included, go to the device instead of the Mac.
    var capturesKeyboard = false
    /// The scale that fits the current canvas, even while a fixed zoom is selected.
    private(set) var effectiveScale: CGFloat = 1
    /// The scale at which the display the window is on shows the device's picture pixel for pixel.
    @ObservationIgnored var pixelExactScale: CGFloat?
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
    /// The main window's device canvas; nil in other windows. While it shows, the zoom commands
    /// zoom the canvas.
    var deviceCanvas: DeviceCanvasModel?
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

    /// Whether the window shows the device canvas rather than one device.
    var showsDeviceCanvas: Bool { deviceCanvas?.isShown == true }

    var canZoomIn: Bool {
        if let canvas = shownCanvas { return canvas.canZoomIn }
        return ZoomLevels.zoomIn(from: scaleForZoomStep) != nil
    }

    var canZoomOut: Bool {
        if let canvas = shownCanvas { return canvas.canZoomOut }
        return ZoomLevels.zoomOut(from: scaleForZoomStep) != nil
    }

    private var shownCanvas: DeviceCanvasModel? { showsDeviceCanvas ? deviceCanvas : nil }

    func zoomIn() {
        if let canvas = shownCanvas { return canvas.zoomIn() }
        guard let scale = ZoomLevels.zoomIn(from: scaleForZoomStep, stoppingAt: pixelExactScale) else { return }
        setZoom(.scale(scale))
    }

    func zoomOut() {
        if let canvas = shownCanvas { return canvas.zoomOut() }
        guard let scale = ZoomLevels.zoomOut(from: scaleForZoomStep, stoppingAt: pixelExactScale) else { return }
        setZoom(.scale(scale))
    }

    func actualSize() {
        if let canvas = shownCanvas { return canvas.actualSize() }
        setZoom(.scale(1))
    }

    /// The device at its real size on this Mac's screen; `scale` comes from `PhysicalSize`.
    /// Nil (a screen that does not report its size) leaves the zoom as it is.
    func physicalSize(scale: CGFloat?) {
        if let canvas = shownCanvas { return canvas.physicalSize(scale: scale) }
        guard let scale, scale.isFinite, scale > 0 else { return }
        setZoom(.scale(scale))
    }

    /// Follow the window's size from now on.
    func fitToWindow() {
        if let canvas = shownCanvas { return canvas.zoomToFit() }
        setZoom(.fit)
    }

    /// Shows another device, at the zoom it was last shown at.
    func show(_ id: DeviceID?) {
        guard id != deviceID else { return }
        deviceID = id
        isEditingHingeTimeline = false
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
