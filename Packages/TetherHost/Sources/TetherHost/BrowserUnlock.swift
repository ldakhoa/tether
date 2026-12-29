import Foundation
import TetherCore
import TetherRemoteHost

/// Unlocking a real iPhone or iPad from a paired page, in two ways: the page's own keypad, with the
/// passcodes saved on this Mac, and a request to the person at the Mac.
///
/// The page never gets a saved passcode, and a copy that opens without Touch ID is used only for a
/// browser that may (`SavedPasscodeAccess`). A code typed on the page is sent to the device once and
/// appears in no message, record or error here.
public struct BrowserUnlock: Sendable {
    /// Asks the person at the Mac. Takes no arguments: the page cannot supply the prompt's text, a
    /// passcode or another device.
    static let request = "request_unlock"
    static let keypad = RemoteToolLimits.passcodeKeypad

    private let registry: DeviceRegistry
    private let person: (any HandoffProvider)?
    private let unlock: (any DeviceUnlockProvider)?
    private let access: SavedPasscodeAccess

    /// - Parameters:
    ///   - person: Asked by `request_unlock`. Nil: the page cannot ask.
    ///   - unlock: Serves the page's keypad. Nil: the page has none.
    ///   - access: The browsers that may use a passcode saved without Touch ID. Asked for each use,
    ///     so that taking it back counts at once.
    public init(
        registry: DeviceRegistry, person: (any HandoffProvider)?, unlock: (any DeviceUnlockProvider)? = nil,
        access: SavedPasscodeAccess = SavedPasscodeAccess()
    ) {
        self.registry = registry
        self.person = person
        self.unlock = unlock
        self.access = access
    }

    func tools(attended: Bool) -> [RemoteTool] {
        (attended && person != nil ? [RemoteTool(name: Self.request, title: "Request Unlock")] : [])
            + (unlock != nil ? [RemoteTool(name: Self.keypad, title: "Unlock")] : [])
    }

    var askingTools: Set<String> { person == nil ? [] : [Self.request] }

    private func device(of call: RemoteToolCall) async -> DeviceDescriptor? {
        guard !call.deviceID.isEmpty, let device = await registry.devices().first(where: { $0.id.rawValue == call.deviceID }),
              device.kind == .physical, device.isBooted, device.platform == .iOS || device.platform == .iPadOS
        else { return nil }
        return device
    }

    // MARK: Asking the person at the Mac

    func requestUnlock(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        guard let person else { throw RemoteToolRefusal("Nobody is available to unlock this device.") }
        guard call.argumentsJSON.wholeMatch(of: /[ \t\r\n]*\{[ \t\r\n]*\}[ \t\r\n]*/) != nil, let device = await device(of: call)
        else { throw RemoteToolRefusal("Choose a connected iPhone or iPad to request an unlock.") }
        try Task.checkCancellation()
        let outcome = await person.requestUser(HandoffRequest(
            client: AgentClient(name: "Paired browser"), deviceID: device.id, reason: .deviceLocked,
            message: "Please unlock this device for the paired browser."
        ))
        switch outcome {
        case .done: return RemoteToolOutput(text: "Handoff completed. Check the device screen.")
        case .declined: throw RemoteToolRefusal("The person declined the unlock request.")
        case .cancelled: throw RemoteToolRefusal("The unlock request ended without an answer.")
        }
    }

    // MARK: The page's keypad

    /// What the page asks for. Read by hand, so that a refusal never repeats an argument.
    enum Action: Equatable {
        case status, open, saved, forget
        case press([LockScreenKey])
        case enter(Passcode, PasscodeMemory)

        static let mostKeys = 32

        init?(json: String) {
            guard let object = try? JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any],
                  let name = object["action"] as? String else { return nil }
            let extra = Set(object.keys).subtracting(["action"])
            switch name {
            case "status" where extra.isEmpty: self = .status
            case "open" where extra.isEmpty: self = .open
            case "saved" where extra.isEmpty: self = .saved
            case "forget" where extra.isEmpty: self = .forget
            case "press" where extra == ["keys"]:
                guard let names = object["keys"] as? [String], (1...Self.mostKeys).contains(names.count) else { return nil }
                let keys = names.compactMap(Self.key)
                guard keys.count == names.count else { return nil }
                self = .press(keys)
            case "enter" where extra.isSubset(of: ["code", "remember"]):
                guard let text = object["code"] as? String, let code = Passcode(text), code.isTypeableOnLockScreen
                else { return nil }
                switch object["remember"] {
                case nil: self = .enter(code, .no)
                case let value as String:
                    guard let memory = PasscodeMemory(rawValue: value), memory != .no else { return nil }
                    self = .enter(code, memory)
                default: return nil
                }
            default: return nil
            }
        }

