/// What a backend read of a device or its image, for a fleet to choose devices by. A fact that was
/// not read is left empty: it is never filled in from a guess such as the device's name.
public struct DeviceFacts: Hashable, Sendable, Codable {
    /// The words a fleet uses for the shape of a device.
    public enum Form: String, Hashable, Sendable, Codable {
        case phone, tablet, foldable, watch, tv, headset
    }

    /// A simulator's device type identifier, or an emulator's hardware profile ("pixel_9").
    public var deviceType: String?
    /// The maker an emulator's configuration names.
    public var maker: String?
    public var form: Form?
    /// The architectures the device runs code for, its own first.
    public var architectures: [String]
    /// What a running Android guest says draws its screen.
    public var renderer: String?
    /// Whether the device draws with this Mac's graphics processor through Metal, as simulators do.
    public var metal: Bool

    public init(
        deviceType: String? = nil, maker: String? = nil, form: Form? = nil, architectures: [String] = [],
        renderer: String? = nil, metal: Bool = false
    ) {
        self.deviceType = deviceType
        self.maker = maker
        self.form = form
        self.architectures = architectures
        self.renderer = renderer
        self.metal = metal
    }
}
