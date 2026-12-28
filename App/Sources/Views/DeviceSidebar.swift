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
    @State private var unpairing: DeviceDescriptor?
    @State private var wiping: DeviceDescriptor?
    @State private var isCreating = false
    @State private var creatingPlatform: DevicePlatform?
    @State private var showsAllSimulators = false
    @FocusState private var isFilterFocused: Bool

    private var deviceList: some View {
        @Bindable var devices = model.devices
        let arrangement = devices.arrangement
        let sections = arrangement.available
        let filtering = !devices.filterText.trimmingCharacters(in: .whitespaces).isEmpty
        return List(selection: $devices.selection) {
            if devices.groupFilter.includes(.devices),
               !filtering || sections.contains(where: { $0.group == .devices }) {
                Section(DeviceGroup.devices.title, isExpanded: expansion(DeviceGroup.devices.sectionKey)) {
                    if let physical = sections.first(where: { $0.group == .devices }) {
                        ForEach(physical.devices) { device in
                            DeviceRow(device: device).tag(device.id).draggableToDeviceCanvas(device)
                            .themedSelection(devices.selection == device.id)
                        }
                    } else {
                        NoDevicesRow().tag(DeviceID.noDevicesRow)
                            .themedSelection(devices.selection == DeviceID.noDevicesRow)
                    }
                }
            }
            ForEach(sections.filter { $0.group != .devices }) { section in
                Section(section.group.title, isExpanded: expansion(section.group.sectionKey)) {
                    let limited = section.group == .simulators && !filtering && !showsAllSimulators
                        && section.devices.count > Self.simulatorLimit
                    let shown = limited ? Array(section.devices.prefix(Self.simulatorLimit)) : section.devices
                    ForEach(shown) { device in
                        DeviceRow(device: device).tag(device.id).draggableToDeviceCanvas(device)
                            .themedSelection(devices.selection == device.id)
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
                        DeviceRow(device: device).tag(device.id).draggableToDeviceCanvas(device)
                            .themedSelection(devices.selection == device.id)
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
        .contextMenu(forSelectionType: DeviceID.self) { ids in
            if let id = ids.first, let device = devices.device(id) {
                DeviceContextMenu(
                    device: device, renaming: $renaming, newName: $newName, deleting: $deleting,
                    shuttingDown: $shuttingDown, unpairing: $unpairing, wiping: $wiping)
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
    }

    private var sidebar: some View {
        @Bindable var devices = model.devices
        return VStack(spacing: 0) {
            deviceList
            FilterField(text: $devices.filterText, isFocused: $isFilterFocused) {
                SidebarOptionsMenu()
            }
        }
        .themedSidebar()
        .toolbar {
            if Tether.identity.isNightly {
                ToolbarItem {
                    HStack(spacing: 4) {
                        Image(systemName: "moon.fill")
                            .foregroundStyle(.indigo)
                        Text("Nightly")
                            .foregroundStyle(.secondary)
                    }
                    .font(.caption.weight(.medium))
                    .fixedSize()
                    .padding(.trailing, 9)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(Tether.identity.displayName)
                }
                .sharedBackgroundVisibility(.hidden)
            }
            ToolbarItem {
                AddDeviceMenu(isCreating: $isCreating, creatingPlatform: $creatingPlatform)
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
        .sheet(item: $devices.emulatorSheetRequest) { request in
            if let device = devices.device(request.device) {
                switch request.sheet {
                case .edit: EditEmulatorSheet(device: device)
                case .duplicate: DuplicateDeviceSheet(device: device, existing: devices.devices)
                case .menu: DemoContextMenuPicture(device: device)
                }
            }
        }
    }

    var body: some View {
        let devices = model.devices
        sidebar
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
            } message: { device in
                Text(device.kind == .emulator
                    ? "The Android emulator and all of its apps and data will be deleted. This can’t be undone."
                    : "The simulator and all of its apps and data will be deleted. This can’t be undone.")
            }
            .confirmationDialog(
                WipeDataPrompt.title(for: wiping?.name ?? "", simulator: wiping?.kind == .simulator),
                isPresented: isPresented($wiping), presenting: wiping
            ) { device in
                Button(device.kind == .simulator ? "Erase" : WipeDataPrompt.buttonTitle, role: .destructive) {
                    devices.wipeData(device.id)
                }
            } message: { device in
                Text(WipeDataPrompt.message(for: device.name, simulator: device.kind == .simulator))
            }
            .confirmationDialog(
                UnpairPrompt.title(for: unpairing?.name ?? ""), isPresented: isPresented($unpairing), presenting: unpairing
            ) { device in
                Button(UnpairPrompt.buttonTitle, role: .destructive) { model.unpair(device.id) }
            } message: { device in
                Text(UnpairPrompt.message(for: device.name))
            }
            .confirmationDialog(
                "Shut Down “\(shuttingDown?.name ?? "")”?", isPresented: isPresented($shuttingDown), presenting: shuttingDown
            ) { device in
                Button("Shut Down") { devices.shutdown(device.id) }
            } message: { _ in
                Text("Apps running on it, and any agent using it, will stop.")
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

/// A device's context menu in the sidebar. The confirmations it opens belong to the sidebar,
/// which it reaches through the bindings.
struct DeviceContextMenu: View {
    let device: DeviceDescriptor
    @Binding var renaming: DeviceDescriptor?
    @Binding var newName: String
    @Binding var deleting: DeviceDescriptor?
    @Binding var shuttingDown: DeviceDescriptor?
    @Binding var unpairing: DeviceDescriptor?
    @Binding var wiping: DeviceDescriptor?
    @Environment(AppModel.self) private var model
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        let devices = model.devices
        let mirror = model.existingMirror(for: device.id)
        let busy = devices.isTransitioning(device.id)
        Button("Open in New Window") { model.openDeviceWindow(device.id, openWindow) }
            .disabled(!device.isBooted)
        DeviceCanvasMembershipButton(canvas: model.deviceCanvas, device: device)
        Button("Reconnect") { mirror?.reconnect() }
            .disabled(mirror == nil)
        Button("Stop Mirroring") { mirror?.stopMirroring() }
            .disabled(mirror == nil || mirror?.phase == .stopped)
        if model.offersControlSetup(for: device) {
            Button(model.control(of: device) == .setUp ? "Control Settings…" : "Set Up Control…") {
                model.setUpControl(of: device)
            }
        }
        Divider()
        Button("Copy \(DeviceInfoText.identifierLabel(for: device))") {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(device.id.rawValue, forType: .string)
        }
        if devices.offersShowInFinder(device) {
            Button("Show in Finder") { devices.showInFinder(device.id) }
        }
        if device.canBePaired {
            Divider()
            Button("Pair") { devices.pair(device.id) }
                .disabled(busy)
        }
        if devices.canUnpair(device) {
            Divider()
            // This Mac stops trusting it; the dialog says what that means.
            Button("Unpair…", role: .destructive) { unpairing = device }
                .disabled(busy)
        }
        if devices.canManage(device) {
            Divider()
            Button("Rename…") {
                newName = device.name
                renaming = device
            }
            .disabled(busy)
            if devices.isManagedEmulator(device) {
                Button("Edit…") { devices.emulatorSheetRequest = EmulatorSheetRequest(sheet: .edit, device: device.id) }
                    .disabled(device.state != .shutdown || busy)
            }
            if devices.isManagedEmulator(device) || device.kind == .simulator {
                Button("Duplicate…") {
                    devices.emulatorSheetRequest = EmulatorSheetRequest(sheet: .duplicate, device: device.id)
                }
                .disabled(device.state != .shutdown || busy)
                // Erases its apps and data; only while it is stopped, and the dialog asks first.
                Button(device.kind == .simulator ? "Erase All Content and Settings…" : "Wipe Data…", role: .destructive) {
                    wiping = device
                }
                .disabled(device.state != .shutdown || busy)
            }
            Button("Delete…", role: .destructive) { deleting = device }
                .disabled(busy)
        }
        if devices.canHide(device) {
            if !devices.canManage(device) && !devices.canUnpair(device) { Divider() }
            // Hides it here only; Settings ▸ Simulators lists it to restore.
            Button("Remove from List") { devices.hide(device.id) }
        }
        if device.kind != .physical {
            Divider()
            if device.isBooted {
                Button("Shut Down…") { shuttingDown = device }
                    .disabled(busy)
            } else {
                Button("Start") { devices.boot(device.id) }
                    .disabled(device.state != .shutdown || busy)
                if devices.isManagedEmulator(device) {
                    // Boots Android from the start instead of resuming its saved state.
                    Button("Cold Boot") { devices.coldBoot(device.id) }
                        .disabled(device.state != .shutdown || busy)
                }
            }
        }
    }
}

/// The confirmation names the device and says what is lost and what stays.
enum WipeDataPrompt {
    static let buttonTitle = "Wipe Data"

    static func title(for name: String, simulator: Bool = false) -> String {
        simulator ? "Erase all content and settings on “\(name)”?" : "Wipe the data of “\(name)”?"
    }

    static func message(for name: String, simulator: Bool = false) -> String {
        if simulator {
            return "All installed apps and data on “\(name)” will be erased and its settings reset. The simulator stays in the list. This can’t be undone."
        }
        return "Every app and all the data on “\(name)” will be erased, and it will start as new on its next boot. "
            + "The emulator and its settings stay. This can’t be undone."
    }
}

/// The "+" in the title bar: start a simulator or Android emulator you have, or create one.
struct AddDeviceMenu: View {
    @Binding var isCreating: Bool
    @Binding var creatingPlatform: DevicePlatform?
    @Environment(AppModel.self) private var model

    var body: some View {
        let platforms = CreateSimulatorForm.platforms(in: model.devices.catalogs)
        let hasApple = platforms.contains { $0 != .android }
        let hasAndroid = platforms.contains(.android)
        let stoppedSimulators = model.devices.listedDevices.filter { $0.kind == .simulator && $0.state == .shutdown }
        let stoppedEmulators = model.devices.listedDevices.filter { $0.kind == .emulator && $0.state == .shutdown }
        let label = hasAndroid ? "Add Virtual Device" : "Add Simulator"

        Menu {
            if hasApple || !hasAndroid {
                Button("New Simulator…") {
                    creatingPlatform = platforms.first { $0 != .android }
                    isCreating = true
                }
                .disabled(!model.devices.canCreateDevices)
            }
            if hasAndroid {
                Button("New Android Emulator…") {
                    creatingPlatform = .android
                    isCreating = true
                }
                .disabled(!model.devices.canCreateDevices)
            }
            if !stoppedSimulators.isEmpty {
                Section("Start a Simulator") {
                    ForEach(stoppedSimulators) { device in
                        Button(device.name) {
                            model.devices.selection = device.id
                            model.devices.boot(device.id)
                        }
                    }
                }
            }
            if !stoppedEmulators.isEmpty {
                Section("Start an Emulator") {
                    ForEach(stoppedEmulators) { device in
                        Button(device.name) {
                            model.devices.selection = device.id
                            model.devices.boot(device.id)
                        }
                    }
                }
            }
        } label: {
            Label(label, systemImage: "plus")
        }
        .menuIndicator(.hidden)
        .help(label)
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

/// A round tile with a device glyph, as Xcode's Device Hub draws its device list: a running
/// phone or tablet has a lit screen inside a dark bezel, a stopped one is a dim outline. On a
/// selected row the tile turns light, so the glyph stays clear on the selection.
struct DeviceTile: View {
    static let size: CGFloat = 36

    let systemImage: String
    var isActive = false
    var status: DeviceStatus?
    /// The device's shape, for the kinds drawn here instead of with a symbol.
    var family: DeviceShape.Family?
    @Environment(\.backgroundProminence) private var prominence

    var body: some View {
        Circle()
            .fill(prominence == .increased ? AnyShapeStyle(.white.opacity(0.75)) : AnyShapeStyle(.theme.pressedFill))
            .frame(width: Self.size, height: Self.size)
            .overlay {
                DeviceGlyph(systemImage: systemImage, isActive: isActive, family: family)
            }
            // The dot's centre sits on the tile's edge.
            .overlay(alignment: .bottomLeading) {
                if let status {
                    StatusDot(status: status)
                }
            }
    }
}

/// The glyph on a `DeviceTile`. Phones and tablets are drawn here, in the proportions Device Hub
/// gives them: their symbols have no lit-screen variant. Every other device uses its symbol.
private struct DeviceGlyph: View {
    let systemImage: String
    let isActive: Bool
    let family: DeviceShape.Family?
    @Environment(\.backgroundProminence) private var prominence

    /// The dim outline of a stopped device. On a selected row the tile is light, where the
    /// theme's tertiary text would vanish, so the outline turns dark there.
    private var dimLine: AnyShapeStyle {
        prominence == .increased ? AnyShapeStyle(Color.black.opacity(0.5)) : AnyShapeStyle(.theme.tertiaryText)
    }

    enum Drawn {
        /// An all-screen phone: a pill at the top for the sensors, the Home indicator below.
        case phone
        /// A phone with bezels above and below the screen, a speaker slot and a Home button.
        case phoneWithHomeButton
        case tablet
        /// A folding phone, closed: the hinge's square corners on the left, the rounded outer
        /// edge on the right, and the camera at the top right.
        case foldable

        init?(systemImage: String, family: DeviceShape.Family?) {
            switch (systemImage, family) {
            case (_, .foldableCover?), (_, .foldableInner?),
                 (_, .androidFoldableCover?), (_, .androidFoldableInner?),
                 (_, .androidFlipCover?), (_, .androidFlipInner?):
                self = .foldable
            case (_, .androidTablet?):
                self = .tablet
            case (_, .phoneWithHomeButton?): self = .phoneWithHomeButton
            case ("iphone", _), ("smartphone", _): self = .phone
            case ("ipad", _): self = .tablet
            default: return nil
            }
        }

        var size: CGSize {
            switch self {
            case .phone: CGSize(width: 12, height: 22)
            case .phoneWithHomeButton: CGSize(width: 12.5, height: 22)
            case .tablet, .foldable: CGSize(width: 16, height: 22)
            }
        }

        var outline: UnevenRoundedRectangle {
            switch self {
            case .phone: Self.rounded(3.25, 3.25)
            case .phoneWithHomeButton: Self.rounded(2.5, 2.5)
            case .tablet: Self.rounded(2.75, 2.75)
            case .foldable: Self.rounded(1.25, 4.75)
            }
        }

        private static func rounded(_ left: CGFloat, _ right: CGFloat) -> UnevenRoundedRectangle {
            UnevenRoundedRectangle(
                topLeadingRadius: left, bottomLeadingRadius: left, bottomTrailingRadius: right, topTrailingRadius: right,
                style: .continuous)
        }
    }

    var body: some View {
        if let drawn = Drawn(systemImage: systemImage, family: family) {
            let outline = drawn.outline
            // The bezel and the marks on the screen: near black around a lit screen, dim otherwise.
            let line = isActive ? AnyShapeStyle(Color.black.opacity(0.85)) : dimLine
            outline
                // A lit screen takes the accent; a dark one is a shade lighter than the tile.
                .fill(isActive ? AnyShapeStyle(.theme.accent)
                      : prominence == .increased ? AnyShapeStyle(Color.black.opacity(0.08)) : AnyShapeStyle(.theme.tertiaryText.opacity(0.16)))
                // The screen's light: brighter towards the bottom, as on Device Hub's glyphs.
                .overlay {
                    if isActive {
                        outline.fill(LinearGradient(colors: [.white.opacity(0), .white.opacity(0.35)], startPoint: .top, endPoint: .bottom))
                    }
                }
                .overlay {
                    if drawn == .phoneWithHomeButton {
                        HomeButtonPhoneBezel().fill(line, style: FillStyle(eoFill: true))
                    } else {
                        outline.strokeBorder(line, lineWidth: isActive ? 1.25 : 1)
                    }
                }
                .overlay(alignment: .top) {
                    if drawn == .phone {
                        Capsule().fill(line).frame(width: 3.5, height: 1.25).padding(.top, 2.25)
                    }
                }
                .overlay(alignment: .topTrailing) {
                    if drawn == .foldable {
                        Circle().fill(line).frame(width: 2.25, height: 2.25).padding(3)
                    }
                }
                .overlay(alignment: .bottom) {
                    if drawn != .phoneWithHomeButton {
                        Capsule().fill(line)
                            .frame(width: drawn == .tablet ? 6 : 5, height: isActive ? 1.25 : 1)
                            .padding(.bottom, 2.25)
                    }
                }
                .frame(width: drawn.size.width, height: drawn.size.height)
                // A device does not mirror itself in a right-to-left list.
                .environment(\.layoutDirection, .leftToRight)
        } else {
            Image(systemName: systemImage)
                .symbolVariant(isActive ? .fill : .none)
                .font(.system(size: 17))
                .foregroundStyle(isActive ? AnyShapeStyle(.theme.accent) : dimLine)
        }
    }
}

/// The solid parts of a Home-button phone: the body with the screen, the speaker slot and the
/// Home button cut out. Fill it with the even-odd rule.
private struct HomeButtonPhoneBezel: Shape {
    func path(in rect: CGRect) -> Path {
        let side: CGFloat = 1, bezel: CGFloat = 3.25
        var path = Path(roundedRect: rect, cornerRadius: 2.5, style: .continuous)
        path.addRect(rect.insetBy(dx: side, dy: bezel))
        let slot = CGSize(width: 3, height: 0.75)
        path.addRoundedRect(
            in: CGRect(x: rect.midX - slot.width / 2, y: rect.minY + (bezel - slot.height) / 2, width: slot.width, height: slot.height),
            cornerSize: CGSize(width: slot.height / 2, height: slot.height / 2))
        let button: CGFloat = 1.75
        path.addEllipse(in: CGRect(
            x: rect.midX - button / 2, y: rect.maxY - (bezel + button) / 2, width: button, height: button))
        return path
    }
}

struct DeviceRow: View {
    let device: DeviceDescriptor
    @Environment(AppModel.self) private var model
    @Environment(\.backgroundProminence) private var prominence
    @Environment(\.isThemedSelection) private var isThemedSelection
    @Environment(\.theme) private var theme

    /// The theme's secondary text, moved toward the primary text on a themed selection and the
    /// system's on AppKit's, so it stays legible on either.
    private var secondary: AnyShapeStyle {
        if isThemedSelection { return AnyShapeStyle(theme.secondaryTextOnSelection) }
        return prominence == .increased ? AnyShapeStyle(.secondary) : AnyShapeStyle(.theme.secondaryText)
    }

    var body: some View {
        let status = model.status(of: device)
        let isAgentActive = model.activity.activeDevices.contains(device.id)
        // A request for a device no window shows; one on screen has its banner.
        let handoff = model.handoffs.badge(for: device.id, isShown: model.existingMirror(for: device.id)?.isShown == true)
        HStack(spacing: 10) {
            // The glyph says whether the device is running. The dot is for what the glyph cannot
            // say: mirrored live, connecting, or in need of attention.
            DeviceTile(
                systemImage: device.platform.symbolName,
                isActive: device.isBooted,
                status: status == .idle ? nil : status,
                family: DeviceShapeCatalog.listFamily(for: device)
            )
            VStack(alignment: .leading, spacing: 1) {
                HStack(spacing: 4) {
                    Text(device.name)
                        .fontWeight(.medium)
                        .lineLimit(1)
                    if isAgentActive {
                        Image(systemName: "sparkles")
                            .font(.caption)
                            .foregroundStyle(.pink)
                            .pulsingSymbol()
                            .help("An agent is using this device")
                            .accessibilityLabel("Agent active")
                    }
                    if let handoff {
                        HandoffBadge(item: handoff)
                    }
                }
                Text(device.sidebarSubtitle)
                    .font(.subheadline)
                    .foregroundStyle(secondary)
                    .lineLimit(1)
            }
            Spacer(minLength: 4)
            VStack(alignment: .trailing, spacing: 2) {
                Text(device.osVersion)
                    .font(.subheadline)
                    .foregroundStyle(secondary)
                    .monospacedDigit()
                if device.kind == .physical, let connection = device.connection {
                    Image(systemName: connection == .usb ? "cable.connector" : "wifi")
                        .font(.system(size: 9))
                        .foregroundStyle(secondary)
                        .help(device.connectionName)
                }
            }
        }
        .padding(.vertical, 5)
        .motion(.easeInOut(duration: 0.2), value: isAgentActive)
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
                    .fontWeight(.medium)
                // On two lines when the sidebar is too narrow for one, instead of cut short.
                Text("Connect an iPhone, iPad or Android")
                    .font(.subheadline)
                    .foregroundStyle(.theme.secondaryText)
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.vertical, 5)
    }
}

struct StatusDot: View {
    let status: DeviceStatus
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        Circle()
            .fill(status.color)
            .overlay(Circle().strokeBorder(.background, lineWidth: 1.5))
            .frame(width: 10, height: 10)
            .phaseAnimator(reduceMotion ? [1.0] : [1.0, 0.35], trigger: status == .connecting) { dot, opacity in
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
                Text("Create a simulator or Android emulator with the + button, or connect a device.")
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

extension View {
    /// Lets a sidebar row be dragged onto the device canvas, which adds the device where it is
    /// dropped. The drag carries the device's identifier as plain text.
    ///
    /// The list itself starts the drag, from anywhere on the row, rather than a drag gesture on
    /// the row's content, which was hard to start.
    func draggableToDeviceCanvas(_ device: DeviceDescriptor) -> some View {
        itemProvider { NSItemProvider(object: device.id.rawValue as NSString) }
    }
}
