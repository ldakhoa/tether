/// Who or what uses a device, as the person at the Mac is told, and which use it is.
public struct DeviceUse: Sendable, Equatable {
    /// To follow the device's name: "held by an agent".
    public let text: String
    /// Names this one use: another holder has another id, and so has the same one's next session.
    /// It opens nothing, so it can be told to whoever sees the text.
    public let id: String

    public init(_ text: String, id: String) {
        self.text = text
        self.id = id
    }
}
