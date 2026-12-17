import SwiftUI
import TetherCore
import UniformTypeIdentifiers

/// The Device Settings tab: appearance and accessibility, simulated location, and sound.
///
/// Give it a model you keep for the session (`init(model:)`), or let it make one (`init(session:)`);
/// with the second form, put `.id(session.device.id)` on the view.
public struct DeviceSettingsTab: View {
    @State private var model: DeviceSettingsModel

    public init(model: DeviceSettingsModel) {
        _model = State(initialValue: model)
    }

    public init(session: any DeviceSession, audioDevices: any AudioDeviceProvider = CoreAudioDeviceProvider()) {
        self.init(model: DeviceSettingsModel(session: session, audioDevices: audioDevices))
    }

    public var body: some View {
        if model.isSupported {
            DeviceSettingsContent(model: model)
        } else {
            UnsupportedView(
                title: "Settings Unavailable",
                systemImage: "slider.horizontal.3",
                message: "Tether can’t change the settings or location of \(model.session.device.kindPhrase)."
            )
        }
    }
}

extension ColorFilter {
    public var title: String {
        switch self {
        case .none: "None"
        case .grayscale: "Grayscale"
        case .protanopia: "Red/Green (Protanopia)"
        case .deuteranopia: "Green/Red (Deuteranopia)"
        case .tritanopia: "Blue/Yellow (Tritanopia)"
        }
    }
}

private struct DeviceSettingsContent: View {
    @Bindable var model: DeviceSettingsModel
    /// Slider positions while they are being dragged; the device's value shows otherwise.
    @State private var dragged: [DeviceSettingsModel.SettingField: Double] = [:]
    @State private var editingSliders: Set<DeviceSettingsModel.SettingField> = []
    @State private var isEditingCustomLocation = false
    @State private var isEditingRoute = false
    @State private var isChoosingGPX = false
    @State private var isEditingNetworkSpeed = false
    @State private var isEditingNetworkLatency = false

    private static let gpxType = Files.type(forExtension: "gpx", conformingTo: .xml)

