/// Something that reaches an Android emulator from outside: a call, a text message or a finger on
/// its fingerprint sensor.
public enum EmulatorEvent: Hashable, Sendable {
    /// A call from `number` starts ringing.
    case incomingCall(number: String)
    /// The call from `number` ends.
    case endCall(number: String)
    /// A text message from `number` arrives.
    case incomingSMS(number: String, text: String)
    /// A finger, numbered from 1, rests on the fingerprint sensor and lifts again.
    case fingerprintTouch(finger: Int)

    /// The highest finger number the sensor takes; the first is 1.
    public static let maximumFinger = 10
    /// The digits of the longest phone number accepted, as in the international numbering plan.
    public static let maximumNumberDigits = 15
    /// The longest message, in UTF-16 code units, which is how a text message counts characters.
    public static let maximumMessageLength = 500

    /// Whether `number` is an optional "+" followed by 1 to 15 digits.
    public static func isPhoneNumber(_ number: String) -> Bool {
        var digits = number.unicodeScalars[...]
        if digits.first == "+" { digits = digits.dropFirst() }
        return (1...maximumNumberDigits).contains(digits.count) && digits.allSatisfy { ("0"..."9").contains($0) }
    }

    /// Whether `text` is 1 to 500 characters with no control characters other than newlines.
    public static func isMessageText(_ text: String) -> Bool {
        !text.isEmpty && text.utf16.count <= maximumMessageLength
            && text.unicodeScalars.allSatisfy { $0 == "\n" || $0.properties.generalCategory != .control }
    }

    /// What a device that cannot take this event lacks, for the "does not support" message.
    public var unsupportedFeature: String {
        switch self {
        case .fingerprintTouch: "touching a fingerprint sensor, which only an Android emulator allows"
        case .incomingCall, .endCall, .incomingSMS: "incoming calls and messages, which only an Android emulator takes"
        }
    }

    /// Whether the number, the message or the finger is within what an emulator takes.
    public var isValid: Bool {
        switch self {
        case .incomingCall(let number), .endCall(let number): Self.isPhoneNumber(number)
        case .incomingSMS(let number, let text): Self.isPhoneNumber(number) && Self.isMessageText(text)
        case .fingerprintTouch(let finger): (1...Self.maximumFinger).contains(finger)
        }
    }
}
