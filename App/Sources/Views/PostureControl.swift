import SwiftUI
import TetherCore
import TetherTheme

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
    /// Vertical for book-style foldables, horizontal for clamshell flip phones.
    var foldAxis: FoldAxis = .vertical

    init(state: PostureState, display: String?, pending: FoldRequest? = nil, foldAxis: FoldAxis = .vertical) {
        let pendingAngle = pending?.angle
        posture = pendingAngle.map(DevicePosture.init(hingeAngle:)) ?? state.posture
        angle = pendingAngle ?? state.hingeAngle
        presets = DevicePosture.presets.filter(state.settable.contains)
        angleSettable = state.angleSettable
        disabledReason = presets.isEmpty && !angleSettable ? (state.unsupportedReason ?? Self.defaultReason) : nil
        self.display = display
        self.foldAxis = foldAxis
    }

    static let defaultReason = "This device can’t be folded from here."

    var isEnabled: Bool { disabledReason == nil }

    /// The preset that matches the posture now, for the checkmark; nil between presets.
    var selectedPreset: DevicePosture? {
        guard let angle else { return presets.contains(posture) ? posture : nil }
        return presets.first { $0.presetAngle == angle }
    }

    var symbol: String { Self.symbol(posture, foldAxis: foldAxis) }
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
    static let hingeHint = "Hold Option to set the hinge angle."

    static func angleText(_ degrees: Double) -> String {
        "\(Int(degrees.rounded()))°"
    }

    nonisolated static func symbol(_ posture: DevicePosture) -> String {
        symbol(posture, foldAxis: .vertical)
    }

    nonisolated static func symbol(_ posture: DevicePosture, foldAxis: FoldAxis) -> String {
        if foldAxis == .horizontal {
            return switch posture {
            case .closed: "square"
            case .halfOpen: "rectangle.split.1x2"
            case .open: "rectangle.portrait"
            case .unknown: "questionmark.square.dashed"
            }
        }
        return switch posture {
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
/// button per pose with the current one filled. While Option is held the buttons give way to a
/// hinge slider, and the device folds as it is dragged. Disabled, with the reason in the help
/// tags, where the device cannot be folded from here.
struct PostureButtons: View {
    let mirror: MirrorModel
    let state: PostureState
    /// Shows the hinge slider without Option held, for previews and snapshots.
    var alwaysShowsHinge = false
    @State private var optionIsDown = false
    /// The slider's value while it is dragged, so it stays put if Option is let go mid-drag.
    @State private var dragging: Double?
    @Environment(\.controlActiveState) private var controlActiveState

    var body: some View {
        let bar = PostureBarState(
            state: state,
            display: mirror.activeDisplayName,
            pending: mirror.pendingFold,
            foldAxis: mirror.activeDisplay?.foldAxis ?? .vertical
        )
        let showsHinge = bar.angleSettable && (alwaysShowsHinge || optionIsDown || dragging != nil)
        HStack(spacing: 2) {
            Divider()
                .frame(height: 16)
                .padding(.horizontal, 3)
            // The buttons keep their place under the slider, so the bar does not change width.
            poses(bar)
                .opacity(showsHinge ? 0 : 1)
                .allowsHitTesting(!showsHinge)
                .accessibilityHidden(showsHinge)
                .overlay {
                    if showsHinge {
                        hingeSlider(bar)
                    }
                }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Posture")
        .onModifierKeysChanged(mask: .option) { _, keys in
            optionIsDown = keys.contains(.option)
        }
        .onChange(of: controlActiveState) { _, active in
            // Option let go while another window had the keyboard is never reported here.
            if active == .inactive { optionIsDown = false }
        }
    }

    private func poses(_ bar: PostureBarState) -> some View {
        HStack(spacing: 2) {
            ForEach(DevicePosture.presets, id: \.self) { preset in
                let isCurrent = bar.posture == preset
                Button {
                    mirror.fold(.posture(preset))
                } label: {
                    Label(PostureBarState.title(preset), systemImage: PostureBarState.symbol(preset, foldAxis: bar.foldAxis))
                }
                .buttonStyle(CapsuleIconButtonStyle(isOn: isCurrent))
                .disabled(!bar.presets.contains(preset))
                .help(bar.help(for: preset))
                .accessibilityAddTraits(isCurrent ? .isSelected : [])
            }
        }
    }

    /// How near an end of the slider a drag snaps to it, in degrees.
    static let snapDistance: Double = 10

    /// The hinge from closed to flat. The device follows the drag a whole degree at a time.
    private func hingeSlider(_ bar: PostureBarState) -> some View {
        let shown = dragging ?? bar.angle ?? 0
        return Slider(
            value: Binding(
                get: { shown },
                set: { degrees in
                    let whole = degrees.rounded()
                    guard whole != dragging else { return }
                    dragging = whole
                    mirror.fold(.hingeAngle(whole))
                }
            ),
            in: DevicePosture.hingeRange
        ) {
            Text("Hinge Angle")
        } onEditingChanged: { editing in
            guard !editing, let stopped = dragging else { return }
            dragging = nil
            // Let go next to an end, the hinge goes all the way: a device left a few degrees
            // from closed or flat settles on neither screen.
            if stopped < Self.snapDistance {
                mirror.fold(.posture(.closed))
            } else if stopped > DevicePosture.hingeRange.upperBound - Self.snapDistance {
                mirror.fold(.posture(.open))
            }
        }
        .labelsHidden()
        .controlSize(.small)
        .padding(.horizontal, 6)
        .help("Hinge angle, \(PostureBarState.angleText(shown))")
        .accessibilityValue(PostureBarState.angleText(shown))
    }
}

/// Device ▸ Posture on a foldable: the poses, with the current one checked. Xcode gives them no
/// keyboard shortcuts, so neither does Tether.
struct PostureMenu: View {
    let mirror: MirrorModel
    let state: PostureState
    let window: WindowState

    var body: some View {
        let bar = PostureBarState(
            state: state,
            display: mirror.activeDisplayName,
            pending: mirror.pendingFold,
            foldAxis: mirror.activeDisplay?.foldAxis ?? .vertical
        )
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
            if bar.angleSettable {
                Divider()
                HingeTimelineCommand(mirror: mirror, window: window)
            }
        }
        .disabled(!bar.isEnabled)
        .help(bar.help)
    }
}

/// Match the keyframe limits in the fold timeline tool. Validate every field before sending
/// any angles so a typo at the end never starts a partial sequence.
struct HingeTimeline {
    struct Step: Identifiable {
        let id = UUID()
        var milliseconds: String
        var degrees: String
    }

    static let limit = 32
    var steps = [
        Step(milliseconds: "0", degrees: "0"),
        Step(milliseconds: "1500", degrees: "90"),
        Step(milliseconds: "3000", degrees: "180"),
    ]

    var frames: [(milliseconds: Int, request: FoldRequest)]? {
        guard (2...Self.limit).contains(steps.count) else { return nil }
        var frames: [(milliseconds: Int, request: FoldRequest)] = []
        for step in steps {
            guard let time = Int(step.milliseconds), (0...60_000).contains(time),
                frames.last.map({ $0.milliseconds < time }) ?? (time == 0),
                let angle = Double(step.degrees.replacingOccurrences(of: ",", with: ".")),
                DevicePosture.hingeRange.contains(angle)
            else { return nil }
            frames.append((time, .hingeAngle(angle)))
        }
        return frames
    }

    var nextTime: Int? {
        guard steps.count < Self.limit, let last = frames?.last, last.milliseconds < 60_000 else { return nil }
        return min(last.milliseconds + 1500, 60_000)
    }

    mutating func append() {
        guard let nextTime else { return }
        let angle = frames?.last?.request.angle == 180 ? "0" : "180"
        steps.append(Step(milliseconds: String(nextTime), degrees: angle))
    }
}

struct HingeTimelineCommand: View {
    let mirror: MirrorModel
    let window: WindowState

    var body: some View {
        if mirror.isPlayingTimeline {
            Button("Stop Hinge Timeline") { mirror.stopTimeline() }
        } else {
            Button("Hinge Timeline…") { window.isEditingHingeTimeline = true }
                .disabled(window.showsDeviceCanvas)
        }
    }
}

struct HingeTimelineSheet: View {
    let mirror: MirrorModel
    @State private var timeline: HingeTimeline
    @Environment(\.dismiss) private var dismiss

    init(mirror: MirrorModel) {
        self.mirror = mirror
        _timeline = State(initialValue: mirror.hingeTimeline)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Hinge Timeline").font(.headline)
            Text("Set the time from the start in milliseconds and the angle from closed (0°) to flat (180°). A display switch may delay the next angle.")
                .foregroundStyle(.theme.secondaryText)
                .font(.callout)
                .fixedSize(horizontal: false, vertical: true)
            ScrollViewReader { scroll in
                ScrollView {
                    VStack(spacing: 8) {
                        ForEach($timeline.steps) { $step in
                            let id = step.id
                            let first = id == timeline.steps.first?.id
                            HStack {
                                TextField("Time", text: $step.milliseconds)
                                    .disabled(first)
                                    .accessibilityLabel("Milliseconds from start")
                                Text("ms").foregroundStyle(.theme.secondaryText)
                                TextField("Angle", text: $step.degrees)
                                    .accessibilityLabel("Hinge angle in degrees")
                                Text("°").foregroundStyle(.theme.secondaryText)
                                Button("Remove Angle", systemImage: "minus.circle") {
                                    timeline.steps.removeAll { $0.id == id }
                                }
                                .buttonStyle(.borderless)
                                .labelStyle(.iconOnly)
                                .disabled(first || timeline.steps.count <= 2)
                            }
                            .monospacedDigit()
                            .id(id)
                        }
                    }
                    .padding(4)
                }
                .frame(height: min(220, CGFloat(timeline.steps.count) * 36 + 8))
                .onChange(of: timeline.steps.count) { old, new in
                    if new > old, let id = timeline.steps.last?.id { scroll.scrollTo(id) }
                }
            }
            if timeline.frames == nil {
                Text("Times must increase up to 60,000 ms. Enter an angle from 0° to 180° for each time.")
                    .foregroundStyle(.theme.error)
                    .font(.callout)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack {
                Button("Add Angle", systemImage: "plus") { timeline.append() }
                    .disabled(timeline.nextTime == nil)
                    .help("Add up to 32 angles over one minute.")
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Play") {
                    mirror.playTimeline(timeline)
                    dismiss()
                }
                .disabled(timeline.frames == nil || !mirror.canFold(.hingeAngle(0)) || mirror.isPlayingTimeline)
                .keyboardShortcut(.defaultAction)
                .tint(ThemeStyle(.accent))
            }
        }
        .padding(20)
        .frame(width: 410)
    }
}
