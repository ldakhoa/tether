import AppKit
import SwiftUI
import TetherCore
import TetherTheme

/// The design tools' button in the canvas toolbar. It opens a panel with the grid, rulers,
/// Measure and the design to compare with; its symbol fills while any of them is on.
struct DesignToolsButton: View {
    let window: WindowState
    let device: DeviceDescriptor?
    @State private var isPresented = false
    @AppStorage(Preferences.showGrid) private var showsGrid = false
    @AppStorage(Preferences.showRulers) private var showsRulers = false

    var body: some View {
        let tools = window.designTools
        let isActive = showsGrid || showsRulers || tools.pointerTool != nil || tools.comparison?.isVisible == true
        Button {
            isPresented.toggle()
        } label: {
            Label("Design Tools", systemImage: "ruler")
                .symbolVariant(isActive ? .fill : .none)
        }
        .disabled(device == nil)
        .help("Design Tools")
        .popover(isPresented: $isPresented, arrowEdge: .bottom) {
            DesignToolsPanel(window: window, device: device)
        }
    }
}

/// The panel under the toolbar button: one card per tool, as the inspector draws its settings.
struct DesignToolsPanel: View {
    let window: WindowState
    let device: DeviceDescriptor?
    @Environment(AppModel.self) private var model
    @AppStorage(Preferences.showGrid) private var showsGrid = false
    @AppStorage(Preferences.gridSpacing) private var gridSpacing = GridSettings.defaultSpacing
    @AppStorage(Preferences.gridColor) private var gridColor = GridSettings.defaultColor
    @AppStorage(Preferences.gridOpacity) private var gridOpacity = GridSettings.defaultOpacity
    @AppStorage(Preferences.showRulers) private var showsRulers = false
    @State private var choosesCustomSpacing = false

    /// The upright screen size in points, when the device shows a picture.
    private var screenSize: CGSize? {
        guard let device, let mirror = model.existingMirror(for: device.id), let info = mirror.displayInfo else { return nil }
        return mirror.orientation.uprightSize(for: info.pointSize)
    }

    var body: some View {
        @Bindable var tools = window.designTools
        VStack(alignment: .leading, spacing: 4) {
            InspectorSectionLabel(title: "Grid")
            InspectorCard {
                toggleRow("Show Grid", isOn: $showsGrid)
                InspectorRow(label: "Spacing") {
                    Picker("Spacing", selection: spacingChoice) {
                        ForEach(GridSettings.presetSpacings, id: \.self) { spacing in
                            Text("\(Int(spacing)) pt").tag(spacing)
                        }
                        Divider()
                        Text("Custom").tag(-1.0)
                    }
                    .labelsHidden()
                    .fixedSize()
                }
                if isCustomSpacing {
                    InspectorRow(label: "Custom Spacing") {
                        HStack(spacing: 4) {
                            TextField("Spacing", value: spacingValue, format: .number.precision(.fractionLength(0...2)))
                                .labelsHidden()
                                .multilineTextAlignment(.trailing)
                                .frame(width: 48)
                            Text("pt")
                            Stepper("Spacing", value: spacingValue, in: GridSettings.spacingRange, step: 1)
                                .labelsHidden()
                        }
                    }
                }
                InspectorRow(label: "Color") {
                    ColorPicker("Color", selection: colorBinding, supportsOpacity: false)
                        .labelsHidden()
                }
                sliderRow("Opacity", value: $gridOpacity, in: 0.1...1)
            }

            InspectorSectionLabel(title: "Measure")
            InspectorCard {
                toggleRow("Show Rulers", isOn: $showsRulers)
                VStack(alignment: .leading, spacing: 2) {
                    toggleRow("Measure", isOn: $tools.isMeasuring)
                    Text("Drag across the screen to measure it. While Measure is on, clicks and drags do not reach the device.")
                        .font(.caption)
                        .foregroundStyle(.theme.secondaryText)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.bottom, 9)
                }
            }

            InspectorSectionLabel(title: "Magnifier")
            MagnifierCard(tools: tools)

            InspectorSectionLabel(title: "Compare with Design")
            DesignComparisonCard(tools: tools, screenSize: screenSize)
        }
        .padding(12)
        .frame(width: 300)
    }

    private func toggleRow(_ title: String, isOn: Binding<Bool>) -> some View {
        Toggle(isOn: isOn) {
            Text(title)
        }
        .toggleStyle(.switch)
        .controlSize(.small)
        .padding(.vertical, 7)
    }

    private func sliderRow(_ title: String, value: Binding<Double>, in range: ClosedRange<Double>) -> some View {
        InspectorRow(label: title) {
            HStack(spacing: 6) {
                Slider(value: value, in: range)
                    .controlSize(.small)
                    .frame(width: 110)
                Text(value.wrappedValue, format: .percent.precision(.fractionLength(0)))
                    .monospacedDigit()
                    .frame(width: 36, alignment: .trailing)
            }
        }
    }

    private var isCustomSpacing: Bool {
        choosesCustomSpacing || !GridSettings.presetSpacings.contains(gridSpacing)
    }

    /// A preset spacing, or -1 for Custom.
    private var spacingChoice: Binding<Double> {
        Binding(
            get: { isCustomSpacing ? -1 : gridSpacing },
            set: { choice in
                if choice < 0 {
                    choosesCustomSpacing = true
                } else {
                    choosesCustomSpacing = false
                    gridSpacing = choice
                }
            }
        )
    }

    private var spacingValue: Binding<Double> {
        Binding(
            get: { GridSettings.clampedSpacing(gridSpacing) },
            set: { gridSpacing = GridSettings.clampedSpacing($0) }
        )
    }

    private var colorBinding: Binding<Color> {
        Binding(
            get: { Color(nsColor: GridSettings.color(hex: gridColor)) },
            set: { gridColor = GridSettings.hex(NSColor($0)) }
        )
    }
}

