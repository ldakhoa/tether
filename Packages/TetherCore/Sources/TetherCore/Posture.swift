import Foundation

/// How a foldable device is folded.
///
/// An iPhone Duo has a cover display that is lit when it is closed, and an inner display that is
/// lit when it is open. `halfOpen` is Xcode's "Partially Open" pose: the inner display stays lit
/// and apps may lay out around the hinge.
public enum DevicePosture: String, Hashable, Sendable, Codable, CaseIterable {
    case closed
    case halfOpen = "half_open"
    case open
    /// The device did not say, or it is between poses.
    case unknown

    /// The postures a person or an agent can ask for, in the order Xcode offers them.
    public static let presets: [DevicePosture] = [.closed, .halfOpen, .open]

    /// The hinge angle of Xcode's preset for this posture: closed 0°, partially open 130°, open
    /// 180°.
    public var presetAngle: Double? {
        switch self {
        case .closed: 0
        case .halfOpen: 130
        case .open: Self.hingeRange.upperBound
        case .unknown: nil
        }
    }

    /// The hinge opens from 0° (closed) to 180° (flat).
    public static let hingeRange: ClosedRange<Double> = 0...180

    /// The posture a hinge angle reads as: closed up to 5°, open from 175°.
    public init(hingeAngle degrees: Double) {
        if degrees <= 5 {
            self = .closed
        } else if degrees >= 175 {
            self = .open
        } else {
            self = .halfOpen
        }
    }

    /// Asked to open past this many degrees, a foldable is shown from its inner display.
    public static let innerDisplayOpening: Double = 40
    /// Asked to close below this many degrees, a foldable is shown from its cover display.
    public static let coverDisplayClosing: Double = 20

    /// Whether a foldable asked for `degrees` is shown from its inner display rather than its
    /// cover, Xcode's Device Hub's way: past `innerDisplayOpening` it is the inner display, below
    /// `coverDisplayClosing` the cover, and in between whichever was shown already
    /// (`showingInner`), so a hinge held near either angle does not flip between the two.
    public static func showsInnerDisplay(hingeAngle degrees: Double, showingInner: Bool) -> Bool {
        if degrees >= innerDisplayOpening { return true }
        if degrees <= coverDisplayClosing { return false }
        return showingInner
    }
}

/// What a person or an agent asks a foldable to do.
public enum FoldRequest: Hashable, Sendable {
    case posture(DevicePosture)
    /// Degrees within `DevicePosture.hingeRange`.
    case hingeAngle(Double)

    /// The angle the hinge is sent to; nil for `.posture(.unknown)`.
    public var angle: Double? {
        switch self {
        case .posture(let posture): posture.presetAngle
        case .hingeAngle(let degrees): min(max(degrees, DevicePosture.hingeRange.lowerBound), DevicePosture.hingeRange.upperBound)
        }
    }
}

/// What a foldable session knows about its posture, for the toolbar and the agent.
public struct PostureState: Hashable, Sendable, Codable {
    /// The posture now, as far as the backend can tell.
    public var posture: DevicePosture
    /// Which postures `fold(.posture(_:))` accepts. Empty means the posture is read-only.
    public var settable: Set<DevicePosture>
    /// Why the posture cannot be set, when `settable` is empty. Shown to people and agents.
    public var unsupportedReason: String?
    /// The hinge angle in degrees (0 closed, 180 flat), when the backend knows it.
    public var hingeAngle: Double?
    /// Whether `fold(.hingeAngle(_:))` takes any angle in `DevicePosture.hingeRange`.
    public var angleSettable: Bool

    public init(
        posture: DevicePosture, settable: Set<DevicePosture> = [], unsupportedReason: String? = nil,
        hingeAngle: Double? = nil, angleSettable: Bool = false
    ) {
        self.posture = posture
        self.settable = settable
        self.unsupportedReason = unsupportedReason
        self.hingeAngle = hingeAngle
        self.angleSettable = angleSettable
    }
}

/// Which way a foldable's hinge runs in the inner display's native orientation.
public enum FoldAxis: String, Hashable, Sendable, Codable, CaseIterable {
    /// Hinge runs left-to-right across the display's middle (a clamshell/flip foldable, or an
    /// iPhone Duo whose inner framebuffer lies rotated a quarter turn).
    case horizontal
    /// Hinge runs top-to-bottom down the display's middle (a book-style foldable such as Pixel
    /// Fold or Galaxy Z Fold whose inner framebuffer is upright).
    case vertical
}

/// Which of a device's displays is shown, for a device with more than one built in.
public struct ActiveDisplay: Hashable, Sendable, Codable {
    /// The backend's identifier for the display (a simulator screen ID or Android display ID).
    public var id: Int
    /// A short name for people, such as "Cover" or "Inner".
    public var name: String
    public var info: DisplayInfo
    /// Which way the hinge runs when this display is the folding inner screen; nil uses the
    /// device's default axis.
    public var foldAxis: FoldAxis?
    /// True when this display is the outer cover screen of a foldable, false for the folding inner
    /// screen, nil when unspecified (inferred from screen size or name).
    public var isCover: Bool?

    public init(id: Int, name: String, info: DisplayInfo, foldAxis: FoldAxis? = nil, isCover: Bool? = nil) {
        self.id = id
        self.name = name
        self.info = info
        self.foldAxis = foldAxis
        self.isCover = isCover
    }
}