    var body: some View {
        Group {
            if !model.hasLoaded && model.state == nil && model.supportsSettings {
                ProgressView()
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if model.hasLoaded && !model.hasAvailableControls {
                VStack(spacing: 0) {
                    if let message = model.errorMessage {
                        ErrorBanner(message: message) { model.errorMessage = nil }
                    }
                    UnsupportedView(
                        title: "No Settings Available",
                        systemImage: "slider.horizontal.3",
                        message: "No device settings can be changed on \(model.session.device.name)."
                    )
                }
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) {
                        if let message = model.errorMessage {
                            ErrorBanner(message: message) { model.errorMessage = nil }
                                .padding(.horizontal, -10)
                                .padding(.vertical, -6)
                        }
                        if !model.availableDisplayFields.isEmpty {
                            InspectorCard { displayRows }
                        }
                        if model.showsLocationCard || model.session.supportsUtilities {
                            InspectorCard {
                                if model.showsLocationCard { locationRow }
                                if model.session.supportsUtilities {
                                    if model.showsLocationCard { RowDivider() }
                                    TimeZoneRow(session: model.session)
                                }
                            }
                        }
                        if !model.availableSoundFields.isEmpty {
                            InspectorCard { soundRows }
                        }
                        if !model.availableConnectionFields.isEmpty {
                            VStack(alignment: .leading, spacing: 6) {
                                InspectorCard {
                                    toggleRow(model.title(for: .airplaneMode), systemImage: "airplane", keyPath: \.airplaneMode,
                                              field: .airplaneMode, apply: DeviceSetting.airplaneMode)
                                }
                                footnote(model.state?.wifiOnInAirplaneMode == true
                                    ? "Wi-Fi is on, so the device is still on the network."
                                    : "Takes the device off the network, and stays on through a restart.")
                            }
                        }
                        if let simulator = model.session.simulatorUtilities {
                            if !simulator.biometricSensors.isEmpty {
                                BiometricsCard(session: model.session, sensors: simulator.biometricSensors)
                            }
                            SimulatorLibraryCard(session: model.session)
                        }
                        if model.showsSplitView {
                            SplitViewCard(session: model.session)
                        }
                        if !model.availableBatteryFields.isEmpty {
                            InspectorCard("Battery") { batteryRows }
                        }
                        if model.session.androidUtilities != nil {
                            ConnectivityCard(session: model.session)
                        }
                        if !model.availableNetworkLinkFields.isEmpty {
                            VStack(alignment: .leading, spacing: 6) {
                                InspectorCard("Emulated Network") { networkLinkRows }
                                footnote("Slows all of the emulator’s traffic. The Network tab’s conditions slow only the requests it captures.")
                            }
                        }
                        if !model.availableCellularFields.isEmpty {
                            VStack(alignment: .leading, spacing: 6) {
                                InspectorCard("Cellular") { cellularRows }
                                if model.availableCellularFields.contains(.signalStrength) {
                                    footnote("The device can take half a minute to show a new signal strength. Newer system images drift back to full strength, and may show 0 or 1 only briefly.")
                                }
                            }
                        }
                        if let events = model.emulatorEvents {
                            EmulatorEventsCard(model: events)
                        }
                        if let snapshots = model.emulatorSnapshots {
                            EmulatorSnapshotsCard(model: snapshots)
                        }
                    }
                    .padding(10)
                }
            }
        }
        .task { await model.refresh() }
        .fileImporter(isPresented: $isChoosingGPX, allowedContentTypes: [Self.gpxType]) { result in
            if case .success(let url) = result {
                Task { await model.playGPX(at: url) }
            }
        }
        .fileDialogMessage("Choose a GPX file with a track or a route.")
    }

    /// A note under a card.
    private func footnote(_ text: String) -> some View {
        Text(text)
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, 4)
    }

    // MARK: Display and accessibility

    @ViewBuilder
    private var displayRows: some View {
        let fields = model.availableDisplayFields
        ForEach(Array(fields.enumerated()), id: \.element) { index, field in
            if index > 0 { RowDivider() }
            displayRow(for: field)
        }
    }

    @ViewBuilder
    private func displayRow(for field: DeviceSettingsModel.SettingField) -> some View {
        let title = model.title(for: field)
        switch field {
        case .appearance:
            settingRow(title, systemImage: "circle.lefthalf.filled", field: .appearance) {
                InspectorPopUp(
                    title,
                    selection: binding(\.appearance, default: .light, apply: DeviceSetting.appearance),
                    valueTitle: (model.state?.appearance ?? .light) == .dark ? "Dark" : "Light"
                ) {
                    Text("Light").tag(Appearance.light)
                    Text("Dark").tag(Appearance.dark)
                }
            }
        case .liquidGlass:
            liquidGlassRow
        case .colorFilter:
            settingRow(title, systemImage: "camera.filters", field: .colorFilter) {
                InspectorPopUp(
                    title,
                    selection: binding(\.colorFilter, default: .none, apply: DeviceSetting.colorFilter),
                    valueTitle: (model.state?.colorFilter ?? .none).title
                ) {
                    Text(ColorFilter.none.title).tag(ColorFilter.none)
                    Divider()
                    ForEach(ColorFilter.allCases.filter { $0 != .none }, id: \.self) { filter in
                        Text(filter.title).tag(filter)
                    }
                }
            }
        case .contentSize:
            textSizeRow
        case .reduceMotion:
            toggleRow(title, systemImage: "circle.dotted.circle", keyPath: \.reduceMotion, field: .reduceMotion,
                      apply: DeviceSetting.reduceMotion)
        case .increaseContrast:
            toggleRow(title, systemImage: "circle.righthalf.filled", keyPath: \.increaseContrast,
                      field: .increaseContrast, apply: DeviceSetting.increaseContrast)
        case .showBorders:
            toggleRow(title, systemImage: "square.dashed", keyPath: \.showBorders, field: .showBorders,
                      apply: DeviceSetting.showBorders)
        case .reduceTransparency:
            toggleRow(title, systemImage: "square.on.square.dashed", keyPath: \.reduceTransparency,
                      field: .reduceTransparency, apply: DeviceSetting.reduceTransparency)
        case .voiceOver:
            toggleRow(title, systemImage: "accessibility", keyPath: \.voiceOver, field: .voiceOver,
                      apply: DeviceSetting.voiceOver)
        case .slowAnimations:
            toggleRow(title, systemImage: "tortoise", keyPath: \.slowAnimations, field: .slowAnimations,
                      apply: DeviceSetting.slowAnimations)
                .help(model.isAndroid
                    ? "Sets Android’s window, transition and animator scales to 10×."
                    : "Slows animations on the device.")
        default:
            EmptyView()
        }
    }

    @ViewBuilder
    private var liquidGlassRow: some View {
        let title = model.title(for: .liquidGlass)
        if model.state?.liquidGlassControl == .clearOrTinted {
            settingRow(title, systemImage: "square.on.square", field: .liquidGlass) {
                InspectorPopUp(
                    title,
                    selection: binding(\.liquidGlass, default: 0, apply: DeviceSetting.liquidGlass),
                    valueTitle: model.state?.liquidGlass == 1 ? "Tinted" : "Clear"
                ) {
                    Text("Clear").tag(0.0)
                    Text("Tinted").tag(1.0)
                }
            }
        } else {
            sliderRow(title, systemImage: "square.on.square", field: .liquidGlass, range: 0...1, step: 0.1,
                      value: { model.state?.liquidGlass ?? 0 }, setting: DeviceSetting.liquidGlass)
        }
    }

    private var textSizeRow: some View {
        let sizes = ContentSize.allCases
        let platform = model.session.device.platform
        return sliderRow(model.title(for: .contentSize), systemImage: "textformat.size", field: .contentSize,
                         range: 0...Double(sizes.count - 1), step: 1,
                         value: { Double((model.state?.contentSize ?? .large).step) },
                         valueTitle: { sizes[Int($0.rounded())].title(for: platform) }) {
            .contentSize(sizes[Int($0.rounded())])
        }
    }

    private func sliderRow(
        _ title: String,
        systemImage: String,
        field: DeviceSettingsModel.SettingField,
        range: ClosedRange<Double>,
        step: Double?,
        value: @escaping () -> Double,
        valueTitle: (Double) -> String = { "\(Int(($0 * 100).rounded())) percent" },
        setting: @escaping (Double) -> DeviceSetting
    ) -> some View {
        let binding = Binding(
            get: { dragged[field] ?? value() },
            set: { newValue in
                if editingSliders.contains(field) {
                    dragged[field] = newValue
                } else {
                    // Keyboard and accessibility adjustments can set the value outside a drag.
                    Task { await model.apply(setting(newValue)) }
                }
            }
        )
        let shown = valueTitle(binding.wrappedValue)
        return settingRow(title, systemImage: systemImage, field: field) {
            Group {
                if let step {
                    Slider(value: binding, in: range, step: step) { Text(title) } onEditingChanged: { editing in
                        sliderEditingChanged(field, editing: editing, setting: setting)
                    }
                } else {
                    // Without ticks: a step of one percent would draw a hundred of them.
                    Slider(value: binding, in: range) { Text(title) } onEditingChanged: { editing in
                        sliderEditingChanged(field, editing: editing, setting: setting)
                    }
                }
            }
            .labelsHidden()
            .frame(minWidth: 80, maxWidth: 150)
            .help(shown)
            .accessibilityValue(shown)
        }
    }

    private func sliderEditingChanged(_ field: DeviceSettingsModel.SettingField, editing: Bool, setting: @escaping (Double) -> DeviceSetting) {
        if editing {
            editingSliders.insert(field)
        } else {
            editingSliders.remove(field)
            if let newValue = dragged.removeValue(forKey: field) {
                Task { await model.apply(setting(newValue)) }
            }
        }
    }

    private func settingRow<Control: View>(
        _ title: String, systemImage: String, field: DeviceSettingsModel.SettingField,
        @ViewBuilder control: () -> Control
    ) -> some View {
        InspectorRow(title, systemImage: systemImage) {
            control()
        }
    }

    private func toggleRow(
        _ title: String,
        systemImage: String,
        keyPath: KeyPath<DeviceSettingsState, Bool?>,
        field: DeviceSettingsModel.SettingField,
        apply: @escaping (Bool) -> DeviceSetting
    ) -> some View {
        settingRow(title, systemImage: systemImage, field: field) {
            Toggle(title, isOn: binding(keyPath, default: false, apply: apply))
                .toggleStyle(.switch)
                .labelsHidden()
                .controlSize(.small)
        }
    }

    /// A binding to one optional setting that applies the new value through the model.
    private func binding<Value: Equatable>(
        _ keyPath: KeyPath<DeviceSettingsState, Value?>,
        default defaultValue: Value,
        apply makeSetting: @escaping (Value) -> DeviceSetting
    ) -> Binding<Value> {
        Binding(
            get: { model.state?[keyPath: keyPath] ?? defaultValue },
            set: { value in Task { await model.apply(makeSetting(value)) } }
        )
    }

    // MARK: Location

    /// What the Location pop-up has selected.
    private enum LocationChoice: Hashable {
        case none, preset(String), custom, route
    }

    private var locationChoice: LocationChoice {
        guard let location = model.state?.simulatedLocation else { return .none }
        if model.routeName != nil { return .route }
        if let preset = LocationPreset.all.first(where: { $0.location == location }) { return .preset(preset.name) }
        return .custom
    }

    private var locationSelection: Binding<LocationChoice> {
        Binding(
            get: { locationChoice },
            set: { choice in
                switch choice {
                case .none: Task { await model.clearLocation() }
                case .preset(let name):
                    if let preset = LocationPreset.all.first(where: { $0.name == name }) {
                        Task { await model.setLocation(preset) }
                    }
                case .custom: isEditingCustomLocation = true
                case .route: isEditingRoute = true
                }
            }
        )
    }

    private var locationRow: some View {
        InspectorRow("Location", systemImage: "location.circle") {
            HStack(spacing: 4) {
                if model.isChangingLocation {
                    ProgressView().controlSize(.mini)
                }
                InspectorPopUp("Location", selection: locationSelection, valueTitle: model.locationSummary) {
                    Text("None").tag(LocationChoice.none)
                    Divider()
                    ForEach(LocationPreset.all) { preset in
                        Text(preset.name).tag(LocationChoice.preset(preset.name))
                    }
                    Divider()
                    Text(locationChoice == .custom ? "Custom" : "Custom Location…").tag(LocationChoice.custom)
                    Text(model.routeName ?? "GPX Route…").tag(LocationChoice.route)
                }
                .help(locationHelp)
            }
            .popover(isPresented: $isEditingCustomLocation, arrowEdge: .leading) {
                CustomLocationEditor(model: model) { isEditingCustomLocation = false }
            }
            .popover(isPresented: $isEditingRoute, arrowEdge: .leading) {
                RouteEditor(model: model) {
                    isEditingRoute = false
                    isChoosingGPX = true
                }
            }
        }
    }

    private var locationHelp: String {
        if let status = model.routeStatus { return status }
        guard let location = model.state?.simulatedLocation else { return "The device uses its own location." }
        return "\(DeviceSettingsModel.format(location.latitude)), \(DeviceSettingsModel.format(location.longitude))"
    }

    // MARK: Battery

    @ViewBuilder
    private var batteryRows: some View {
        let fields = model.availableBatteryFields
        ForEach(Array(fields.enumerated()), id: \.element) { index, field in
            if index > 0 { RowDivider() }
            batteryRow(for: field)
        }
    }

    @ViewBuilder
    private func batteryRow(for field: DeviceSettingsModel.SettingField) -> some View {
        let title = model.title(for: field)
        switch field {
        case .batteryLevel:
            sliderRow(title, systemImage: batteryImage, field: .batteryLevel, range: 0...100, step: nil,
                      value: { Double(model.state?.batteryLevel ?? 100) },
                      valueTitle: { "\(Int($0.rounded()))%" }) { .batteryLevel(Int($0.rounded())) }
        case .charger:
            settingRow(title, systemImage: "powerplug", field: .charger) {
                InspectorPopUp(
                    title, selection: binding(\.charger, default: .ac, apply: DeviceSetting.charger),
                    valueTitle: (model.state?.charger ?? .ac).title
                ) {
                    ForEach(Charger.allCases, id: \.self) { Text($0.title).tag($0) }
                }
            }
        case .batteryStatus:
            settingRow(title, systemImage: "bolt", field: .batteryStatus) {
                InspectorPopUp(
                    title, selection: binding(\.batteryStatus, default: .unknown, apply: DeviceSetting.batteryStatus),
                    valueTitle: (model.state?.batteryStatus ?? .unknown).title
                ) {
                    ForEach(BatteryStatus.allCases, id: \.self) { Text($0.title).tag($0) }
                }
            }
        case .batteryHealth:
            settingRow(title, systemImage: "heart", field: .batteryHealth) {
                InspectorPopUp(
                    title, selection: binding(\.batteryHealth, default: .good, apply: DeviceSetting.batteryHealth),
                    valueTitle: (model.state?.batteryHealth ?? .good).title
                ) {
                    ForEach(BatteryHealth.allCases, id: \.self) { Text($0.title).tag($0) }
                }
            }
        default:
            EmptyView()
        }
    }

    /// The battery glyph closest to the level shown.
    private var batteryImage: String {
        switch model.state?.batteryLevel ?? 100 {
        case ..<13: "battery.0percent"
        case ..<38: "battery.25percent"
        case ..<63: "battery.50percent"
        case ..<88: "battery.75percent"
        default: "battery.100percent"
        }
    }

    // MARK: Emulated network

    /// What a speed or latency pop-up has selected: a preset by name, or the custom editor.
    private enum LinkChoice: Hashable {
        case preset(String), custom
    }

    @ViewBuilder
    private var networkLinkRows: some View {
        let fields = model.availableNetworkLinkFields
        ForEach(Array(fields.enumerated()), id: \.element) { index, field in
            if index > 0 { RowDivider() }
            if field == .networkSpeed { networkSpeedRow } else if field == .networkLatency { networkLatencyRow }
        }
    }

    private var networkSpeedRow: some View {
        let speed = model.state?.networkSpeed ?? .unlimited
        let selection = Binding<LinkChoice>(
            get: { speed.presetName.map(LinkChoice.preset) ?? .custom },
            set: { choice in
                switch choice {
                case .preset(let name):
                    if let preset = NetworkSpeed.preset(name) { Task { await model.apply(.networkSpeed(preset)) } }
                case .custom:
                    model.fillNetworkLink()
                    isEditingNetworkSpeed = true
                }
            }
        )
        return settingRow(model.title(for: .networkSpeed), systemImage: "speedometer", field: .networkSpeed) {
            InspectorPopUp(model.title(for: .networkSpeed), selection: selection, valueTitle: DeviceSettingsModel.title(for: speed)) {
                ForEach(NetworkSpeed.presets.reversed(), id: \.name) { preset in
                    Text(DeviceSettingsModel.speedPresetTitle(preset.name)).tag(LinkChoice.preset(preset.name))
                }
                Divider()
                Text(speed.presetName == nil ? "Custom" : "Custom…").tag(LinkChoice.custom)
            }
            .help("Upload and download limits of the emulator’s network link.")
            .popover(isPresented: $isEditingNetworkSpeed, arrowEdge: .leading) {
                NetworkSpeedEditor(model: model) { isEditingNetworkSpeed = false }
            }
        }
    }

    private var networkLatencyRow: some View {
        let latency = model.state?.networkLatency ?? .none
        let selection = Binding<LinkChoice>(
            get: { latency.presetName.map(LinkChoice.preset) ?? .custom },
            set: { choice in
                switch choice {
                case .preset(let name):
                    if let preset = NetworkLatency.preset(name) { Task { await model.apply(.networkLatency(preset)) } }
                case .custom:
                    model.fillNetworkLink()
                    isEditingNetworkLatency = true
                }
            }
        )
        return settingRow(model.title(for: .networkLatency), systemImage: "clock.arrow.2.circlepath", field: .networkLatency) {
            InspectorPopUp(model.title(for: .networkLatency), selection: selection, valueTitle: DeviceSettingsModel.title(for: latency)) {
                ForEach(NetworkLatency.presets, id: \.name) { preset in
                    Text(DeviceSettingsModel.latencyPresetTitle(preset.name)).tag(LinkChoice.preset(preset.name))
                }
                Divider()
                Text(latency.presetName == nil ? "Custom" : "Custom…").tag(LinkChoice.custom)
            }
            .help("The delay the emulator’s network link adds to every packet.")
            .popover(isPresented: $isEditingNetworkLatency, arrowEdge: .leading) {
                NetworkLatencyEditor(model: model) { isEditingNetworkLatency = false }
            }
        }
    }

    // MARK: Emulated cellular radio

    @ViewBuilder
    private var cellularRows: some View {
        let fields = model.availableCellularFields
        ForEach(Array(fields.enumerated()), id: \.element) { index, field in
            if index > 0 { RowDivider() }
            cellularRow(for: field)
        }
    }

    @ViewBuilder
    private func cellularRow(for field: DeviceSettingsModel.SettingField) -> some View {
        switch field {
        case .cellularData:
            registrationRow(field, systemImage: "antenna.radiowaves.left.and.right", keyPath: \.cellularData, apply: DeviceSetting.cellularData)
        case .cellularVoice:
            registrationRow(field, systemImage: "phone", keyPath: \.cellularVoice, apply: DeviceSetting.cellularVoice)
        case .signalStrength:
            let title = model.title(for: field)
            settingRow(title, systemImage: "cellularbars", field: field) {
                InspectorPopUp(
                    title, selection: binding(\.signalStrength, default: CellularState.signalStrengths.upperBound, apply: DeviceSetting.signalStrength),
                    valueTitle: DeviceSettingsModel.signalTitle(model.state?.signalStrength ?? CellularState.signalStrengths.upperBound)
                ) {
                    ForEach(Array(CellularState.signalStrengths), id: \.self) { Text(DeviceSettingsModel.signalTitle($0)).tag($0) }
                }
            }
        default:
            EmptyView()
        }
    }

    /// The pop-up for how data or voice is registered.
    private func registrationRow(
        _ field: DeviceSettingsModel.SettingField, systemImage: String,
        keyPath: KeyPath<DeviceSettingsState, CellularState?>, apply: @escaping (CellularState) -> DeviceSetting
    ) -> some View {
        let title = model.title(for: field)
        return settingRow(title, systemImage: systemImage, field: field) {
            InspectorPopUp(
                title, selection: binding(keyPath, default: .home, apply: apply),
                valueTitle: DeviceSettingsModel.title(for: model.state?[keyPath: keyPath] ?? .home)
            ) {
                ForEach(CellularState.allCases, id: \.self) { Text(DeviceSettingsModel.title(for: $0)).tag($0) }
            }
        }
    }

    // MARK: Sound

    @ViewBuilder
    private var soundRows: some View {
        let fields = model.availableSoundFields
        ForEach(Array(fields.enumerated()), id: \.element) { index, field in
            if index > 0 { RowDivider() }
            soundRow(for: field)
        }
    }

    @ViewBuilder
    private func soundRow(for field: DeviceSettingsModel.SettingField) -> some View {
        switch field {
        case .volume:
            sliderRow(model.title(for: .volume), systemImage: "speaker.wave.2", field: .volume, range: 0...1, step: 0.1,
                      value: { model.state?.volume ?? 0.5 }, setting: DeviceSetting.volume)
        case .audioOutput:
            audioRouteRow(model.title(for: .audioOutput), systemImage: "headphones", keyPath: \.audioOutput, field: .audioOutput,
                          devices: model.outputDevices, apply: DeviceSetting.audioOutput)
        case .audioInput:
            audioRouteRow(model.title(for: .audioInput), systemImage: "mic", keyPath: \.audioInput, field: .audioInput,
                          devices: model.inputDevices, apply: DeviceSetting.audioInput)
        default:
            EmptyView()
        }
    }

    private func audioRouteRow(
        _ title: String,
        systemImage: String,
        keyPath: KeyPath<DeviceSettingsState, AudioRoute?>,
        field: DeviceSettingsModel.SettingField,
        devices: [AudioDevice],
        apply: @escaping (AudioRoute) -> DeviceSetting
    ) -> some View {
        let current = model.state?[keyPath: keyPath] ?? .system
        let unknownUID: String? = {
            if case .device(let uid) = current, !devices.contains(where: { $0.uid == uid }) { return uid }
            return nil
        }()
        return settingRow(title, systemImage: systemImage, field: field) {
            InspectorPopUp(
                title,
                selection: binding(keyPath, default: .system, apply: apply),
                valueTitle: routeTitle(current, devices: devices)
            ) {
                Text("System").tag(AudioRoute.system)
                if !devices.isEmpty || unknownUID != nil { Divider() }
                ForEach(devices) { device in
                    Text(device.name).tag(AudioRoute.device(uid: device.uid))
                }
                if let unknownUID {
                    Text("Unavailable Device").tag(AudioRoute.device(uid: unknownUID))
                }
            }
        }
    }
}

