import SwiftUI
import TetherTheme
import TetherCore

extension DeviceID {
    /// The "No devices" row: selectable, but not a device.
    static let noDevicesRow = DeviceID("tether.no-devices")
}

struct DeviceSidebar: View {
    /// Simulators listed before "Show More".
    static let simulatorLimit = 5

    @Environment(AppModel.self) private var model
    @Environment(\.openWindow) private var openWindow
    @State private var renaming: DeviceDescriptor?
    @State private var newName = ""
    @State private var deleting: DeviceDescriptor?
    @State private var shuttingDown: DeviceDescriptor?
    @State private var isCreating = false
    @State private var creatingPlatform: DevicePlatform?
    @State private var showsAllSimulators = false
    @FocusState private var isFilterFocused: Bool

    var body: some View {
        @Bindable var devices = model.devices
        let arrangement = devices.arrangement
        let sections = arrangement.available
        let filtering = !devices.filterText.trimmingCharacters(in: .whitespaces).isEmpty
        List(selection: $devices.selection) {
            if devices.groupFilter.includes(.devices),
               !filtering || sections.contains(where: { $0.group == .devices }) {
                Section(DeviceGroup.devices.title, isExpanded: expansion(DeviceGroup.devices.sectionKey)) {
                    if let physical = sections.first(where: { $0.group == .devices }) {
                        ForEach(physical.devices) { device in
                            DeviceRow(device: device).tag(device.id)
                        }
                    } else {
                        NoDevicesRow().tag(DeviceID.noDevicesRow)
                    }
                }
            }
            ForEach(sections.filter { $0.group != .devices }) { section in
                Section(section.group.title, isExpanded: expansion(section.group.sectionKey)) {
                    let limited = section.group == .simulators && !filtering && !showsAllSimulators
                        && section.devices.count > Self.simulatorLimit
                    let shown = limited ? Array(section.devices.prefix(Self.simulatorLimit)) : section.devices
                    ForEach(shown) { device in
                        DeviceRow(device: device).tag(device.id)
                    }
                    if limited {
                        Button("Show \(section.devices.count - Self.simulatorLimit) More") { showsAllSimulators = true }
                            .buttonStyle(.borderless)
                            .font(.caption)
                            .foregroundStyle(.theme.secondaryText)
                            .selectionDisabled()
                    }
                }
            }
            if !arrangement.unavailable.isEmpty {
                Section("Unavailable", isExpanded: expansion(SidebarArrangement.unavailableKey)) {
                    ForEach(arrangement.unavailable) { device in
                        DeviceRow(device: device).tag(device.id)
                    }
                }
            }
            if !devices.devices.isEmpty && !filtering {
                ForEach(devices.unavailableBackends) { backend in
                    BackendUnavailableRow(backend: backend)
                }
            }
        }
        .listStyle(.sidebar)
        .themedSidebar()
        .contextMenu(forSelectionType: DeviceID.self) { ids in
            if let id = ids.first, let device = devices.device(id) {
                contextMenu(for: device)
            }
        } primaryAction: { ids in
            // Double-click: a running device gets its own window, a stopped one starts.
            guard let id = ids.first, let device = devices.device(id) else { return }
            if device.isBooted {
                model.openDeviceWindow(id, openWindow)
            } else if device.state == .shutdown {
                devices.boot(id)
            }
        }
        .overlay {
            if !devices.hasLoaded {
                ProgressView()
            } else if filtering && sections.isEmpty && arrangement.unavailable.isEmpty {
                ContentUnavailableView.search(text: devices.filterText)
            }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            FilterField(text: $devices.filterText, isFocused: $isFilterFocused) {
                SidebarOptionsMenu()
            }
        }
        .toolbar {
            ToolbarItem {
                AddDeviceMenu(isCreating: $isCreating)
            }
        }
        .onChange(of: model.filterFocusRequest) { isFilterFocused = true }
        // Rename… and New Simulator in the menu bar.
        .onChange(of: devices.renameRequest) {
            guard let id = devices.renameRequest else { return }
            devices.renameRequest = nil
            if let device = devices.device(id), devices.canManage(device) {
                newName = device.name
                renaming = device
            }
        }
        .onChange(of: devices.createRequest) {
            guard let platform = devices.createRequest else { return }
            devices.createRequest = nil
            creatingPlatform = platform
            isCreating = true
        }
        .sheet(isPresented: $isCreating, onDismiss: { creatingPlatform = nil }) {
            CreateSimulatorSheet(catalogs: devices.catalogs, platform: creatingPlatform)
        }
        .alert("Rename Device", isPresented: isPresented($renaming), presenting: renaming) { device in
            TextField("Name", text: $newName)
            Button("Rename") { devices.rename(device.id, to: newName) }
                .disabled(newName.trimmingCharacters(in: .whitespaces).isEmpty)
            Button("Cancel", role: .cancel) {}
        } message: { device in
            Text("Enter a new name for “\(device.name)”.")
        }
        .confirmationDialog(
            "Delete “\(deleting?.name ?? "")”?", isPresented: isPresented($deleting), presenting: deleting
        ) { device in
            Button("Delete", role: .destructive) { devices.delete(device.id) }
        } message: { _ in
            Text("The simulator and all of its apps and data will be deleted. This can’t be undone.")
        }
        .confirmationDialog(
            "Shut Down “\(shuttingDown?.name ?? "")”?", isPresented: isPresented($shuttingDown), presenting: shuttingDown
        ) { device in
            Button("Shut Down") { devices.shutdown(device.id) }
        } message: { _ in
            Text("Apps running on it, and any agent using it, will stop.")
        }
    }

