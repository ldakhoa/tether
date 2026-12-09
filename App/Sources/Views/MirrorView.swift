import AppKit
import SwiftUI
import TetherTheme
import TetherCore

/// One booted device: the mirror in its drawn frame, the bar under it, and banners. The rest of
/// its controls are in the title bar (`CanvasToolbar`).
struct MirrorView: View {
    let mirror: MirrorModel
    let window: WindowState
    @AppStorage(Preferences.hideMirrorPanHint) private var hidesPanHint = false

    var body: some View {
        @Bindable var window = window
        let barHeight = CompactWindowSizing.actionBarHeight
        ZStack {
            MirrorSurface(mirror: mirror, window: window,
                          bottomFitInset: window.isCompact ? 0 : barHeight)
                .accessibilityLabel("Screen of \(mirror.device.name)")
                .padding(.bottom, window.isCompact ? barHeight : 0)
                .ignoresSafeArea(.container, edges: window.isCompact ? [] : .top)

            VStack(spacing: 0) {
                ZStack {
                    Color.clear.allowsHitTesting(false)
                    MirrorStateOverlay(mirror: mirror)
                }
                    .frame(minWidth: 0, maxWidth: .infinity, maxHeight: .infinity)
                    .overlay(alignment: .top) {
                        VStack(spacing: 8) {
                            // The main window also shows requests that name no device.
                            HandoffBannerSlot(
                                deviceID: mirror.device.id,
                                includesUnassigned: !window.isDeviceWindow,
                                takesKeys: !window.capturesKeyboard
                            )
                            AgentDrivingBanner(deviceID: mirror.device.id, window: window)
                            if case .installing(let name)? = mirror.currentApps?.installState {
                                HStack(spacing: 8) {
                                    ProgressView().controlSize(.small)
                                    Text("Installing \(name)…")
                                        .lineLimit(1)
                                        .truncationMode(.middle)
                                }
                                .font(.callout)
                                .padding(.horizontal, 14)
                                .padding(.vertical, 7)
                                .glassEffect(.regular, in: .capsule)
                            }
                            if let notice = mirror.notice {
                                NoticeBanner(notice: notice) { mirror.notice = nil }
                                    .transition(.move(edge: .top).combined(with: .opacity))
                            } else if window.capturesKeyboard {
                                KeyboardCaptureBanner()
                                    .transition(.move(edge: .top).combined(with: .opacity))
                            }
                        }
                        .padding(.top, 12)
                        .padding(.horizontal, 16)
                    }
                    .overlay(alignment: .bottom) {
                        if !window.isCompact, window.zoom != .fit, window.isZoomedBeyondFit,
                           mirror.phase == .live, mirror.display != nil, !hidesPanHint {
                            ViewThatFits(in: .horizontal) {
                                MirrorPanHint { hidesPanHint = true }
                                    .fixedSize()
                                Color.clear.frame(width: 0, height: 0)
                            }
                            .padding(.horizontal, 8)
                        }
                    }
                    .animation(.smooth(duration: 0.25), value: mirror.notice)
                    .animation(.smooth(duration: 0.25), value: window.capturesKeyboard)

                MirrorBottomBar(mirror: mirror, window: window)
                    .padding(.horizontal, 8)
                    .frame(maxWidth: .infinity)
                    .frame(height: barHeight - 22)
                    .padding(.top, 8)
                    .padding(.bottom, 14)
            }
        }
        .onAppear { mirror.addViewer() }
        .onDisappear { mirror.removeViewer() }
        .onChange(of: window.designTools.comparison?.url) { warnIfDesignDoesNotFit() }
        .sheet(isPresented: $window.isTypingText) {
            TypeTextSheet(mirror: mirror)
        }
    }
}

private struct MirrorPanHint: View {
    let dismiss: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "arrow.up.and.down.and.arrow.left.and.right")
                .font(.title3)
                .foregroundStyle(Color.accentColor)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text("Pan the Mirror")
                    .font(.callout.bold())
                Text("Hold Option–Command and drag to move around.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Button(action: dismiss) {
                Image(systemName: "xmark.circle.fill")
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss Pan Hint")
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 7)
        .background(.regularMaterial, in: .rect(cornerRadius: 12))
    }
}

extension MirrorView {
    /// A design of another shape than the screen still shows, drawn from the top; say so once.
    private func warnIfDesignDoesNotFit() {
        guard let design = window.designTools.comparison, let info = mirror.displayInfo else { return }
        let screen = mirror.orientation.uprightSize(for: info.pointSize)
        guard design.mismatchWarning(screenSize: screen) != nil else { return }
        mirror.show(MirrorModel.Notice(
            title: "Design Is Not the Screen’s Shape",
            message: "\(design.name) is drawn as wide as the screen, from the top.",
            isError: true
        ))
    }
}

