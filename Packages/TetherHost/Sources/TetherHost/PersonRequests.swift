import Foundation
import TetherCore
import TetherPrompts

/// Something a device or an agent needs the person for, as a paired page shows it.
public struct PersonRequest: Identifiable, Equatable, Sendable {
    public enum Kind: String, Sendable {
        case passcode, unlock, biometric, account, purchase, turn
    }

    /// What the page may do about the passcode, when Tether can type it for this request.
    public struct PasscodeOffer: Equatable, Sendable {
        public enum Saved: Sendable {
            case none
            /// Not every browser may use it (`SavedPasscodeAccess`).
            case withoutTouchID
            /// Using it asks for a fingerprint at the Mac.
            case touchID
        }

        public var canRemember: Bool
        public var saved: Saved

        public init(canRemember: Bool, saved: Saved) {
            self.canRemember = canRemember
            self.saved = saved
        }
    }

    public let id: UUID
    public var deviceID: DeviceID?
    public var deviceName: String?
    public var kind: Kind
    public var title: String
    public var message: String
    /// The agent that asked. Nil for a prompt Tether saw on the device, which nobody asked for.
    public var askedBy: String?
    /// An agent waits for the answer; otherwise the request goes when the device's prompt goes.
    public var isWaiting: Bool
    /// Nil when Tether cannot type a passcode for this request.
    public var passcode: PasscodeOffer?
    /// A passcode is being entered for it now.
    public var isWorking: Bool

    public init(
        id: UUID, deviceID: DeviceID? = nil, deviceName: String? = nil, kind: Kind, title: String, message: String,
        askedBy: String? = nil, isWaiting: Bool, passcode: PasscodeOffer? = nil, isWorking: Bool = false
    ) {
        self.id = id
        self.deviceID = deviceID
        self.deviceName = deviceName
        self.kind = kind
        self.title = title
        self.message = message
        self.askedBy = askedBy
        self.isWaiting = isWaiting
        self.passcode = passcode
        self.isWorking = isWorking
    }
}

/// Where a host keeps what its devices need the person for, as `BrowserRequests` uses it.
public protocol PersonRequests: Sendable {
    /// Oldest first.
    func open() async -> [PersonRequest]
    /// Says so after each change of the list. Registered when this returns.
    func changes() -> AsyncStream<Void>
    func answer(_ id: UUID, with outcome: HandoffOutcome) async
    /// Types the passcode once. A request it worked for is answered as done.
    func enterPasscode(_ passcode: Passcode, for id: UUID, remembering: Bool) async -> DeviceAutomation.Outcome
    /// The same with the passcode saved on this Mac.
    ///
    /// - Parameters:
    ///   - client: Who asks. A Touch ID prompt names it.
    ///   - allowingWithoutTouchID: Whether they may use a passcode that needs no fingerprint. Asked
    ///     right before it is read.
    func useSavedPasscode(
        for id: UUID, by client: String, allowingWithoutTouchID: @escaping @Sendable () -> Bool
    ) async -> DeviceAutomation.Outcome
}

/// The short title a request shows.
public enum PersonRequestTitle {
    public static let yourTurn = "Your turn"
    static let passcode = "Passcode needed"
    static let unlock = "Unlock needed"
    static let faceID = "Face ID needed"
    static let touchID = "Touch ID needed"
    static let account = "Apple Account password needed"
    static let purchase = "Purchase needs you"

    /// The title of an agent's request.
    public static func of(_ request: HandoffRequest) -> String {
        switch request.reason {
        case .agentRequest: return yourTurn
        case .deviceLocked: return unlock
        case .authentication:
            // The reason does not say which kind; the agent's words usually do.
            let message = request.message
            if message.localizedCaseInsensitiveContains("passcode") { return passcode }
            if message.localizedCaseInsensitiveContains("Touch ID") { return touchID }
            return faceID
        }
    }

    /// The title of a prompt Tether saw on a device.
    public static func of(_ prompt: Prompt) -> String {
        switch prompt.kind {
        case .biometric:
            let text = [prompt.title, prompt.message].compactMap { $0 }.joined(separator: " ")
            return text.localizedCaseInsensitiveContains("Touch ID") ? touchID : faceID
        case .passcode: return passcode
        case .appleAccount: return account
        case .purchase: return purchase
        default: return yourTurn
        }
    }

    static func kind(_ title: String) -> PersonRequest.Kind {
        switch title {
        case passcode: .passcode
        case unlock: .unlock
        case faceID, touchID: .biometric
        case account: .account
        case purchase: .purchase
        default: .turn
        }
    }
}

// MARK: A host's list