private func routeTitle(_ route: AudioRoute, devices: [AudioDevice]) -> String {
    switch route {
    case .system: "System"
    case .device(let uid): devices.first { $0.uid == uid }?.name ?? "Unavailable Device"
    }
}

/// Latitude and longitude fields with validation, shown from the Location pop-up.
private struct CustomLocationEditor: View {
    @Bindable var model: DeviceSettingsModel
    let done: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Custom Location").font(.headline)
            Form {
                TextField("Latitude", text: $model.latitudeText, prompt: Text("37.3349"))
                TextField("Longitude", text: $model.longitudeText, prompt: Text("-122.0090"))
            }
            .onSubmit(set)
            if let message = model.locationValidationMessage {
                Text(message)
                    .font(.caption)
                    .foregroundStyle(.red)
                    .lineLimit(1...3)
            }
            HStack {
                Spacer()
                Button("Cancel", role: .cancel, action: done)
                    .keyboardShortcut(.cancelAction)
                Button("Set", action: set)
                    .keyboardShortcut(.defaultAction)
                    .disabled(model.enteredLocation == nil)
            }
        }
        .padding(14)
        .frame(width: 260)
    }

    private func set() {
        guard model.enteredLocation != nil else { return }
        Task { await model.setLocation() }
        done()
    }
}

