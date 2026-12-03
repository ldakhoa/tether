import AppKit
import SwiftUI
import TetherCore

/// One booted device: the mirror in its drawn frame, the controls on the right edge, the bar
/// under it, and banners.
struct MirrorView: View {
    let mirror: MirrorModel
    let window: WindowState

    var body: some View {
        @Bindable var window = window
        VStack(spacing: 0) {
            ZStack {
                MirrorSurface(mirror: mirror, window: window)
                    .accessibilityLabel("Screen of \(mirror.device.name)")
                MirrorStateOverlay(mirror: mirror)
            }
            // Room for the controls on the right, on both sides so the device stays centred.
            .padding(.horizontal, MirrorSideControls.width + 20)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .overlay(alignment: .trailing) {
                MirrorSideControls(mirror: mirror, window: window)
                    .padding(.trailing, 14)
            }
            .overlay(alignment: .top) {
                if let notice = mirror.notice {
                    NoticeBanner(notice: notice) { mirror.notice = nil }
                        .padding(.top, 12)
                        .transition(.move(edge: .top).combined(with: .opacity))
                }
            }
            .animation(.smooth(duration: 0.25), value: mirror.notice)
            MirrorBottomBar(mirror: mirror, window: window)
                .padding(.top, 8)
                .padding(.bottom, 14)
        }
        .onAppear { mirror.addViewer() }
        .onDisappear { mirror.removeViewer() }
        .sheet(isPresented: $window.isTypingText) {
            TypeTextSheet(mirror: mirror)
        }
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
    @AppStorage(Preferences.showDeviceFrame) private var showsFrame = true
    @AppStorage(Preferences.showTouches) private var showsTouches = true

    func makeNSView(context: Context) -> MirrorNSView {
        let view = MirrorNSView()
        view.onInput = { [weak mirror] in mirror?.send($0) }
        view.onControl = { [weak mirror] in mirror?.trigger($0) }
        view.onPaste = { [weak mirror] in mirror?.pasteText($0) }
        view.onCopy = { [weak mirror] in mirror?.copyScreen() }
        view.onScaleChange = { [weak window] scale in
            // Not during the layout pass that reported it.
            DispatchQueue.main.async { window?.setEffectiveScale(scale) }
        }
        view.onResizedByHand = { [weak window] in window?.windowWasResizedByHand() }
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
            resizeRequest: window.resizeRequest,
            sizesWindowToDevice: window.isDeviceWindow,
            placeholderDisplaySize: mirror.device.placeholderScreenSize
        ))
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
        switch platform {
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
                .foregroundStyle(notice.isError ? .orange : .green)
                .font(.title3)
            VStack(alignment: .leading, spacing: 1) {
                Text(notice.title)
                    .fontWeight(.semibold)
                if let message = notice.message {
                    Text(message)
                        .font(.caption)
                        .foregroundStyle(.secondary)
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
