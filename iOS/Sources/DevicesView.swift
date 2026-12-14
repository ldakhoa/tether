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
                            if model.isDemo {
                                Section("A made-up Mac with pictures of a sample app") {
                                    Button("Leave Demo", systemImage: "xmark.circle") { model.disconnect() }
                                }
                            } else {
                                if let mac = model.currentMac {
                                    Section("Connected to \(mac.name)") {
                                        Label("Key \(mac.fingerprint)", systemImage: "key")
                                    }
                                }
                                Button("Disconnect", systemImage: "xmark.circle", role: .destructive) { model.disconnect() }
                            }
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

/// Grouped like the Mac's sidebar: Devices, Simulators, Android Emulators, then whatever is
/// unavailable; booted first in each. Beside the mirror it is a sidebar with collapsible sections
/// and a quiet grey selection; in one column its rows lead to the mirror.
struct DeviceList: View {
    /// Simulators listed before "Show More", as on the Mac.
    static let simulatorLimit = 5

    @Environment(AppModel.self) private var model
    /// A sidebar beside the selected device's mirror, rather than one column.
    var besideMirror = false
    @State private var filterText = ""
    @State private var showsAllSimulators = false
    /// The sections folded away in the sidebar, remembered between launches (keys joined by commas).
    @AppStorage("collapsedDeviceSections") private var collapsedSections = ""

    private var filter: String { filterText.trimmingCharacters(in: .whitespaces) }

    var body: some View {
        @Bindable var model = model
        let filtering = !filter.isEmpty
        let sections = DeviceGroup.sections(for: model.devices.filter { $0.matches(filter) })
        List(selection: $model.selectedDeviceID) {
            // First in the list, under the title, like the notices on the Macs screen.
            if case .lost = model.connection {
                Section {
                    ConnectionBanner()
                        .listRowInsets(EdgeInsets())
                        .listRowBackground(Color.clear)
                }
            }
            ForEach(sections) { section in
                if besideMirror && !filtering {
                    Section(section.group.title, isExpanded: expansion(section.group)) {
                        rows(of: section, filtering: filtering)
                    }
                } else {
                    Section(section.group.title) {
                        rows(of: section, filtering: filtering)
                    }
                }
            }
        }
        .modifier(DeviceListStyle(sidebar: besideMirror))
        .searchable(text: $filterText, prompt: "Filter")
        .overlay {
            if model.devices.isEmpty {
                ContentUnavailableView("No Devices", systemImage: "iphone.slash", description: Text("The Mac has no simulators to show."))
            } else if filtering && sections.isEmpty {
                ContentUnavailableView.search(text: filter)
            }
        }
    }

    @ViewBuilder
    private func rows(of section: DeviceGroup.Section, filtering: Bool) -> some View {
        let shown = shownDevices(of: section, filtering: filtering)
        ForEach(shown, id: \.id) { device in
            let selected = besideMirror && model.selectedDeviceID == device.id
            DeviceRow(
                device: device,
                busy: model.busyDevices.contains(device.id),
                failure: model.deviceFailures[device.id]
            )
            .tag(device.id)
            // The Mac's selection: a quiet grey fill, with the row's colours unchanged. In one
            // column the row leads to the mirror and keeps no selection.
            .listRowBackground(besideMirror ? SidebarRowBackground(selected: selected) : nil)
            .contextMenu { DeviceActions(device: device) }
            // Shutting down ends whatever runs on the device: no full swipe.
            .swipeActions(allowsFullSwipe: device.state != .booted) { DeviceActions(device: device) }
        }
        let hidden = section.devices.count - shown.count
        if hidden > 0 {
            Button("Show \(hidden) More") {
                withAnimation { showsAllSimulators = true }
            }
            .font(.subheadline)
            .foregroundStyle(.secondary)
            .selectionDisabled()
            .listRowBackground(besideMirror ? SidebarRowBackground(selected: false) : nil)
            .accessibilityIdentifier("showMoreSimulators")
        }
    }

    /// Every device of a section, except that Simulators stops at `simulatorLimit` until "Show
    /// More" is tapped. A booted simulator and the selected device are always listed.
    private func shownDevices(of section: DeviceGroup.Section, filtering: Bool) -> [RemoteDevice] {
        guard section.group == .simulators, !filtering, !showsAllSimulators,
              section.devices.count > Self.simulatorLimit else { return section.devices }
        return section.devices.enumerated().filter { index, device in
            index < Self.simulatorLimit || device.state == .booted || device.id == model.selectedDeviceID
        }.map(\.element)
    }

    /// A sidebar section's disclosure, remembered between launches.
    private func expansion(_ group: DeviceGroup) -> Binding<Bool> {
        Binding(
            get: { !collapsedSections.split(separator: ",").contains(Substring(group.key)) },
            set: { expanded in
                var keys = Set(collapsedSections.split(separator: ",").map(String.init))
                if expanded { keys.remove(group.key) } else { keys.insert(group.key) }
                collapsedSections = keys.sorted().joined(separator: ",")
            }
        )
    }
}

