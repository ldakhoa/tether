import SwiftUI
import TetherCore
import TetherTheme

/// The main window's detail area: the selected device, or how to connect one.
struct DeviceDetailView: View {
    let window: WindowState
    @Environment(AppModel.self) private var model

    var body: some View {
        if let device = model.selectedDevice {
            DeviceContentView(device: device, window: window)
                .id(device.id)
        } else {
            ConnectDeviceView()
                .overlay(alignment: .top) {
                    HandoffBannerSlot(deviceID: nil, includesUnassigned: true)
                        .padding(.top, 12)
                        .padding(.horizontal, 16)
                }
        }
    }
}

/// One device as a window shows it: the mirror when it runs, otherwise the device drawn dark
/// with what to do about it.
struct DeviceContentView: View {
    let device: DeviceDescriptor
    let window: WindowState
    @Environment(AppModel.self) private var model

    var body: some View {
        if device.state == .booted {
            MirrorView(mirror: model.mirror(for: device), window: window)
        } else {
            ZStack {
                DevicePlaceholder(device: device)
                Group {
                    if device.state == .unavailable {
                        UnavailableDeviceMessage(device: device)
                    } else {
                        NotBootedMessage(device: device)
                    }
                }
                .environment(\.colorScheme, .dark)
                .frame(maxWidth: 240)
            }
            // Same space under the device as the mirror's bar, so it does not jump on start.
            .padding(.bottom, CompactWindowSizing.actionBarHeight)
            .frame(minWidth: 0, maxWidth: .infinity, maxHeight: .infinity)
            .overlay(alignment: .top) {
                HandoffBannerSlot(deviceID: device.id, includesUnassigned: !window.isDeviceWindow)
                    .padding(.top, 12)
                    .padding(.horizontal, 16)
            }
        }
    }
}

struct UnavailableDeviceMessage: View {
    let device: DeviceDescriptor
    @Environment(AppModel.self) private var model

    var body: some View {
        let pairing = device.canBePaired && model.devices.isTransitioning(device.id)
        VStack(spacing: 8) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.title2)
                .foregroundStyle(.orange)
            Text(device.unavailabilityReason.flatMap { $0.isEmpty ? nil : $0 } ?? "Unavailable")
                .font(.headline)
                .multilineTextAlignment(.center)
            Text(pairing ? UnavailabilityAdvice.whilePairing : UnavailabilityAdvice.advice(for: device))
                .font(.callout)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
            HStack {
                if pairing {
                    ProgressView()
                        .controlSize(.small)
                } else {
                    if device.canBePaired {
                        Button("Pair") { model.devices.pair(device.id) }
                    }
                    Button("Check Again") { Task { await model.devices.reload() } }
                }
            }
            .padding(.top, 4)
        }
    }
}

struct NotBootedMessage: View {
    let device: DeviceDescriptor
    @Environment(AppModel.self) private var model

    var body: some View {
        let busy = model.devices.isTransitioning(device.id) || device.state == .booting || device.state == .shuttingDown
        VStack(spacing: 10) {
            if busy {
                ProgressView()
                    .controlSize(.small)
                Text(device.state == .shuttingDown ? "Shutting Down…" : "Starting…")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            } else if device.state == .shutdown {
                Button {
                    model.devices.boot(device.id)
                } label: {
                    Label("Start", systemImage: "power")
                        .fontWeight(.semibold)
                        .padding(.horizontal, 6)
                }
                .buttonStyle(.themeProminent)
                .controlSize(.extraLarge)
                .help("Start \(device.name)")
            }
        }
    }
}

/// A window of its own for one device: the mirror, its toolbar and an optional inspector.
struct DeviceWindowView: View {
    let deviceID: DeviceID
    @Environment(AppModel.self) private var model
    @State private var window = WindowState(isDeviceWindow: true, showsInspector: false)

    var body: some View {
        @Bindable var window = window
        let device = model.devices.device(deviceID)
        Group {
            if let device {
                DeviceContentView(device: device, window: window)
            } else {
                ContentUnavailableView("Device Removed", systemImage: "iphone.slash",
                                       description: Text("This device is no longer available."))
            }
        }
        .navigationTitle(Tether.identity.windowTitle(device?.name ?? "Device"))
        .navigationSubtitle(model.titleSubtitle(of: device))
        .frame(minWidth: WindowLayout.minimumCanvasWidth, maxWidth: .infinity, maxHeight: .infinity)
        .toolbar {
            CanvasToolbar(window: window, device: device, offersCompactWindow: false)
        }
        .inspector(isPresented: $window.showsInspector) {
            InspectorView(deviceID: deviceID, window: window)
                .inspectorColumnWidth(WindowLayout.inspectorWidth)
                .toolbar {
                    if window.showsInspector {
                        InspectorTabsToolbar(window: window)
                    }
                }
        }
        .focusedSceneValue(\.commandTarget, CommandTarget(deviceID: deviceID, window: window))
        .tracksDevice(device, in: window)
        // Room for the canvas beside the inspector, as in the main window. Without it the window
        // narrows until the inspector covers the canvas and the canvas's edge shows through it.
        .frame(
            minWidth: max(300, WindowLayout.minimumWindowWidth(showsSidebar: false, showsInspector: window.showsInspector)),
            minHeight: 360
        )
    }
}
