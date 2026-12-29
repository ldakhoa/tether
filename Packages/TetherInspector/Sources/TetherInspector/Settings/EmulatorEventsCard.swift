import Observation
import SwiftUI
import TetherCore

/// The fields and actions of the Calls and Messages card: a call or a text message that reaches
/// an Android emulator.
@Observable @MainActor
public final class EmulatorEventsModel {
    @ObservationIgnored private let session: any DeviceSession

    /// The number the call or message comes from, as typed.
    public var number = ""
    public var message = ""
    public private(set) var isSending = false
    /// What the last action did.
    public private(set) var status: String?
    public private(set) var errorMessage: String?

    public init(session: any DeviceSession) {
        self.session = session
    }

    private var typedNumber: String { number.trimmingCharacters(in: .whitespaces) }
    /// The message with the line endings a pasted text may carry made plain newlines.
    private var typedMessage: String {
        message.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
    }

    public var canCall: Bool { !isSending && EmulatorEvent.isPhoneNumber(typedNumber) }
    public var canSendMessage: Bool { canCall && EmulatorEvent.isMessageText(typedMessage) }

    /// Why the buttons are disabled, once something has been typed that they cannot send.
    public var validationMessage: String? {
        if !typedNumber.isEmpty, !EmulatorEvent.isPhoneNumber(typedNumber) {
            return "A number is up to 15 digits, with an optional + first."
        }
        if typedMessage.utf16.count > EmulatorEvent.maximumMessageLength {
            return "A message holds up to \(EmulatorEvent.maximumMessageLength) characters."
        }
        if !typedMessage.isEmpty, !EmulatorEvent.isMessageText(typedMessage) {
            return "Remove tabs and other control characters from the message."
        }
        return nil
    }

    public func ring() async {
        guard canCall else { return }
        let number = typedNumber
        await send(.incomingCall(number: number), done: "Ringing from \(number).")
    }

    public func endCall() async {
        guard canCall else { return }
        await send(.endCall(number: typedNumber), done: "Ended the call.")
    }

    public func sendMessage() async {
        guard canSendMessage else { return }
        let number = typedNumber
        await send(.incomingSMS(number: number, text: typedMessage), done: "Delivered from \(number).")
    }

    private func send(_ event: EmulatorEvent, done: String) async {
        isSending = true
        status = nil
        errorMessage = nil
        defer { isSending = false }
        do {
            PersonInput.shared.note(session.device.id)
            try await session.send(event)
            status = done
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}

struct EmulatorEventsCard: View {
    @Bindable var model: EmulatorEventsModel

    var body: some View {
        InspectorCard("Calls and Messages") {
            InspectorRow("From", systemImage: "number") {
                TextField("Number", text: $model.number, prompt: Text("5550100"))
                    .labelsHidden()
                    .textFieldStyle(.roundedBorder)
                    .multilineTextAlignment(.trailing)
                    .frame(minWidth: 90, maxWidth: 150)
                    .accessibilityLabel("Number")
            }
            RowDivider()
            InspectorRow("Call", systemImage: "phone.arrow.down.left") {
                Button("Ring") { Task { await model.ring() } }
                    .disabled(!model.canCall)
                Button("End") { Task { await model.endCall() } }
                    .disabled(!model.canCall)
            }
            RowDivider()
            VStack(alignment: .leading, spacing: 8) {
                TextField("Message", text: $model.message, prompt: Text("Your code is 123456."), axis: .vertical)
                    .labelsHidden()
                    .textFieldStyle(.roundedBorder)
                    .lineLimit(2...5)
                    .accessibilityLabel("Message")
                HStack(alignment: .firstTextBaseline) {
                    note
                    Spacer(minLength: 8)
                    Button("Send SMS") { Task { await model.sendMessage() } }
                        .disabled(!model.canSendMessage)
                }
            }
            .padding(.vertical, 10)
        }
    }

    @ViewBuilder
    private var note: some View {
        if let problem = model.errorMessage ?? model.validationMessage {
            Text(problem)
                .font(.caption)
                .foregroundStyle(.red)
                .fixedSize(horizontal: false, vertical: true)
        } else if let status = model.status {
            Text(status)
                .font(.caption)
                .foregroundStyle(.secondary)
        }
    }
}
