import SwiftUI
import TetherCore

/// What the posture control in the bottom bar shows for a foldable: the posture now (or the one
/// just asked for), whether it can be changed and why not, and the hinge angle. Kept apart from
/// the view so each state can be checked without drawing it.
struct PostureBarState: Equatable {
    /// The posture shown: the one asked for while a fold is under way, else the device's.
    var posture: DevicePosture
    /// The hinge angle shown, in degrees, when known.
    var angle: Double?
    /// The presets that can be chosen; empty when the posture is read-only.
    var presets: [DevicePosture]
    var angleSettable: Bool
    /// Why the posture cannot be changed, when it cannot.
    var disabledReason: String?
    var display: String?

    init(state: PostureState, display: String?, pending: FoldRequest? = nil) {
        let pendingAngle = pending?.angle
        posture = pendingAngle.map(DevicePosture.init(hingeAngle:)) ?? state.posture
        angle = pendingAngle ?? state.hingeAngle
        presets = DevicePosture.presets.filter(state.settable.contains)
        angleSettable = state.angleSettable
        disabledReason = presets.isEmpty && !angleSettable ? (state.unsupportedReason ?? Self.defaultReason) : nil
        self.display = display
    }

    static let defaultReason = "This device can’t be folded from here."

    var isEnabled: Bool { disabledReason == nil }

    /// The preset that matches the posture now, for the checkmark; nil between presets.
    var selectedPreset: DevicePosture? {
        guard let angle else { return presets.contains(posture) ? posture : nil }
        return presets.first { $0.presetAngle == angle }
    }

    var symbol: String { Self.symbol(posture) }
    var title: String { Self.title(posture) }

    /// "130°"
    var angleText: String? { angle.map(Self.angleText) }

    /// "Partially Open, 130°, showing the Inner display." and, when it cannot change, why.
    var help: String {
        var first = title
        if let angleText { first += ", \(angleText)" }
        first += display.map { ", showing the \($0) display." } ?? "."
        guard let disabledReason else { return first + " Click to fold or unfold." }
        return first + " The posture can’t be changed here: \(disabledReason)"
    }

    /// The help tag of one pose's button in the bar: the state now on the pose shown, the pose's
    /// name on the others, and the reason on all of them when the posture cannot change.
    func help(for preset: DevicePosture) -> String {
        guard isEnabled else { return help }
        guard preset == posture else { return angleSettable ? "\(Self.title(preset)). \(Self.hingeHint)" : Self.title(preset) }
        var text = title
        if let angleText { text += ", \(angleText)" }
        text += display.map { ", showing the \($0) display." } ?? "."
        return angleSettable ? "\(text) \(Self.hingeHint)" : text
    }

    /// Added to every pose's help tag where the hinge can be set to any angle.
    static let hingeHint = "Option-click to set the hinge angle."

    static func angleText(_ degrees: Double) -> String {
        "\(Int(degrees.rounded()))°"
    }

    nonisolated static func symbol(_ posture: DevicePosture) -> String {
        switch posture {
        case .closed: "rectangle.portrait"
        case .halfOpen: "book"
        case .open: "rectangle.split.2x1"
        case .unknown: "questionmark.square.dashed"
        }
    }

    /// Xcode's names for the poses.
    nonisolated static func title(_ posture: DevicePosture) -> String {
        switch posture {
        case .closed: "Closed"
        case .halfOpen: "Partially Open"
        case .open: "Open"
        case .unknown: "Posture Unknown"
        }
    }
}

/// The posture of a foldable in the bottom bar, as Device Hub shows it: a divider, then one
/// button per pose with the current one filled. A click folds or unfolds; an Option-click opens
/// the hinge angle instead. Disabled, with the reason in the help tags, where the device cannot be
/// folded from here.
struct PostureButtons: View {
    let mirror: MirrorModel
    let state: PostureState
    @State private var showsControls = false

