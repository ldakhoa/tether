import SwiftUI
import TetherRemoteClient

/// The Mac's devices beside the selected device's mirror. One column on iPhone and in narrow
/// windows, a sidebar and the mirror otherwise.
struct DevicesView: View {
    @Environment(AppModel.self) private var model
    /// Outside the split view: regular when the sidebar sits beside the mirror (the sidebar column
    /// itself always reports compact).
    @Environment(\.horizontalSizeClass) private var sizeClass

    var body: some View {
        @Bindable var model = model
        NavigationSplitView {
            DeviceList(besideMirror: sizeClass == .regular)
                .navigationTitle(model.currentMac?.name ?? "Devices")
                .toolbar {
                    ToolbarItem(placement: .primaryAction) {
                        Menu {
                            if let mac = model.currentMac {
                                Section("Connected to \(mac.name)") {
                                    Label("Key \(mac.fingerprint)", systemImage: "key")
                                }
                            }
                            Button("Disconnect", systemImage: "xmark.circle", role: .destructive) { model.disconnect() }
                        } label: {
                            Label("Mac", systemImage: "desktopcomputer")
                        }
                        .accessibilityIdentifier("macMenu")
                    }
                }
        } detail: {
            if let device = model.selectedDevice {
                MirrorScreen(device: device)
                    .id(device.id)
            } else {
                ContentUnavailableView("Choose a Device", systemImage: "iphone", description: Text("Pick a simulator to see and control it."))
            }
        }
        .animation(.default, value: model.connection)
        .sensoryFeedback(trigger: model.deviceActionResult) { _, result in
            guard let result else { return nil }
            return result.succeeded ? .success : .error
        }
    }
}

/// Grouped like the Mac's sidebar: Devices, then Simulators and Emulators; booted first.
struct DeviceList: View {
    @Environment(AppModel.self) private var model
    /// The selected row stays filled with the accent colour while its mirror shows beside it.
    var besideMirror = false
    @Environment(\.horizontalSizeClass) private var sizeClass

    var body: some View {
        @Bindable var model = model
        List(selection: $model.selectedDeviceID) {
            // First in the list, under the title, like the notices on the Macs screen.
            if case .lost = model.connection {
                Section {
                    ConnectionBanner()
                        .listRowInsets(EdgeInsets())
                        .listRowBackground(Color.clear)
                }
            }
            ForEach(DeviceGroup.sections(for: model.devices)) { section in
                Section(section.group.title) {
                    ForEach(section.devices, id: \.id) { device in
                        DeviceRow(
                            device: device,
                            busy: model.busyDevices.contains(device.id),
                            failure: model.deviceFailures[device.id],
                            // The sidebar fills the selected row with the accent colour.
                            highlighted: besideMirror && model.selectedDeviceID == device.id
                        )
                        .tag(device.id)
                        .contextMenu { DeviceActions(device: device) }
                        // Shutting down ends whatever runs on the device: no full swipe.
                        .swipeActions(allowsFullSwipe: device.state != .booted) { DeviceActions(device: device) }
                    }
                }
            }
        }
        .modifier(CompactListStyle(compact: sizeClass == .compact))
        .overlay {
            if model.devices.isEmpty {
                ContentUnavailableView("No Devices", systemImage: "iphone.slash", description: Text("The Mac has no simulators to show."))
            }
        }
    }
}

/// Inset grouped in one column; the system's sidebar style when the list is a sidebar.
private struct CompactListStyle: ViewModifier {
    let compact: Bool

    func body(content: Content) -> some View {
        if compact { content.listStyle(.insetGrouped) } else { content }
    }
}

struct DeviceActions: View {
    @Environment(AppModel.self) private var model
    let device: RemoteDevice

    var body: some View {
        if device.state == .booted {
            Button("Shut Down", systemImage: "power") { model.shutdown(device) }
                .tint(.orange)
        } else if device.canBoot && device.state == .shutdown {
            Button("Boot", systemImage: "play.fill") { model.boot(device) }
                .tint(.green)
        }
    }
}

struct DeviceRow: View {
    let device: RemoteDevice
    let busy: Bool
    var failure: DeviceFailure?
    /// On the accent-filled selection: white, as the accent and grey would not read on it.
    var highlighted = false
    @ScaledMetric(relativeTo: .title2) private var iconSize = 32
    @ScaledMetric(relativeTo: .title2) private var dotSize = 9
    @Environment(\.dynamicTypeSize) private var typeSize
    /// Increased on a selected sidebar row, where the accent colour would vanish into the selection.