extension PasscodePrompts {
    /// The passcode prompts on a host's list. One that took the passcode is answered as done, on the
    /// page and everywhere else the list shows.
    @MainActor
    public init(list: any PersonRequestList, unlockers: @escaping DeviceAutomation.UnlockerSource) {
        self.init(list: list) { await unlockers($0).map { PasscodeEntry(unlocker: $0) } }
    }

    @MainActor
    init(list: any PersonRequestList, entry: @escaping @Sendable (DeviceID) async -> PasscodeEntry?) {
        self.init(
            isShown: { await list.passcodePrompt(on: $0) != nil },
            answer: { passcode, device in
                guard let id = await list.passcodePrompt(on: device) else { return .noEntry }
                guard let entry = await entry(device) else { return .failed("Tether can’t type a passcode on this device.") }
                guard await list.beginEntering(id) != nil else {
                    return .failed("The device’s passcode is being entered already.")
                }
                let result = await entry.answerPrompt(with: passcode)
                switch result {
                case .accepted, .dismissed: await list.answer(id, with: .done)
                default: await list.endEntering(id)
                }
                return result
            }
        )
    }
}

/// One request on a host's list.
public struct OpenPersonRequest: Sendable {
    public var request: HandoffRequest
    public var title: String
    /// An agent asked and waits for the answer; otherwise Tether saw a prompt on the device.
    public var isWaiting: Bool
    /// A passcode is being entered for it from a page.
    public var isEntering: Bool

    public init(request: HandoffRequest, title: String, isWaiting: Bool, isEntering: Bool) {
        self.request = request
        self.title = title
        self.isWaiting = isWaiting
        self.isEntering = isEntering
    }
}

/// The list a host keeps: the app's handoff centre, or the one of `tether serve`.
@MainActor
public protocol PersonRequestList: AnyObject, Sendable {
    /// Oldest first.
    var openRequests: [OpenPersonRequest] { get }
    /// Says so after each change of the list. Registered when this returns.
    nonisolated func changes() -> AsyncStream<Void>
    /// Adds a request nobody waits for. Returns its id, for `withdraw`.
    @discardableResult func raise(_ request: HandoffRequest, title: String) -> UUID
    /// Removes a request that ended on its own. Does nothing when it is no longer there.
    func withdraw(_ id: UUID)
    func answer(_ id: UUID, with outcome: HandoffOutcome)
    /// Marks the request as having its passcode entered. Nil when it is gone or marked already.
    func beginEntering(_ id: UUID) -> HandoffRequest?
    func endEntering(_ id: UUID)
}

extension PersonRequestList {
    /// The request for a passcode prompt on the device's screen.
    func passcodePrompt(on device: DeviceID) -> UUID? {
        openRequests.map(\.request).first { $0.deviceID == device && DeviceAutomation.action(for: $0) == .passcodePrompt }?.id
    }
}

/// How a host types a passcode for a request.
public protocol RequestPasscodes: Sendable {
    func offer(for device: DeviceDescriptor) async -> PersonRequest.PasscodeOffer
    /// Types the passcode once, and keeps it when asked, but only after the device took it.
    func enter(
        _ passcode: Passcode, for action: DeviceAutomation.Action, on device: DeviceDescriptor, remembering: Bool
    ) async -> DeviceAutomation.Outcome
    /// Types the saved passcode once.
    ///
    /// - Parameters:
    ///   - client: The page that asks. Nil for the person at this Mac.
    ///   - allowingWithoutTouchID: Whether they may use a passcode that needs no fingerprint. Asked
    ///     right before it is read.
    func useSaved(
        for action: DeviceAutomation.Action, on device: DeviceDescriptor, by client: String?,
        allowingWithoutTouchID: @escaping @Sendable () -> Bool
    ) async -> DeviceAutomation.Outcome
}

/// The passcodes the app keeps: Automation's, and where it has none for a device, the one of the
/// mirror's Unlock keypad.
public struct AutomationPasscodes: RequestPasscodes {
    private let automation: DeviceAutomation
    private let keypad: (any RequestPasscodes)?

    /// - Parameter keypad: Nil in a build whose keypad keeps none.
    public init(automation: DeviceAutomation, keypad: (any RequestPasscodes)? = nil) {
        self.automation = automation
        self.keypad = keypad
    }

    public func offer(for device: DeviceDescriptor) async -> PersonRequest.PasscodeOffer {
        if automation.hasPasscode(for: device.id) { return .init(canRemember: true, saved: .withoutTouchID) }
        let saved = await keypad?.offer(for: device).saved ?? .none
        // One behind Touch ID gets no copy beside it that opens without.
        return .init(canRemember: saved != .touchID, saved: saved)
    }

