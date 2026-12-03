import CoreGraphics
import Synchronization
import Testing
import TetherCore
@testable import TetherPrompts
import TetherPromptsTesting

/// The watcher and the answer flow against a scripted session whose screens are captured trees.
struct SessionTests {
    /// Records sleeps instead of sleeping, and ends the run after `limit` of them.
    final class Sleeper: Sendable {
        let slept = Mutex<[Duration]>([])
        let limit: Int
        init(limit: Int) { self.limit = limit }
        var sleeps: [Duration] { slept.withLock { $0 } }
        @Sendable func sleep(_ duration: Duration) async throws {
            let count = slept.withLock { $0.append(duration); return $0.count }
            if count >= limit { throw CancellationError() }
        }
    }

    final class Events: Sendable {
        let list = Mutex<[PromptEvent]>([])
        var all: [PromptEvent] { list.withLock { $0 } }
        @Sendable func add(_ event: PromptEvent) { list.withLock { $0.append(event) } }
    }

    // MARK: Watcher

    @Test func reportsEachPromptOnceAndItsGoingAway() async throws {
        let screens = [try Trees.captured("none-app"), try Trees.captured("camera"), try Trees.captured("location")]
        let session = ScriptedPromptSession(screens: screens)
        // none, camera ×3, none, location ×2, none ×2
        session.play([0, 1, 1, 1, 0, 2, 2, 0, 0])
        let sleeper = Sleeper(limit: 9)
        let events = Events()
        let watcher = PromptWatcher(session: session, minimumInterval: .seconds(1), maximumInterval: .seconds(4), sleep: sleeper.sleep)
        await watcher.run(report: events.add)

        let camera = try #require(PromptRecognizer().recognize(screens[1]))
        let location = try #require(PromptRecognizer().recognize(screens[2]))
        #expect(events.all == [.appeared(camera), .disappeared(camera), .appeared(location), .disappeared(location)])
    }

    @Test func backsOffWhileNothingChanges() async throws {
        let session = ScriptedPromptSession(screens: [try Trees.captured("none-app"), try Trees.captured("camera")])
        // The same screen eight times, then a prompt (which stays fast), then the same again.
        session.play([0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 0, 0])
        let sleeper = Sleeper(limit: 12)
        let watcher = PromptWatcher(session: session, minimumInterval: .seconds(1), maximumInterval: .seconds(4), sleep: sleeper.sleep)
        await watcher.run { _ in }
        #expect(sleeper.sleeps == [1, 2, 4, 4, 4, 4, 4, 4, 1, 1, 1, 2].map { Duration.seconds($0) })
        #expect(session.reads == 12)
    }

    @Test func skipsFailedReadsWithoutReportingAChange() async throws {
        let session = ScriptedPromptSession(screens: [try Trees.captured("camera")])
        let sleeper = Sleeper(limit: 4)
        let events = Events()
        let watcher = PromptWatcher(session: session, minimumInterval: .seconds(1), maximumInterval: .seconds(4), sleep: sleeper.sleep)
        // First read sees the prompt, the next two fail, the last sees it again.
        await watcher.run { event in
            events.add(event)
            session.failNextReads(2)
        }
        #expect(events.all.count == 1)
        #expect(session.reads == 4)
    }

    @Test func endsWhenTheDeviceCannotReadItsTree() async {
        final class NoTree: DeviceSession {
            let device = DeviceDescriptor(id: "X", name: "X", kind: .physical, platform: .iOS, osVersion: "26", modelName: "iPhone", state: .booted, backendID: "x")
            let capabilities: DeviceCapabilities = []
        }
        let sleeper = Sleeper(limit: 100)
        let watcher = PromptWatcher(session: NoTree(), minimumInterval: .seconds(1), maximumInterval: .seconds(4), sleep: sleeper.sleep)
        var events: [PromptEvent] = []
        for await event in watcher.events() { events.append(event) }
        #expect(events.isEmpty)
        #expect(sleeper.sleeps.isEmpty)
    }

    @Test func streamDeliversEvents() async throws {
        let session = ScriptedPromptSession(screens: [try Trees.captured("none-app"), try Trees.captured("open-in-app")])
        session.play([0, 1])
        let watcher = PromptWatcher(session: session, minimumInterval: .milliseconds(1), maximumInterval: .milliseconds(2)) { _ in await Task.yield() }
        var iterator = watcher.events().makeAsyncIterator()
        let first = await iterator.next()
        guard case .appeared(let prompt) = first else {
            Issue.record("expected a prompt, got \(String(describing: first))")
            return
        }
        #expect(prompt.kind == .openInApp)
    }