    @ViewBuilder
    private func contextMenu(for device: DeviceDescriptor) -> some View {
        let devices = model.devices
        let mirror = model.existingMirror(for: device.id)
        let busy = devices.isTransitioning(device.id)
        Button("Open in New Window") { model.openDeviceWindow(device.id, openWindow) }
            .disabled(!device.isBooted)
        Button("Reconnect") { mirror?.reconnect() }
            .disabled(mirror == nil)
        Button("Stop Mirroring") { mirror?.stopMirroring() }
            .disabled(mirror == nil || mirror?.phase == .stopped)
        Divider()
        Button("Copy UDID") {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(device.id.rawValue, forType: .string)
        }
        if devices.canManage(device) {
            Divider()
            Button("Rename…") {
                newName = device.name
                renaming = device
            }
            .disabled(busy)
            Button("Delete…", role: .destructive) { deleting = device }
                .disabled(busy)
        }
        if device.kind != .physical {
            Divider()
            if device.isBooted {
                Button("Shut Down…") { shuttingDown = device }
                    .disabled(busy)
            } else {
                Button("Start") { devices.boot(device.id) }
                    .disabled(device.state != .shutdown || busy)
            }
        }
    }

    /// A section's disclosure, remembered between launches.
    private func expansion(_ key: String) -> Binding<Bool> {
        let devices = model.devices
        return Binding(
            get: { !devices.collapsedSections.contains(key) },
            set: { expanded in
                if expanded { devices.collapsedSections.remove(key) } else { devices.collapsedSections.insert(key) }
            }
        )
    }

    private func isPresented(_ item: Binding<DeviceDescriptor?>) -> Binding<Bool> {
        Binding(get: { item.wrappedValue != nil }, set: { if !$0 { item.wrappedValue = nil } })
    }
}

/// The "+" in the title bar: start a simulator you have, or create one.
struct AddDeviceMenu: View {
    @Binding var isCreating: Bool
    @Environment(AppModel.self) private var model

    var body: some View {
        let stopped = model.devices.devices.filter { $0.kind != .physical && $0.state == .shutdown }
        Menu {
            Button("New Simulator…") { isCreating = true }
                .disabled(!model.devices.canCreateDevices)
            if !stopped.isEmpty {
                Section("Start a Simulator") {
                    ForEach(stopped) { device in
                        Button(device.name) {
                            model.devices.selection = device.id
                            model.devices.boot(device.id)
                        }
                    }
                }
            }
        } label: {
            Label("Add Simulator", systemImage: "plus")
        }
        .menuIndicator(.hidden)
        .help("Add Simulator")
    }
}

/// The rounded filter field at the bottom of the sidebar.
/// Sort By and Show, beside the filter field.
struct SidebarOptionsMenu: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var devices = model.devices
        Menu {
            Picker("Sort By", selection: $devices.sortOrder) {
                ForEach(DeviceSortOrder.allCases) { Text($0.title).tag($0) }
            }
            .pickerStyle(.inline)
            Picker("Show", selection: $devices.groupFilter) {
                ForEach(DeviceGroupFilter.allCases) { Text($0.title).tag($0) }
            }
            .pickerStyle(.inline)
        } label: {
            Image(systemName: devices.groupFilter == .all ? "arrow.up.arrow.down" : "arrow.up.arrow.down.circle.fill")
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .fixedSize()
        .foregroundStyle(.theme.secondaryText)
        .help("Sort and Show")
        .accessibilityLabel("Sort and Show")
    }
}

struct FilterField<Accessory: View>: View {
    @Binding var text: String
    var isFocused: FocusState<Bool>.Binding
    @ViewBuilder var accessory: () -> Accessory

    var body: some View {
        VStack(spacing: 0) {
            Divider()
            HStack(spacing: 6) {
                Image(systemName: "line.3.horizontal.decrease")
                    .foregroundStyle(.theme.secondaryText)
                    .font(.system(size: 12, weight: .medium))
                TextField("Filter (⌘F)", text: $text)
                    .textFieldStyle(.plain)
                    .focused(isFocused)
                    .onExitCommand { text = ""; isFocused.wrappedValue = false }
                if !text.isEmpty {
                    Button {
                        text = ""
                    } label: {
                        Image(systemName: "xmark.circle.fill")
                    }
                    .buttonStyle(.borderless)
                    .foregroundStyle(.theme.secondaryText)
                    .accessibilityLabel("Clear Filter")
                }
                accessory()
            }
            .padding(.horizontal, 10)
            .frame(height: 28)
            .background(.theme.controlFill, in: .capsule)
            .padding(.horizontal, 10)
            .padding(.vertical, 10)
        }
    }
}