    public func enter(
        _ passcode: Passcode, for action: DeviceAutomation.Action, on device: DeviceDescriptor, remembering: Bool
    ) async -> DeviceAutomation.Outcome {
        await automation.perform(action, with: passcode, on: device.id, savingAs: remembering ? device.name : nil)
    }

    public func useSaved(
        for action: DeviceAutomation.Action, on device: DeviceDescriptor, by client: String?,
        allowingWithoutTouchID: @escaping @Sendable () -> Bool
    ) async -> DeviceAutomation.Outcome {
        guard automation.hasPasscode(for: device.id) else {
            return await keypad?.useSaved(for: action, on: device, by: client, allowingWithoutTouchID: allowingWithoutTouchID) ?? .noPasscode
        }
        guard allowingWithoutTouchID() else { return .failed(BrowserRequests.savedNotAllowed) }
        // Whoever is at a page may be far from the device: a passcode that may be wrong stays untyped.
        return await automation.perform(action, on: device.id, isPersonAsking: client == nil)
    }
}

/// A host's list and its passcodes, for the paired pages.
public struct HostPersonRequests: PersonRequests {
    private let registry: DeviceRegistry
    private let list: any PersonRequestList
    private let passcodes: any RequestPasscodes

    public init(registry: DeviceRegistry, list: any PersonRequestList, passcodes: any RequestPasscodes) {
        self.registry = registry
        self.list = list
        self.passcodes = passcodes
    }

    /// What Tether can type for the request: the passcode into the system's prompt, or on an Android
    /// emulator's lock screen. A locked iPhone or iPad has the page's own keypad.
    static func action(for request: HandoffRequest, on device: DeviceDescriptor) -> DeviceAutomation.Action? {
        let isEmulator = device.kind == .emulator && device.platform == .android
        let isPhone = device.kind == .physical && (device.platform == .iOS || device.platform == .iPadOS)
        switch DeviceAutomation.action(for: request) {
        case .passcodePrompt where isEmulator || isPhone: return .passcodePrompt
        case .unlock where isEmulator: return .unlock
        default: return nil
        }
    }

    private func device(of request: HandoffRequest) async -> DeviceDescriptor? {
        guard let id = request.deviceID else { return nil }
        return await registry.devices().first { $0.id == id }
    }

    public func open() async -> [PersonRequest] {
        var requests: [PersonRequest] = []
        for entry in await list.openRequests {
            let request = entry.request
            let device = await device(of: request)
            var offer: PersonRequest.PasscodeOffer?
            if let device, Self.action(for: request, on: device) != nil { offer = await passcodes.offer(for: device) }
            requests.append(PersonRequest(
                id: request.id, deviceID: request.deviceID, deviceName: device?.name, kind: PersonRequestTitle.kind(entry.title),
                title: entry.title, message: request.message, askedBy: entry.isWaiting ? request.client?.name : nil,
                isWaiting: entry.isWaiting, passcode: offer, isWorking: entry.isEntering
            ))
        }
        return requests
    }

    public func changes() -> AsyncStream<Void> { list.changes() }

    public func answer(_ id: UUID, with outcome: HandoffOutcome) async { await list.answer(id, with: outcome) }

    public func enterPasscode(_ passcode: Passcode, for id: UUID, remembering: Bool) async -> DeviceAutomation.Outcome {
        await entering(id) { await passcodes.enter(passcode, for: $0, on: $1, remembering: remembering) }
    }

    public func useSavedPasscode(
        for id: UUID, by client: String, allowingWithoutTouchID: @escaping @Sendable () -> Bool
    ) async -> DeviceAutomation.Outcome {
        await entering(id) { await passcodes.useSaved(for: $0, on: $1, by: client, allowingWithoutTouchID: allowingWithoutTouchID) }
    }

    private func entering(
        _ id: UUID, _ body: (DeviceAutomation.Action, DeviceDescriptor) async -> DeviceAutomation.Outcome
    ) async -> DeviceAutomation.Outcome {
        guard let request = await list.beginEntering(id) else {
            return .failed("This request has gone, or its passcode is being entered already.")
        }
        var outcome = DeviceAutomation.Outcome.unsupported
        if let device = await device(of: request), let action = Self.action(for: request, on: device) {
            PersonInput.shared.note(device.id)
            outcome = await body(action, device)
        }
        if outcome == .done || outcome == .doneNotSaved {
            await list.answer(id, with: .done)
        } else {
            await list.endEntering(id)
        }
        return outcome
    }
}