        private static func key(_ name: String) -> LockScreenKey? {
            switch name {
            case "delete": .delete
            case "return": .submit
            default: name.count == 1 && name.first?.isASCII == true ? Int(name).map(LockScreenKey.digit) : nil
            }
        }
    }

    private enum Result: String, Encodable {
        case ready, sent, unlocked
        case unlockedNotSaved = "unlocked_not_saved"
        case stillLocked = "still_locked"
    }

    private struct Reply: Encodable {
        let result: Result
        let status: DeviceUnlockStatus
        let savedAllowed: Bool
        var message: String?

        private enum Key: String, CodingKey {
            case result, locked, saved, message
            case touchIDAvailable = "touch_id_available"
            case savedAllowed = "saved_allowed"
        }

        func encode(to encoder: any Encoder) throws {
            var container = encoder.container(keyedBy: Key.self)
            try container.encode(result, forKey: .result)
            // Null, not left out, when the device does not say.
            try container.encode(status.isLocked, forKey: .locked)
            try container.encode(status.saved.rawValue, forKey: .saved)
            try container.encode(status.isTouchIDAvailable, forKey: .touchIDAvailable)
            try container.encode(savedAllowed, forKey: .savedAllowed)
            try container.encodeIfPresent(message, forKey: .message)
        }
    }

    func pressKeypad(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        guard let unlock else { throw RemoteToolRefusal("This Tether can’t unlock devices from the browser.") }
        guard let device = await device(of: call) else { throw RemoteToolRefusal("Choose a connected iPhone or iPad to unlock.") }
        guard let action = Action(json: call.argumentsJSON) else { throw RemoteToolRefusal("The keypad request is not valid.") }
        try Task.checkCancellation()
        let isAllowed: @Sendable () -> Bool = { access.allows(call.clientID, on: device.id) }
        do {
            switch action {
            case .status:
                return try await reply(.ready, for: device, isAllowed: isAllowed(), fresh: true)
            case .open:
                PersonInput.shared.note(device.id)
                try await unlock.openKeypad(on: device.id, by: call.clientID)
                return try await reply(.ready, for: device, isAllowed: isAllowed())
            case .press(let keys):
                PersonInput.shared.note(device.id)
                try await unlock.pressKeys(keys, on: device.id, by: call.clientID)
                return try await reply(.sent, for: device, isAllowed: isAllowed())
            case .forget:
                try await unlock.forgetPasscode(of: device.id)
                return try await reply(.ready, for: device, isAllowed: isAllowed())
            case .enter(let code, let memory):
                PersonInput.shared.note(device.id)
                let outcome = await unlock.enterPasscode(code, on: device.id, remembering: memory)
                if memory == .withoutTouchID, outcome == .unlocked { access.grant(call.clientID, on: device.id) }
                return try await report(outcome, for: device, isAllowed: isAllowed())
            case .saved:
                if !isAllowed(), await unlock.unlockStatus(of: device.id, fresh: false).saved == .withoutTouchID {
                    throw RemoteToolRefusal(BrowserRequests.savedNotAllowed)
                }
                PersonInput.shared.note(device.id)
                return try await report(await unlock.useSavedPasscode(
                    on: device.id, for: call.clientName, allowingWithoutTouchID: isAllowed
                ), for: device, isAllowed: isAllowed())
            }
        } catch let error as DeviceUnlockError {
            throw RemoteToolRefusal(error.message, code: error.isBusy ? .busy : .failed)
        }
    }

    // Not another `reply`: both enums have an `unlocked`, and it would call itself for ever.
    private func report(_ outcome: DeviceUnlockOutcome, for device: DeviceDescriptor, isAllowed: Bool) async throws -> RemoteToolOutput {
        switch outcome {
        case .unlocked: try await reply(.unlocked, for: device, isAllowed: isAllowed)
        case .unlockedNotSaved:
            try await reply(.unlockedNotSaved, for: device, isAllowed: isAllowed, message: "Unlocked, but the passcode was not saved.")
        case .stillLocked: try await reply(.stillLocked, for: device, isAllowed: isAllowed)
        case .cancelled: throw RemoteToolRefusal("Touch ID was cancelled at the Mac.")
        case .failed(let message): throw RemoteToolRefusal(message)
        }
    }

    private func reply(
        _ result: Result, for device: DeviceDescriptor, isAllowed: Bool, fresh: Bool = false, message: String? = nil
    ) async throws -> RemoteToolOutput {
        guard var status = await unlock?.unlockStatus(of: device.id, fresh: fresh), status.canUnlock else {
            throw RemoteToolRefusal("Tether can’t type on this device’s lock screen. Set up control of the device on the Mac first.")
        }
        // The device has just said so; its last reading may be older.
        switch result {
        case .unlocked, .unlockedNotSaved: status.isLocked = false
        case .stillLocked: status.isLocked = true
        case .ready, .sent: break
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = .sortedKeys
        let data = try encoder.encode(Reply(result: result, status: status, savedAllowed: isAllowed, message: message))
        return RemoteToolOutput(text: String(decoding: data, as: UTF8.self))
    }
}
