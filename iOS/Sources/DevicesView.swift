import SwiftUI
import TetherRemoteClient

/// The Mac's devices beside the selected device's mirror. One column on iPhone and in narrow
/// windows, a sidebar and the mirror otherwise.
struct DevicesView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        NavigationSplitView {
            DeviceList()
                .navigationTitle(model.currentMac?.name ?? "Devices")
                .toolbar {
                    ToolbarItem(placement: .topBarLeading) {
                        Menu {
                            if let mac = model.currentMac {
                                Text("Connected to \(mac.name)")
                                Text("Key \(mac.fingerprint)")
                            }
                            Button("Disconnect", systemImage: "xmark.circle") { model.disconnect() }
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
        .safeAreaInset(edge: .top) { ConnectionBanner() }
    }
}

/// Grouped like the Mac's sidebar: Devices, then Simulators and Emulators; booted first.
struct DeviceList: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        List(selection: $model.selectedDeviceID) {
            ForEach(DeviceGroup.sections(for: model.devices)) { section in
                Section(section.group.title) {
                    ForEach(section.devices, id: \.id) { device in
                        DeviceRow(device: device, busy: model.busyDevices.contains(device.id))
                            .tag(device.id)
                            .contextMenu { DeviceActions(device: device) }
                            .swipeActions { DeviceActions(device: device) }
                    }
                }
            }
        }
        .overlay {
            if model.devices.isEmpty {
                ContentUnavailableView("No Devices", systemImage: "iphone.slash", description: Text("The Mac has no simulators to show."))
            }
        }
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

    var body: some View {
        HStack(spacing: 12) {
            ZStack(alignment: .bottomTrailing) {
                Image(systemName: device.platform.symbolName)
                    .font(.title2)
                    .foregroundStyle(device.state == .booted ? Color.accentColor : .secondary)
                    .frame(width: 32, height: 32)
                if device.state != .shutdown {
                    Circle()
                        .fill(device.state.color)
                        .frame(width: 9, height: 9)
                        .overlay(Circle().stroke(.background, lineWidth: 1.5))
                }
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(device.name).lineLimit(1)
                Text(device.kind == .physical ? device.modelName : device.state.title)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            Spacer(minLength: 4)
            if busy {
                ProgressView()
            } else {
                Text(device.osVersion)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .monospacedDigit()
            }
        }
        .accessibilityElement(children: .combine)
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