/// Shown while the keyboard is captured: how to get it back.
struct KeyboardCaptureBanner: View {
    /// It says so for a few seconds after the capture starts, then gets out of the way.
    @State private var isShowing = true

    var body: some View {
        if isShowing {
            label
                .task {
                    try? await Task.sleep(for: .seconds(3))
                    withAnimation(.smooth(duration: 0.4)) { isShowing = false }
                }
        }
    }

    private var label: some View {
        Label("Hold Escape to release the keyboard", systemImage: "keyboard")
            .font(.callout.weight(.medium))
            .lineLimit(1)
            .padding(.horizontal, 14)
            .padding(.vertical, 7)
            .glassEffect(.regular, in: .capsule)
            .accessibilityAddTraits(.isStaticText)
    }
}

/// What sits on the dark screen while there is no picture.
struct MirrorStateOverlay: View {
    let mirror: MirrorModel

    var body: some View {
        Group {
            switch mirror.phase {
            case .live:
                if mirror.display == nil {
                    message("No Picture", detail: "\(mirror.device.name) does not stream its screen.")
                }
            case .idle, .connecting:
                ProgressView()
                    .controlSize(.small)
            case .failed(let error):
                VStack(spacing: 10) {
                    message("Can’t Connect", detail: error)
                    Button("Reconnect") { mirror.reconnect() }
                }
            case .stopped:
                VStack(spacing: 10) {
                    message("Mirroring Stopped", detail: "The device keeps running, and agents can still use it.")
                    Button("Start Mirroring") { mirror.connect() }
                }
            }
        }
        .environment(\.colorScheme, .dark)
        .frame(maxWidth: 220)
    }

    private func message(_ title: String, detail: String) -> some View {
        VStack(spacing: 4) {
            Text(title)
                .font(.headline)
            Text(detail)
                .font(.callout)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
        }
    }
}

struct MirrorSurface: NSViewRepresentable {
    let mirror: MirrorModel
    let window: WindowState
    let bottomFitInset: CGFloat
    @AppStorage(Preferences.showDeviceFrame) private var showsFrame = true
    @AppStorage(Preferences.showTouches) private var showsTouches = true
    @AppStorage(Preferences.keyboardCapturePolicy) private var shortcutPolicy = KeyboardCapturePolicy.default.rawValue
    @AppStorage(Preferences.showGrid) private var showsGrid = false
    @AppStorage(Preferences.gridSpacing) private var gridSpacing = GridSettings.defaultSpacing
    @AppStorage(Preferences.gridColor) private var gridColor = GridSettings.defaultColor
    @AppStorage(Preferences.gridOpacity) private var gridOpacity = GridSettings.defaultOpacity
    @AppStorage(Preferences.showRulers) private var showsRulers = false
    @Environment(AppModel.self) private var appModel: AppModel?

    func makeNSView(context: Context) -> MirrorNSView {
        let view = MirrorNSView()
        // Recording the fold (`-DemoFoldClip`) moves the foldable's model a fixed step per frame.
        view.stepsModelByHand = LaunchOptions.current.layout.foldClipFolder != nil
        view.onInput = { [weak mirror] in mirror?.send($0) }
        view.onControl = { [weak mirror] in mirror?.click($0) }
        view.controlHelp = { [weak mirror] control in mirror.map { control.help(on: $0.device) } ?? control.title }
        view.onPaste = { [weak mirror] in mirror?.pasteText($0) }
        view.onCopy = { [weak mirror] in mirror?.copyScreen() }
        view.onScaleChange = { [weak window] scale in
            // Not during the layout pass that reported it.
            DispatchQueue.main.async { window?.setEffectiveScale(scale) }
        }
        view.onZoomBeyondFitChange = { [weak window] beyondFit in
            DispatchQueue.main.async { window?.isZoomedBeyondFit = beyondFit }
        }
        view.claimInitialDeviceSizing = { [weak window] in window?.claimInitialDeviceSizing() == true }
        view.onReleaseKeyboard = { [weak window] in window?.capturesKeyboard = false }
        view.onDropDesignImage = { [weak window] url in window?.designTools.loadComparison(from: url) }
        view.acceptsAppDrop = { [weak mirror] urls in mirror?.acceptsAppDrop(urls) == true }
        view.onDropApps = { [weak mirror] urls in mirror?.installDroppedApps(urls) }
        view.onScriptCommand = { [weak mirror] command in
            switch command {
            case .screenshot: mirror?.saveScreenshot(withFrame: false)
            case .screenshotWithFrame: mirror?.saveScreenshot(withFrame: true)
            case .record: mirror?.toggleRecording()
            }
        }
        return view
    }