/// A 36-point rounded tile with a device glyph.
struct DeviceTile: View {
    let systemImage: String
    var isActive = false
    var status: DeviceStatus?

    var body: some View {
        RoundedRectangle(cornerRadius: 9, style: .continuous)
            .fill(.theme.controlFill)
            .frame(width: 36, height: 36)
            .overlay {
                Image(systemName: systemImage)
                    .font(.system(size: 17, weight: .light))
                    .foregroundStyle(isActive ? AnyShapeStyle(.theme.accent) : AnyShapeStyle(.theme.secondaryText))
            }
            .overlay(alignment: .bottomLeading) {
                if let status {
                    StatusDot(status: status)
                        .offset(x: -2, y: 2)
                }
            }
    }
}

struct DeviceRow: View {
    let device: DeviceDescriptor
    @Environment(AppModel.self) private var model

    var body: some View {
        let status = model.status(of: device)
        let isAgentActive = model.activity.activeDevices.contains(device.id)
        HStack(spacing: 10) {
            // Shut-down devices have no dot; every other state shows one.
            DeviceTile(
                systemImage: device.platform.symbolName,
                isActive: device.isBooted,
                status: status == .idle && !device.isBooted ? nil : status
            )
            VStack(alignment: .leading, spacing: 1) {
                HStack(spacing: 4) {
                    Text(device.name)
                        .lineLimit(1)
                    if isAgentActive {
                        Image(systemName: "sparkles")
                            .font(.caption)
                            .foregroundStyle(.pink)
                            .symbolEffect(.pulse)
                            .help("An agent is using this device")
                            .accessibilityLabel("Agent active")
                    }
                }
                Text(device.kind == .physical ? device.modelName : DeviceGroup(kind: device.kind).singularTitle)
                    .font(.caption)
                    .foregroundStyle(.theme.secondaryText)
                    .lineLimit(1)
            }
            Spacer(minLength: 4)
            VStack(alignment: .trailing, spacing: 2) {
                Text(device.osVersion)
                    .font(.caption2)
                    .foregroundStyle(.theme.secondaryText)
                    .monospacedDigit()
                if device.kind == .physical, let connection = device.connection {
                    Image(systemName: connection == .usb ? "cable.connector" : "wifi")
                        .font(.system(size: 9))
                        .foregroundStyle(.theme.secondaryText)
                        .help(device.connectionName)
                }
            }
        }
        .padding(.vertical, 3)
        .animation(.easeInOut(duration: 0.2), value: isAgentActive)
        .accessibilityElement(children: .combine)
        .accessibilityValue(status.title)
    }
}

/// Holds the Devices section's place when no physical device is connected.
struct NoDevicesRow: View {
    var body: some View {
        HStack(spacing: 10) {
            DeviceTile(systemImage: "cable.connector")
            VStack(alignment: .leading, spacing: 1) {
                Text("No devices")
                Text("Connect an iPhone or iPad")
                    .font(.caption)
                    .foregroundStyle(.theme.secondaryText)
            }
        }
        .padding(.vertical, 3)
    }
}

struct StatusDot: View {
    let status: DeviceStatus

    var body: some View {
        Circle()
            .fill(status.color)
            .overlay(Circle().strokeBorder(.background, lineWidth: 1.5))
            .frame(width: 10, height: 10)
            .phaseAnimator([1.0, 0.35], trigger: status == .connecting) { dot, opacity in
                dot.opacity(status == .connecting ? opacity : 1)
            } animation: { _ in .easeInOut(duration: 0.6) }
            .help(status.title)
            .accessibilityLabel(status.title)
    }
}

struct BackendUnavailableRow: View {
    let backend: BackendStatus

    var body: some View {
        if case .unavailable(let reason, let recovery) = backend.availability {
            VStack(alignment: .leading, spacing: 2) {
                Label("\(backend.name) unavailable", systemImage: "exclamationmark.triangle")
                    .font(.caption.weight(.semibold))
                Text(recovery.map { "\(reason) \($0)" } ?? reason)
                    .font(.caption)
                    .foregroundStyle(.theme.secondaryText)
            }
            .padding(.vertical, 4)
            .selectionDisabled()
        }
    }
}

struct EmptyDevicesView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let problems = model.devices.unavailableBackends
        ContentUnavailableView {
            Label(problems.isEmpty ? "No Devices" : "Devices Unavailable", systemImage: "iphone.slash")
        } description: {
            if problems.isEmpty {
                Text("Create a simulator with the + button, or connect a device.")
            } else {
                VStack(spacing: 8) {
                    ForEach(problems) { backend in
                        if case .unavailable(let reason, let recovery) = backend.availability {
                            Text(reason)
                            if let recovery { Text(recovery).font(.callout) }
                        }
                    }
                }
            }
        } actions: {
            Button("Try Again") { Task { await model.devices.reload() } }
        }
    }
}
