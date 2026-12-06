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
                        if model.showsLocationCard {
                            InspectorCard { locationRow }
                        }
                        if !model.availableSoundFields.isEmpty {
                            InspectorCard { soundRows }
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
        case .volume, .audioOutput, .audioInput:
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
        step: Double,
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
            Slider(value: binding, in: range, step: step) { Text(title) } onEditingChanged: { editing in
                if editing {
                    editingSliders.insert(field)
                } else {
                    editingSliders.remove(field)
                    if let newValue = dragged.removeValue(forKey: field) {
                        Task { await model.apply(setting(newValue)) }
                    }
                }
            }
            .labelsHidden()
            .frame(minWidth: 80, maxWidth: 150)
            .help(shown)
            .accessibilityValue(shown)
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