    func updateNSView(_ view: MirrorNSView, context: Context) {
        view.show(mirror.phase == .live ? mirror.display : nil)
        view.configure(MirrorNSView.Configuration(
            device: mirror.device,
            orientation: mirror.orientation,
            showsFrame: showsFrame,
            showsTouches: showsTouches,
            zoom: window.zoom,
            canMultiTouch: mirror.canMultiTouch,
            hasDigitalCrown: mirror.hasDigitalCrown,
            isCompact: window.isCompact,
            compactResizeRequest: window.compactResizeRequest,
            sizesWindowToDevice: window.isDeviceWindow,
            bottomFitInset: bottomFitInset,
            placeholderDisplaySize: mirror.device.placeholderScreenSize,
            capturesKeyboard: window.capturesKeyboard && mirror.canType,
            shortcutPolicy: KeyboardCapturePolicy(rawValue: shortcutPolicy) ?? .default,
            designOverlay: designOverlay,
            hingeAngle: mirror.hingeAngle,
            isFolding: mirror.pendingFold != nil,
            activeDisplayIsCover: mirror.activeDisplay?.isCover,
            activeDisplayFoldAxis: mirror.activeDisplay?.foldAxis
        ))
        view.pointerTool = window.designTools.pointerTool
        // The Web Inspector's element picker takes the mouse while its page is in inspect mode.
        if window.designTools.pointerTool == nil, let picker = appModel?.environment.webInspector?.picker(for: mirror.device.id) {
            view.pointerTool = picker
        }
    }

    private var designOverlay: DesignOverlayConfiguration {
        let tools = window.designTools
        let comparison = tools.comparison.flatMap { design in
            design.isVisible
                ? DesignOverlayConfiguration.Comparison(image: design.image, size: design.size, opacity: design.opacity, blend: design.blend)
                : nil
        }
        return DesignOverlayConfiguration(
            grid: showsGrid
                ? .init(spacing: GridSettings.clampedSpacing(gridSpacing), color: GridSettings.color(hex: gridColor), opacity: gridOpacity)
                : nil,
            showsRulers: showsRulers,
            comparison: comparison,
            highlights: tools.highlights,
            pixelsPerPoint: mirror.displayInfo.map { CGFloat($0.scale) } ?? 3
        )
    }

    static func dismantleNSView(_ view: MirrorNSView, coordinator: ()) {
        view.stop()
    }
}

/// A device that is not running, drawn with a dark screen.
struct DevicePlaceholder: NSViewRepresentable {
    let device: DeviceDescriptor
    @AppStorage(Preferences.showDeviceFrame) private var showsFrame = true

    func makeNSView(context: Context) -> MirrorNSView { MirrorNSView() }

    func updateNSView(_ view: MirrorNSView, context: Context) {
        view.configure(MirrorNSView.Configuration(
            device: device,
            showsFrame: showsFrame,
            showsTouches: false,
            placeholderDisplaySize: device.placeholderScreenSize
        ))
    }
}

extension DeviceDescriptor {
    /// A typical screen size for the device's kind, in points, for drawing it before its
    /// display is known.
    var placeholderScreenSize: CGSize {
        // A foldable that is not running is drawn closed, with its cover display's own shape:
        // a typical phone's taller screen does not fit the closed device.
        if DeviceShapeCatalog.isAppleFoldable(self) { return DeviceShapeCatalog.coverDisplaySize }
        if DeviceShapeCatalog.isAndroidFlip(self) { return CGSize(width: 400, height: 420) }
        if DeviceShapeCatalog.isAndroidBookFoldable(self) { return CGSize(width: 411, height: 923) }
        if DeviceShapeCatalog.isAndroidTablet(self, screenSize: .zero) { return CGSize(width: 800, height: 1280) }
        return switch platform {
        case .iPadOS: CGSize(width: 820, height: 1180)
        case .watchOS: CGSize(width: 205, height: 251)
        case .tvOS: CGSize(width: 960, height: 540)
        case .visionOS: CGSize(width: 1280, height: 720)
        case .android: CGSize(width: 412, height: 915)
        case .iOS: CGSize(width: 402, height: 874)
        }
    }
}

struct NoticeBanner: View {
    let notice: MirrorModel.Notice
    let dismiss: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: notice.isError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                .foregroundStyle(notice.isError ? AnyShapeStyle(.theme.warning) : AnyShapeStyle(.theme.success))
                .font(.title3)
            VStack(alignment: .leading, spacing: 1) {
                Text(notice.title)
                    .fontWeight(.semibold)
                if let message = notice.message {
                    Text(message)
                        .font(.caption)
                        .foregroundStyle(.theme.secondaryText)
                        .lineLimit(2)
                        .truncationMode(.middle)
                }
            }
            if let url = notice.fileURL {
                Button("Show in Finder") {
                    NSWorkspace.shared.activateFileViewerSelecting([url])
                    dismiss()
                }
                .controlSize(.small)
            }
        }
        .font(.callout)
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
        .glassEffect(in: .rect(cornerRadius: 14))
        .frame(maxWidth: 460)
        .accessibilityElement(children: .contain)
    }
}