/// The magnifier and colour picker: on or off, what it shows, and the colours picked last.
private struct MagnifierCard: View {
    @Bindable var tools: DesignToolsState
    @AppStorage(Preferences.magnifierDetail) private var detail = MagnifierDetail.rgb.rawValue
    @AppStorage(Preferences.recentColors) private var recent = ""

    var body: some View {
        InspectorCard {
            VStack(alignment: .leading, spacing: 2) {
                Toggle(isOn: $tools.isMagnifying) { Text("Magnifier") }
                    .toggleStyle(.switch)
                    .controlSize(.small)
                    .padding(.vertical, 7)
                Text("Click to copy the colour as an sRGB hex code. Arrow keys move by one pixel, + and − zoom, Esc ends.")
                    .font(.caption)
                    .foregroundStyle(.theme.secondaryText)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.bottom, 9)
            }
            InspectorRow(label: "Also Show") {
                Picker("Also Show", selection: $detail) {
                    ForEach(MagnifierDetail.allCases) { Text($0.title).tag($0.rawValue) }
                }
                .labelsHidden()
                .fixedSize()
            }
            let colors = RecentColors.list(from: recent)
            if !colors.isEmpty {
                InspectorRow(label: "Recent") {
                    HStack(spacing: 4) {
                        ForEach(colors, id: \.self) { hex in
                            Button {
                                NSPasteboard.general.clearContents()
                                NSPasteboard.general.setString(hex, forType: .string)
                            } label: {
                                RoundedRectangle(cornerRadius: 3)
                                    .fill(Color(nsColor: GridSettings.color(hex: hex)))
                                    .overlay(RoundedRectangle(cornerRadius: 3).strokeBorder(.secondary.opacity(0.5)))
                                    .frame(width: 16, height: 16)
                            }
                            .buttonStyle(.plain)
                            .help("Copy \(hex)")
                            .accessibilityLabel("Copy \(hex)")
                        }
                        Button("Clear") { recent = "" }
                            .buttonStyle(.borderless)
                            .controlSize(.small)
                    }
                }
            }
        }
    }
}

/// The design image: choose one, then its visibility, opacity and blend.
private struct DesignComparisonCard: View {
    @Bindable var tools: DesignToolsState
    let screenSize: CGSize?

