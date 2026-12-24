import TetherCore

/// What a Mac says about the devices it offers a hub: its own statement, made by whoever runs it. A
/// hub shows it and matches requests against it, and checks and bounds it again.
public struct MacStatement: Sendable, Equatable {
    /// On every device.
    public var tags: [String] = []
    /// Also on simulators.
    public var simulatorTags: [String] = []
    /// Also on Android emulators.
    public var emulatorTags: [String] = []
    /// The service tiers a simulator start may ask for.
    public var acceptedTiers = Set(SimulatorServiceTier.Name.allCases)
    /// Whether the start of an Android emulator may ask for one of them too.
    public var emulatorTiers = false
    /// Whether anyone may open a live view.
    public var allowsWatching = true

    public init() {}

    /// The most tags one list holds.
    public static let maxTags = 16

    /// A lowercase letter or digit, then letters, digits, `.`, `_` or `-`; 32 characters at most.
    public static func isTag(_ text: String) -> Bool {
        let letters = "abcdefghijklmnopqrstuvwxyz0123456789"
        guard text != "none", text.utf8.count <= 32, let first = text.first, letters.contains(first) else { return false }
        return text.allSatisfy { letters.contains($0) || "._-".contains($0) }
    }

    func tags(of kind: DeviceKind) -> [String] {
        let more = switch kind {
        case .simulator: simulatorTags
        case .emulator: emulatorTags
        case .physical: [String]()
        }
        return Set(tags + more).sorted()
    }
}