    var body: some View {
        let bar = PostureBarState(state: state, display: mirror.activeDisplayName, pending: mirror.pendingFold)
        HStack(spacing: 2) {
            Divider()
                .frame(height: 16)
                .padding(.horizontal, 3)
            ForEach(DevicePosture.presets, id: \.self) { preset in
                let isCurrent = bar.posture == preset
                Button {
                    if bar.angleSettable && NSEvent.modifierFlags.contains(.option) {
                        showsControls.toggle()
                    } else {
                        mirror.fold(.posture(preset))
                    }
                } label: {
                    Label(PostureBarState.title(preset), systemImage: PostureBarState.symbol(preset))
                }
                .buttonStyle(CapsuleIconButtonStyle(isOn: isCurrent))
                .disabled(!bar.presets.contains(preset))
                .help(bar.help(for: preset))
                .accessibilityAddTraits(isCurrent ? .isSelected : [])
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Posture")
        .popover(isPresented: $showsControls, arrowEdge: .top) {
            PostureControls(mirror: mirror, state: state)
        }
    }
}

/// The popover an Option-click on a pose opens: the poses as a segmented control and the hinge
/// angle as a slider.
struct PostureControls: View {
    let mirror: MirrorModel
    let state: PostureState
    /// The slider's value while it is dragged; the hinge follows where it stops.
    @State private var dragging: Double?

    private var bar: PostureBarState {
        PostureBarState(state: state, display: mirror.activeDisplayName, pending: mirror.pendingFold)
    }

    var body: some View {
        let bar = bar
        VStack(alignment: .leading, spacing: 12) {
            Picker("Posture", selection: Binding(
                get: { bar.selectedPreset },
                set: { posture in if let posture { mirror.fold(.posture(posture)) } }
            )) {
                ForEach(bar.presets, id: \.self) { posture in
                    Label(PostureBarState.title(posture), systemImage: PostureBarState.symbol(posture))
                        .tag(Optional(posture))
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()

            if bar.angleSettable {
                VStack(alignment: .leading, spacing: 4) {
                    HStack {
                        Text("Hinge Angle")
                        Spacer()
                        Text(PostureBarState.angleText(dragging ?? bar.angle ?? 0))
                            .monospacedDigit()
                            .foregroundStyle(.secondary)
                    }
                    Slider(
                        value: Binding(get: { dragging ?? bar.angle ?? 0 }, set: { dragging = $0 }),
                        in: DevicePosture.hingeRange
                    ) {
                        Text("Hinge Angle")
                    } minimumValueLabel: {
                        Image(systemName: PostureBarState.symbol(.closed))
                    } maximumValueLabel: {
                        Image(systemName: PostureBarState.symbol(.open))
                    } onEditingChanged: { editing in
                        guard !editing, let degrees = dragging else { return }
                        mirror.fold(.hingeAngle(degrees))
                        dragging = nil
                    }
                    .labelsHidden()
                }
            }

            if let display = bar.display {
                Text("Showing the \(display) display")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(16)
        // Segments share one width, so three need room for "Partially Open" each.
        .frame(width: 380)
    }
}

/// Device ▸ Posture on a foldable: the poses, with the current one checked. Xcode gives them no
/// keyboard shortcuts, so neither does Tether.
struct PostureMenu: View {
    let mirror: MirrorModel
    let state: PostureState

    var body: some View {
        let bar = PostureBarState(state: state, display: mirror.activeDisplayName, pending: mirror.pendingFold)
        Menu("Posture") {
            ForEach(DevicePosture.presets, id: \.self) { posture in
                Toggle(isOn: Binding(
                    get: { bar.selectedPreset == posture },
                    set: { _ in mirror.fold(.posture(posture)) }
                )) {
                    Text(PostureBarState.title(posture))
                }
                .disabled(!bar.presets.contains(posture))
            }
        }
        .disabled(!bar.isEnabled)
        .help(bar.help)
    }
}