    var body: some View {
        InspectorCard {
            if let comparison = tools.comparison {
                InspectorRow(label: comparison.name) {
                    Toggle(isOn: visible) {
                        Label(comparison.isVisible ? "Hide Design" : "Show Design",
                              systemImage: comparison.isVisible ? "eye" : "eye.slash")
                    }
                    .toggleStyle(.button)
                    .buttonStyle(.borderless)
                    .labelStyle(.iconOnly)
                    .help(comparison.isVisible ? "Hide Design" : "Show Design")
                }
                InspectorRow(label: "Opacity") {
                    HStack(spacing: 6) {
                        Slider(value: opacity, in: 0...1)
                            .controlSize(.small)
                            .frame(width: 110)
                        Text(comparison.opacity, format: .percent.precision(.fractionLength(0)))
                            .monospacedDigit()
                            .frame(width: 36, alignment: .trailing)
                    }
                }
                InspectorRow(label: "Blend") {
                    Picker("Blend", selection: blend) {
                        ForEach(DesignComparison.Blend.allCases) { Text($0.title).tag($0) }
                    }
                    .pickerStyle(.segmented)
                    .labelsHidden()
                    .fixedSize()
                }
                if let screenSize, let warning = comparison.mismatchWarning(screenSize: screenSize) {
                    Label(warning, systemImage: "exclamationmark.triangle.fill")
                        .font(.caption)
                        .foregroundStyle(.theme.warning)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.vertical, 9)
                }
                HStack {
                    Button("Choose Other…") { tools.chooseComparison() }
                    Spacer()
                    Button("Remove", role: .destructive) { tools.removeComparison() }
                }
                .controlSize(.small)
                .padding(.vertical, 8)
            } else {
                VStack(alignment: .leading, spacing: 6) {
                    Button("Choose Image…") { tools.chooseComparison() }
                    Text("Or drop a PNG, JPEG, HEIC or PDF on the screen. It is drawn over the screen at the screen’s size.")
                        .font(.caption)
                        .foregroundStyle(.theme.secondaryText)
                        .fixedSize(horizontal: false, vertical: true)
                    if let error = tools.loadError {
                        Label(error, systemImage: "exclamationmark.triangle.fill")
                            .font(.caption)
                            .foregroundStyle(.theme.warning)
                    }
                }
                .padding(.vertical, 9)
            }
        }
    }

    private var visible: Binding<Bool> {
        Binding(get: { tools.comparison?.isVisible ?? false }, set: { tools.comparison?.isVisible = $0 })
    }

    private var opacity: Binding<Double> {
        Binding(get: { tools.comparison?.opacity ?? 0.5 }, set: { tools.comparison?.opacity = $0 })
    }

    private var blend: Binding<DesignComparison.Blend> {
        Binding(get: { tools.comparison?.blend ?? .normal }, set: { tools.comparison?.blend = $0 })
    }
}

/// The Device menu's Design Tools submenu, with shortcuts. Acts on the key window.
struct DesignToolsMenu: View {
    let window: WindowState?
    @AppStorage(Preferences.showGrid) private var showsGrid = false
    @AppStorage(Preferences.showRulers) private var showsRulers = false

    var body: some View {
        Menu("Design Tools") {
            Toggle("Show Grid", isOn: $showsGrid)
                .keyboardShortcut("g", modifiers: [.command, .control])
            Toggle("Show Rulers", isOn: $showsRulers)
                .keyboardShortcut("r", modifiers: [.command, .control])
            Toggle("Measure", isOn: measuring)
                .keyboardShortcut("m", modifiers: [.command, .control])
                .disabled(window == nil)
            Toggle("Magnifier", isOn: magnifying)
                .keyboardShortcut("l", modifiers: [.command, .control])
                .disabled(window == nil)
            Divider()
            Button("Compare with Design…") { window?.designTools.chooseComparison() }
                .keyboardShortcut("o", modifiers: [.command, .control])
                .disabled(window == nil)
            Toggle("Show Design", isOn: designVisible)
                .keyboardShortcut("h", modifiers: [.command, .control])
                .disabled(window?.designTools.comparison == nil)
            Button("Remove Design") { window?.designTools.removeComparison() }
                .disabled(window?.designTools.comparison == nil)
        }
    }

    private var measuring: Binding<Bool> {
        Binding(get: { window?.designTools.isMeasuring ?? false }, set: { window?.designTools.isMeasuring = $0 })
    }

    private var magnifying: Binding<Bool> {
        Binding(get: { window?.designTools.isMagnifying ?? false }, set: { window?.designTools.isMagnifying = $0 })
    }

    private var designVisible: Binding<Bool> {
        Binding(
            get: { window?.designTools.comparison?.isVisible ?? false },
            set: { window?.designTools.comparison?.isVisible = $0 }
        )
    }
}