extension Charger {
    public var title: String {
        switch self {
        case .none: "Not Plugged In"
        case .ac: "AC Charger"
        }
    }
}

extension BatteryStatus {
    public var title: String {
        switch self {
        case .unknown: "Unknown"
        case .charging: "Charging"
        case .discharging: "Discharging"
        case .notCharging: "Not Charging"
        case .full: "Full"
        }
    }
}

extension BatteryHealth {
    public var title: String {
        switch self {
        case .good: "Good"
        case .overheat: "Overheated"
        case .dead: "Dead"
        case .overvoltage: "Over Voltage"
        case .failure: "Failure"
        }
    }
}

/// Upload and download fields for a custom network speed, shown from the Speed pop-up.
private struct NetworkSpeedEditor: View {
    @Bindable var model: DeviceSettingsModel
    let done: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Custom Speed").font(.headline)
            Form {
                TextField("Upload (kbps)", text: $model.uploadKbpsText, prompt: Text("1000"))
                TextField("Download (kbps)", text: $model.downloadKbpsText, prompt: Text("5000"))
            }
            .onSubmit(set)
            Text(model.networkSpeedValidationMessage ?? "0 means no limit.")
                .font(.caption)
                .foregroundStyle(model.networkSpeedValidationMessage == nil ? Color.secondary : Color.red)
                .lineLimit(1...3)
            HStack {
                Spacer()
                Button("Cancel", role: .cancel, action: done)
                    .keyboardShortcut(.cancelAction)
                Button("Set", action: set)
                    .keyboardShortcut(.defaultAction)
                    .disabled(model.enteredNetworkSpeed == nil)
            }
        }
        .padding(14)
        .frame(width: 260)
    }

    private func set() {
        guard let speed = model.enteredNetworkSpeed else { return }
        Task { await model.apply(.networkSpeed(speed)) }
        done()
    }
}

