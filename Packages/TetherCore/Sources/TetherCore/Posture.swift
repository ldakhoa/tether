import Foundation

/// How a foldable device is folded.
///
/// An iPhone Duo has a cover display that is lit when it is closed, and an inner display that is
/// lit when it is open. `halfOpen` is the "book" pose: the inner display stays lit and apps may
/// lay out around the hinge.
public enum DevicePosture: String, Hashable, Sendable, Codable, CaseIterable {
    case closed
    case halfOpen = "half_open"
    case open
    /// The device did not say, or it is between poses.
    case unknown
}

/// What a foldable session knows about its posture, for the toolbar and the agent.
public struct PostureState: Hashable, Sendable, Codable {
    /// The posture now, as far as the backend can tell.
    public var posture: DevicePosture
    /// Which postures `setPosture(_:)` accepts. Empty means the posture is read-only.
    public var settable: Set<DevicePosture>
    /// Why the posture cannot be set, when `settable` is empty. Shown to people and agents.
    public var unsupportedReason: String?

    public init(posture: DevicePosture, settable: Set<DevicePosture> = [], unsupportedReason: String? = nil) {
        self.posture = posture
        self.settable = settable
        self.unsupportedReason = unsupportedReason
    }
}

/// Which of a device's displays is shown, for a device with more than one built in.
public struct ActiveDisplay: Hashable, Sendable, Codable {
    /// The backend's identifier for the display (a simulator screen ID).
    public var id: Int
    /// A short name for people, such as "Cover" or "Inner".
    public var name: String
    public var info: DisplayInfo

    public init(id: Int, name: String, info: DisplayInfo) {
        self.id = id
        self.name = name
        self.info = info
    }
}