/// The background of a sidebar row: clear, or the Mac's rounded grey fill when selected. Giving
/// every sidebar row its own background also keeps the system's accent-coloured selection away.
private struct SidebarRowBackground: View {
    let selected: Bool

    var body: some View {
        if selected {
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(Color(uiColor: .systemFill))
        } else {
            Color.clear
        }
    }
}

/// The system's sidebar style beside the mirror, inset grouped in one column.
private struct DeviceListStyle: ViewModifier {
    let sidebar: Bool

    func body(content: Content) -> some View {
        if sidebar { content.listStyle(.sidebar) } else { content.listStyle(.insetGrouped) }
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

/// A device as the Mac's sidebar shows it: a tile whose glyph is lit while the device runs, the
/// name, what kind of device it is (or why it is unavailable) and its OS version.
struct DeviceRow: View {
    let device: RemoteDevice
    let busy: Bool
    var failure: DeviceFailure?
    @Environment(\.dynamicTypeSize) private var typeSize

    /// Starting or stopping: the dot turns yellow and a spinner shows at the end of the row.
    private var isChanging: Bool { busy || device.state == .booting || device.state == .shuttingDown }

    /// Only for what the glyph cannot say; a lit or dim glyph already says running or stopped.
    private var dotColor: Color? {
        switch device.state {
        case .booting, .shuttingDown: .yellow
        case .unavailable: .orange
        case .booted, .shutdown: busy ? .yellow : nil
        }
    }

    /// What the device is, as on the Mac, or why it cannot be used.
    private var subtitle: String {
        if device.state == .unavailable { return device.unavailabilityReason ?? "Unavailable" }
        switch device.kind {
        case .physical: return device.modelName
        case .simulator: return "Simulator"
        case .emulator: return "Android Emulator"
        }
    }

    // Named colours rather than .primary and .secondary, so a selected row keeps them.
    private var primary: Color { Color(uiColor: .label) }
    private var secondary: Color { Color(uiColor: .secondaryLabel) }

    var body: some View {
        // At accessibility sizes the tile goes above the text, which then has the row's width.
        let layout = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 8))
            : AnyLayout(HStackLayout(spacing: 12))
        layout {
            DeviceTile(platform: device.platform, isActive: device.state == .booted, dotColor: dotColor)
            HStack(spacing: 4) {
                details
                Spacer(minLength: 4)
                if isChanging {
                    ProgressView()
                } else if !typeSize.isAccessibilitySize {
                    Text(device.osVersion)
                        .font(.subheadline)
                        .foregroundStyle(secondary)
                        .monospacedDigit()
                }
            }
        }
        .padding(.vertical, 2)
        .accessibilityElement(children: .combine)
        // The glyph and the dot say the state without words: VoiceOver says it.
        .accessibilityValue(device.state.title)
        .accessibilityIdentifier("device-\(device.name)")
    }

    private var details: some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(device.name)
                .fontWeight(.medium)
                .foregroundStyle(primary)
                .lineLimit(typeSize.isAccessibilitySize ? 2 : 1)
            Text(subtitle)
                .font(.subheadline)
                .foregroundStyle(secondary)
                .lineLimit(typeSize.isAccessibilitySize ? 2 : 1)
            // At accessibility sizes the version goes under the name, so neither is cut short.
            if typeSize.isAccessibilitySize, !isChanging {
                Text(device.osVersion)
                    .font(.subheadline)
                    .foregroundStyle(secondary)
                    .monospacedDigit()
            }
            if let failure {
                ProblemLine(text: failure.title)
                    .font(.subheadline)
            }
        }
    }
}

/// The list's sections, in order. Unavailable devices of every kind go to the last one.
enum DeviceGroup: Int, CaseIterable, Identifiable {
    case devices, simulators, emulators, unavailable

    var id: Int { rawValue }

    init(_ device: RemoteDevice) {
        if device.state == .unavailable {
            self = .unavailable
            return
        }
        switch device.kind {
        case .physical: self = .devices
        case .simulator: self = .simulators
        case .emulator: self = .emulators
        }
    }

    var title: String {
        switch self {
        case .devices: "Devices"
        case .simulators: "Simulators"
        case .emulators: "Android Emulators"
        case .unavailable: "Unavailable"
        }
    }

    /// The name a collapsed section is remembered by.
    var key: String {
        switch self {
        case .devices: "devices"
        case .simulators: "simulators"
        case .emulators: "emulators"
        case .unavailable: "unavailable"
        }
    }

    struct Section: Identifiable {
        let group: DeviceGroup
        let devices: [RemoteDevice]
        var id: DeviceGroup { group }
    }

    static func sections(for devices: [RemoteDevice]) -> [Section] {
        let grouped = Dictionary(grouping: devices, by: DeviceGroup.init)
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

extension RemoteDevice {
    /// Whether the filter's text appears in the name, the model or the OS version. An empty
    /// filter matches every device.
    func matches(_ filter: String) -> Bool {
        filter.isEmpty || [name, modelName, osVersion].contains { $0.localizedStandardContains(filter) }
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
}