    // MARK: Answering

    func responder(_ session: ScriptedPromptSession) -> PromptResponder {
        PromptResponder(session: session, settleTimeout: .seconds(1), checkInterval: .milliseconds(250)) { _ in }
    }

    @Test func acceptTapsTheButtonCentreAndConfirmsThePromptWent() async throws {
        let prompt = try #require(PromptRecognizer().recognize(try Trees.captured("location")))
        let allow = try prompt.button(for: .accept)
        let session = ScriptedPromptSession(screens: [try Trees.captured("location"), try Trees.captured("none-app")],
                                            onTap: ScriptedPromptSession.tapping(allow.frame, on: 0, goesTo: 1))
        let answer = try await responder(session).answer(.accept)
        #expect(answer.button.label == "Allow While Using App")
        #expect(answer.next == nil)
        #expect(session.taps == [allow.center])
    }

    @Test func aFollowingPromptIsReturned() async throws {
        let first = try #require(PromptRecognizer().recognize(try Trees.captured("contacts")))
        let continueButton = try first.button(for: .accept)
        let session = ScriptedPromptSession(screens: [try Trees.captured("contacts"), try Trees.captured("contacts-step2")],
                                            onTap: ScriptedPromptSession.tapping(continueButton.frame, on: 0, goesTo: 1))
        let answer = try await responder(session).answer(.accept)
        #expect(answer.button.label == "Continue")
        #expect(answer.next?.buttons.map(\.label) == ["Select Contacts", "Share All 6 Contacts"])
    }

    @Test func saysWhenThePromptStays() async throws {
        let session = ScriptedPromptSession(screens: [try Trees.captured("camera")])
        let prompt = try #require(PromptRecognizer().recognize(try Trees.captured("camera")))
        await #expect(throws: PromptError.stillShowing(prompt)) { try await responder(session).answer(.dismiss) }
        #expect(session.taps.count == 1)
    }

    @Test func refusesPromptsThatNeedThePersonWithoutTapping() async throws {
        let field = UIElement(role: "SecureTextField", label: "Password", frame: CGRect(x: 71, y: 455, width: 260, height: 26))
        let tree = Trees.systemAlert(["Sign In to the App Store", "Enter the password for your Apple Account."], buttons: ["Cancel", "Sign In"], extra: [field])
        let session = ScriptedPromptSession(screens: [tree])
        await #expect {
            try await responder(session).answer(.dismiss)
        } throws: { error in
            guard case PromptError.needsPerson(let prompt) = error else { return false }
            return prompt.kind == .appleAccount && error.localizedDescription.contains("needs the person")
        }
        #expect(session.taps.isEmpty)
    }

    @Test func noPromptNoTap() async throws {
        let session = ScriptedPromptSession(screens: [try Trees.captured("none-home")])
        await #expect(throws: PromptError.noPrompt) { try await responder(session).answer(.accept) }
        #expect(session.taps.isEmpty)
    }

    @Test func aLabelThatFitsNoButton() async throws {
        let session = ScriptedPromptSession(screens: [try Trees.captured("camera")])
        await #expect {
            try await responder(session).answer(.button("Maybe"))
        } throws: { error in
            guard case PromptError.noMatchingButton = error else { return false }
            return true
        }
        #expect(session.taps.isEmpty)
    }

    @Test func aFailedReadAfterTheTapIsRetried() async throws {
        let prompt = try #require(PromptRecognizer().recognize(try Trees.captured("open-in-app")))
        let open = try prompt.button(for: .accept)
        let session = ScriptedPromptSession(screens: [try Trees.captured("open-in-app"), try Trees.captured("none-app")]) { point, _ in
            open.frame.contains(point) ? 1 : nil
        }
        let responder = PromptResponder(session: session, settleTimeout: .seconds(1), checkInterval: .milliseconds(250)) { _ in
            if session.reads == 1 && session.taps.count == 1 { session.failNextReads(1) }
        }
        let answer = try await responder.answer(.accept)
        #expect(answer.button.label == "Open")
        #expect(session.reads == 3)
    }
}
