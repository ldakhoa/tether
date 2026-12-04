import Foundation
import TetherCore
internal import TetherCoreFFI
import TetherPrompts

/// A `PromptRecognizer` over each device's shared session, as the core's prompt host for the
/// `get_alert` and `handle_alert` tools. Recognising, picking the button, tapping and confirming
/// from fresh trees is `PromptResponder`'s work; this maps what it finds and throws into the
/// records and errors the core understands.
final class PromptsAdapter: FfiPromptHost {
    typealias Sessions = @Sendable (DeviceID) async throws -> any DeviceSession

    private let recognizer: PromptRecognizer
    private let settleTimeout: Duration
    private let checkInterval: Duration
    private let sessions: Sessions

    init(
        _ recognizer: PromptRecognizer, settleTimeout: Duration = .seconds(3),
        checkInterval: Duration = .milliseconds(300), sessions: @escaping Sessions
    ) {
        self.recognizer = recognizer
        self.settleTimeout = settleTimeout
        self.checkInterval = checkInterval
        self.sessions = sessions
    }

    /// Reads each device's session from the registry.
    convenience init(_ recognizer: PromptRecognizer, registry: DeviceRegistry) {
        self.init(recognizer) { try await registry.session(for: $0) }
    }

    func current(deviceId: String) async throws -> FfiPrompt? {
        try await prompts { try await responder(for: deviceId).current().map(FfiPrompt.init) }
    }

    func answer(deviceId: String, choice: String) async throws -> FfiPromptAnswer {
        try await prompts {
            let answer = try await responder(for: deviceId).answer(PromptChoice(choice))
            return FfiPromptAnswer(
                prompt: FfiPrompt(answer.prompt), button: FfiPromptButton(answer.button),
                next: answer.next.map(FfiPrompt.init))
        }
    }

    private func responder(for deviceId: String) async throws -> PromptResponder {
        let session = try await sessions(DeviceID(deviceId))
        guard session.capabilities.contains(.uiTree) else {
            throw DeviceError.unsupported("reading the accessibility tree")
        }
        return PromptResponder(
            session: session, recognizer: recognizer, settleTimeout: settleTimeout, checkInterval: checkInterval)
    }
}

/// Runs a prompt call, turning what it throws into the error the core understands.
private func prompts<T>(_ body: () async throws -> T) async throws -> T {
    do {
        return try await body()
    } catch let error as PromptError {
        switch error {
        case .noPrompt: throw FfiPromptError.NoPrompt
        case .needsPerson(let prompt): throw FfiPromptError.NeedsPerson(prompt: FfiPrompt(prompt))
        case .noMatchingButton(let choice, let prompt):
            throw FfiPromptError.NoMatchingButton(choice: choice.text, prompt: FfiPrompt(prompt))
        case .ambiguous(let choice, let prompt):
            throw FfiPromptError.Ambiguous(choice: choice.text, prompt: FfiPrompt(prompt))
        case .stillShowing(let prompt): throw FfiPromptError.StillShowing(prompt: FfiPrompt(prompt))
        }
    } catch is CancellationError {
        throw FfiPromptError.Cancelled
    } catch let error as DeviceError {
        let message = error.localizedDescription
        if case .unsupported = error { throw FfiPromptError.Unsupported(message: message) }
        throw FfiPromptError.Failed(message: message)
    } catch let error as FfiPromptError {
        throw error
    } catch {
        throw FfiPromptError.Failed(message: error.localizedDescription)
    }
}

extension PromptChoice {
    /// The text an agent would give to name this choice, for error messages.
    fileprivate var text: String {
        switch self {
        case .accept: "accept"
        case .dismiss: "dismiss"
        case .button(let label): label
        case .role(let role): role.rawValue
        }
    }
}

extension FfiPromptButton {
    init(_ button: PromptButton) {
        self.init(label: button.label, role: button.role.rawValue, enabled: button.isEnabled)
    }
}

extension FfiPrompt {
    init(_ prompt: Prompt) {
        self.init(
            kind: prompt.kind.rawValue, permission: prompt.permission?.rawValue, app: prompt.app,
            title: prompt.title, message: prompt.message, buttons: prompt.buttons.map(FfiPromptButton.init),
            needsPerson: prompt.needsPerson)
    }
}
