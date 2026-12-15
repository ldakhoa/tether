import CoreGraphics
import Foundation
import TetherCore

/// What happened after an answer's tap.
public struct PromptAnswer: Hashable, Sendable, Codable {
    public var prompt: Prompt
    public var button: PromptButton
    /// The prompt that showed next, when answering led to another (Contacts asks twice).
    public var next: Prompt?

    public init(prompt: Prompt, button: PromptButton, next: Prompt?) {
        self.prompt = prompt
        self.button = button
        self.next = next
    }
}

/// Answers the prompt on a device's screen: picks the button, taps its centre and confirms from
/// fresh trees that the prompt went away.
public struct PromptResponder: Sendable {
    public var session: any DeviceSession
    public var recognizer: PromptRecognizer
    /// How long to wait for the prompt to go after the tap.
    public var settleTimeout: Duration
    /// Time between tree reads while waiting.
    public var checkInterval: Duration
    var sleep: @Sendable (Duration) async throws -> Void

    public init(
        session: any DeviceSession, recognizer: PromptRecognizer = PromptRecognizer(),
        settleTimeout: Duration = .seconds(3), checkInterval: Duration = .milliseconds(300)
    ) {
        self.init(session: session, recognizer: recognizer, settleTimeout: settleTimeout, checkInterval: checkInterval) {
            try await Task.sleep(for: $0)
        }
    }

    /// With a custom sleep, for tests.
    public init(
        session: any DeviceSession, recognizer: PromptRecognizer = PromptRecognizer(), settleTimeout: Duration,
        checkInterval: Duration, sleep: @escaping @Sendable (Duration) async throws -> Void
    ) {
        self.session = session
        self.recognizer = recognizer
        self.settleTimeout = settleTimeout
        self.checkInterval = checkInterval
        self.sleep = sleep
    }

    /// The prompt on screen now, or nil.
    public func current() async throws -> Prompt? {
        recognizer.recognize(try await session.uiTree(), platform: session.device.platform)
    }

    /// Answers the prompt on screen (read fresh unless `prompt` is given).
    ///
    /// Throws `PromptError.noPrompt` when none shows, `.needsPerson` for prompts only the
    /// person may answer, `.noMatchingButton` or `.ambiguous` when the choice fits no single
    /// button, and `.stillShowing` when the prompt is still there after `settleTimeout`.
    @discardableResult
    public func answer(_ choice: PromptChoice, to prompt: Prompt? = nil) async throws -> PromptAnswer {
        var shown = prompt
        if shown == nil { shown = try await current() }
        guard let prompt = shown else { throw PromptError.noPrompt }
        let button = try prompt.button(for: choice)
        try await session.tap(at: button.center)

        var waited = Duration.zero
        while true {
            try await sleep(checkInterval)
            waited += checkInterval
            // A read can fail while the screen changes; try again until the time is up.
            if let tree = try? await session.uiTree() {
                let now = recognizer.recognize(tree, platform: session.device.platform)
                if now?.identity != prompt.identity {
                    return PromptAnswer(prompt: prompt, button: button, next: now)
                }
            }
            if waited >= settleTimeout { throw PromptError.stillShowing(prompt) }
        }
    }
}