/// Minimum and maximum fields for a custom network latency, shown from the Latency pop-up.
private struct NetworkLatencyEditor: View {
    @Bindable var model: DeviceSettingsModel
    let done: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Custom Latency").font(.headline)
            Form {
                TextField("Minimum (ms)", text: $model.minimumLatencyText, prompt: Text("100"))
                TextField("Maximum (ms)", text: $model.maximumLatencyText, prompt: Text("300"))
            }
            .onSubmit(set)
            Text(model.networkLatencyValidationMessage ?? "Each packet waits a time between the two.")
                .font(.caption)
                .foregroundStyle(model.networkLatencyValidationMessage == nil ? Color.secondary : Color.red)
                .lineLimit(1...3)
            HStack {
                Spacer()
                Button("Cancel", role: .cancel, action: done)
                    .keyboardShortcut(.cancelAction)
                Button("Set", action: set)
                    .keyboardShortcut(.defaultAction)
                    .disabled(model.enteredNetworkLatency == nil)
            }
        }
        .padding(14)
        .frame(width: 260)
    }

    private func set() {
        guard let latency = model.enteredNetworkLatency else { return }
        Task { await model.apply(.networkLatency(latency)) }
        done()
    }
}

/// The route speed and the file chooser, shown from the Location pop-up.
private struct RouteEditor: View {
    @Bindable var model: DeviceSettingsModel
    let chooseFile: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("GPX Route").font(.headline)
            Text("The device moves along the file’s track or route at this speed.")
                .font(.callout)
                .foregroundStyle(.secondary)
                .lineLimit(1...3)
            Picker("Preset", selection: Binding(
                get: { RouteSpeed.presets.first { $0.kilometresPerHour == model.speedKilometresPerHour } },
                set: { if let speed = $0 { model.useSpeed(speed) } }
            )) {
                ForEach(RouteSpeed.presets) { Text($0.name).tag(Optional($0)) }
                if !RouteSpeed.presets.contains(where: { $0.kilometresPerHour == model.speedKilometresPerHour }) {
                    Text("Custom").tag(RouteSpeed?.none)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            HStack(spacing: 4) {
                Text("Speed")
                TextField("Speed", text: $model.speedText)
                    .labelsHidden()
                    .multilineTextAlignment(.trailing)
                    .frame(width: 64)
                Text("km/h").foregroundStyle(.secondary)
            }
            if let message = model.speedValidationMessage {
                Text(message).font(.caption).foregroundStyle(.red)
            }
            HStack {
                Spacer()
                Button("Choose File…", action: chooseFile)
                    .keyboardShortcut(.defaultAction)
                    .disabled(model.speedKilometresPerHour == nil)
            }
        }
        .padding(14)
        .frame(width: 260)
    }
}