    private var secondaryStyle: AnyShapeStyle {
        highlighted ? AnyShapeStyle(Color.white.opacity(0.85)) : AnyShapeStyle(.secondary)
    }

    private var iconStyle: AnyShapeStyle {
        if highlighted { return AnyShapeStyle(Color.white) }
        return device.state == .booted ? AnyShapeStyle(Color.accentColor) : AnyShapeStyle(.secondary)
    }

    var body: some View {
        HStack(spacing: 12) {
            ZStack(alignment: .bottomTrailing) {
                Image(systemName: device.platform.symbolName)
                    .font(.title2)
                    .foregroundStyle(iconStyle)
                    .frame(width: iconSize, height: iconSize)
                if device.state != .shutdown {
                    Circle()
                        .fill(device.state.color)
                        .frame(width: dotSize, height: dotSize)
                        .overlay(Circle().stroke(.background, lineWidth: 1.5))
                }
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(device.name).lineLimit(2)
                Text(device.kind == .physical ? device.modelName : device.state.title)
                    .font(.subheadline)
                    .foregroundStyle(secondaryStyle)
                    .lineLimit(typeSize.isAccessibilitySize ? 2 : 1)
                // At accessibility sizes the version goes under the name, so neither is cut short.
                if typeSize.isAccessibilitySize, !busy {
                    Text(device.osVersion)
                        .font(.subheadline)
                        .foregroundStyle(secondaryStyle)
                }
                if let failure {
                    ProblemLine(text: failure.title)
                        .font(.subheadline)
                }
            }
            Spacer(minLength: 4)
            if busy {
                ProgressView()
            } else if !typeSize.isAccessibilitySize {
                Text(device.osVersion)
                    .font(.subheadline)
                    .foregroundStyle(secondaryStyle)
                    .monospacedDigit()
            }
        }
        .accessibilityElement(children: .combine)
        // The dot's colour is also said in words, for physical devices whose line shows the model.
        .accessibilityValue(device.kind == .physical ? device.state.title : "")
        .accessibilityIdentifier("device-\(device.name)")
    }
}

enum DeviceGroup: Int, CaseIterable, Identifiable {
    case devices, simulators, emulators

    var id: Int { rawValue }

    init(kind: RemoteDeviceKind) {
        switch kind {
        case .physical: self = .devices
        case .simulator: self = .simulators
        case .emulator: self = .emulators
        }
    }

    var title: String {
        switch self {
        case .devices: "Devices"
        case .simulators: "Simulators"
        case .emulators: "Emulators"
        }
    }

    struct Section: Identifiable {
        let group: DeviceGroup
        let devices: [RemoteDevice]
        var id: DeviceGroup { group }
    }

    static func sections(for devices: [RemoteDevice]) -> [Section] {
        let grouped = Dictionary(grouping: devices) { DeviceGroup(kind: $0.kind) }
        return allCases.compactMap { group in
            guard let members = grouped[group], !members.isEmpty else { return nil }
            return Section(group: group, devices: members.sorted { lhs, rhs in
                if (lhs.state == .booted) != (rhs.state == .booted) { return lhs.state == .booted }
                switch lhs.name.localizedStandardCompare(rhs.name) {
                case .orderedAscending: return true
                case .orderedDescending: return false
                case .orderedSame: return lhs.osVersion.compare(rhs.osVersion, options: .numeric) == .orderedDescending
                }
            })
        }
    }
}

extension RemoteDevicePlatform {
    var symbolName: String {
        switch self {
        case .ios: "iphone"
        case .ipadOs: "ipad"
        case .watchOs: "applewatch"
        case .tvOs: "appletv"
        case .visionOs: "vision.pro"
        case .android: "smartphone"
        }
    }
}

extension RemoteDeviceState {
    var title: String {
        switch self {
        case .shutdown: "Shut Down"
        case .booting: "Booting"
        case .booted: "Booted"
        case .shuttingDown: "Shutting Down"
        case .unavailable: "Unavailable"
        }
    }

    var color: Color {
        switch self {
        case .booted: .green
        case .booting, .shuttingDown: .yellow
        case .unavailable: .red
        case .shutdown: .gray
        }
    }
}
