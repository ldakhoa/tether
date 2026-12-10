/// Something that reaches an Android emulator from outside: a call or a text message.
public enum EmulatorEvent: Hashable, Sendable {
    /// A call from `number` starts ringing.
    case incomingCall(number: String)
    /// The call from `number` ends.
    case endCall(number: String)
    /// A text message from `number` arrives.
    case incomingSMS(number: String, text: String)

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

    /// Whether the number, and the message if there is one, are within what an emulator takes.
    public var isValid: Bool {
        switch self {
        case .incomingCall(let number), .endCall(let number): Self.isPhoneNumber(number)
        case .incomingSMS(let number, let text): Self.isPhoneNumber(number) && Self.isMessageText(text)
        }
    }
}
