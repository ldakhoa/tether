import Foundation
import Synchronization
import Testing
@testable import TetherDaemonCore
import TetherCore

/// What a detached daemon does with calls that need a person, over its real socket.

private func text(_ result: [String: Any]) -> String {
    (result["content"] as? [[String: Any]] ?? []).compactMap { $0["text"] as? String }.joined(separator: "\n")
}

private var terminal: [String: Any] { ["experimental": ["tether/terminal": [String: Any]()]] }

@Test func aDetachedDaemonRefusesHonestlyWhenNobodyCanBeAsked() async throws {
    let daemon = try TestDaemon()
    _ = try await daemon.event("started")
    let agent = try TestMCP(socket: daemon.socket)
    _ = try agent.initialize()

    let opened = try agent.call("open_url", arguments: ["url": "https://example.com", "device": "Fake iPhone"])
    #expect(opened["isError"] as? Bool == true)
    #expect(text(opened).hasPrefix("Nobody is here to approve the request to open https://example.com:"))
    #expect(!text(opened).contains("declined"))
    let event = try await daemon.event("approval")
    #expect(event["decision"] == "nobody_to_ask")

    let erased = try agent.call("uninstall_app", arguments: ["bundle_id": "com.example.Notes", "device": "Fake iPhone"])
    #expect(text(erased).contains("Only a person can allow this, each time"))

    let handed = try agent.call("request_user", arguments: ["message": "Sign in"])
    #expect(text(handed).hasPrefix("Nobody is here to take over:"))
    try await daemon.stop()
}

@Test func aDetachedDaemonAsksTheCallersTerminal() async throws {
    let daemon = try TestDaemon()
    _ = try await daemon.event("started")
    let cli = try TestMCP(socket: daemon.socket)
    _ = try cli.initialize(capabilities: terminal)

    let opened = try cli.call("open_url", arguments: ["url": "https://example.com", "device": "Fake iPhone"], answer: "yes")
    #expect(opened["isError"] as? Bool != true, "\(text(opened))")
    let declined = try cli.call("open_url", arguments: ["url": "https://example.com", "device": "Fake iPhone"], answer: "no")
    #expect(text(declined) == "The user declined to open https://example.com.")
    #expect(cli.questions.count == 2)
    #expect(cli.questions.first?["kind"] as? String == "approve")
    #expect((cli.questions.first?["title"] as? String)?.hasPrefix("Open https://example.com on Fake iPhone") == true)

    let handed = try cli.call("request_user", arguments: ["message": "Sign in", "device": "Fake iPhone"], answer: "yes")
    #expect(text(handed).hasPrefix("The user says it is done."))
    #expect(cli.questions.last?["kind"] as? String == "hand_over")
    #expect(cli.questions.last?["message"] as? String == "Sign in")
    try await daemon.stop()
}

@Test(.timeLimit(.minutes(1))) func clearingAppDataAlwaysAsksEvenWithAllowAll() async throws {
    let daemon = try TestDaemon(arguments: ["--allow", "all"])
    _ = try await daemon.event("started")
    let arguments = ["bundle_id": "com.example.Notes", "device": "FAKE-IPHONE"]
    let agent = try TestMCP(socket: daemon.socket)
    _ = try agent.initialize()
    let unattended = try agent.call("clear_app_data", arguments: arguments)
    #expect(unattended["isError"] as? Bool == true)
    #expect(text(unattended).contains("Only a person can allow this, each time"))

    let cli = try TestMCP(socket: daemon.socket)
    _ = try cli.initialize(capabilities: terminal)
    let approved = try cli.call("clear_app_data", arguments: arguments, answer: "yes")
    #expect(approved["isError"] as? Bool != true, "\(text(approved))")
    let rejected = try cli.call("clear_app_data", arguments: arguments, answer: "no")
    #expect(rejected["isError"] as? Bool == true)
    #expect(text(rejected).contains("declined"))
    #expect(cli.questions.count == 2)
    #expect(cli.questions.allSatisfy { ($0["title"] as? String)?.contains("com.example.Notes") == true })
    try await daemon.stop()
}

@Test func anAllowedToolDoesNotAskTheCallersTerminal() async throws {
    let daemon = try TestDaemon(arguments: ["--allow", "open_url"])
    _ = try await daemon.event("started")
    let cli = try TestMCP(socket: daemon.socket)
    _ = try cli.initialize(capabilities: terminal)
    let opened = try cli.call("open_url", arguments: ["url": "https://example.com", "device": "Fake iPhone"], answer: "no")
    #expect(opened["isError"] as? Bool != true, "\(text(opened))")
    #expect(cli.questions.isEmpty)
    try await daemon.stop()
}

@Test(.timeLimit(.minutes(1))) func aDetachedDaemonAsksThePageThatIsOpen() async throws {
    let daemon = try TestDaemon(arguments: ["--web-api-only", "--web-port", "0", "--pair"])
    _ = try await daemon.event("started")
    let browser = try await pairedBrowser(daemon)
    defer { browser.close() }
    func requests(_ arguments: String) async throws -> (revision: String, rows: [[String: Any]]) {
        let reply = try await browser.callTool("device_requests", on: "", argumentsJSON: arguments)
        let object = try #require(JSONSerialization.jsonObject(with: Data(reply.text.utf8)) as? [String: Any])
        return (try #require(object["revision"] as? String), try #require(object["requests"] as? [[String: Any]]))
    }
    let empty = try await requests(#"{"action":"wait"}"#)
    #expect(empty.rows.isEmpty)

    let agent = try TestMCP(socket: daemon.socket)
    _ = try agent.initialize()
    async let row = requests(#"{"action":"wait","seen":"\#(empty.revision)"}"#)
    let asked = Task.detached { text(try agent.call("request_user", arguments: ["message": "Sign in", "device": "Fake iPhone"])) }
    let first = try #require(try await row.rows.first)
    #expect(first["message"] as? String == "Sign in")
    #expect(first["kind"] as? String == "turn")
    #expect(first["device_name"] as? String == "Fake iPhone")
    #expect(first["waiting"] as? Bool == true)
    let id = try #require(first["id"] as? String)
    #expect(try await requests(#"{"action":"answer","id":"\#(id)","answer":"done"}"#).rows.isEmpty)
    #expect(try await asked.value.hasPrefix("The user says it is done."))
    try await daemon.stop()
}

@Test func theDaemonsTerminalTakesHandOverAnswers() async throws {
    let handoff = DaemonHandoff(interactive: true, output: DaemonOutput(json: true))
    #expect(await handoff.answer("") == false)
    let done = Task { await handoff.requestUserIfAttended(HandoffRequest(message: "Sign in")) }
    try await Task.sleep(for: .milliseconds(50))
    // y and n belong to the approvals, even while a request waits.
    #expect(await handoff.answer("y") == false)
    while await handoff.answer("") == false { try await Task.sleep(for: .milliseconds(10)) }
    #expect(await done.value == .done)

    let declined = Task { await handoff.requestUserIfAttended(HandoffRequest(message: "Pay")) }
    while await handoff.answer("decline") == false { try await Task.sleep(for: .milliseconds(10)) }
    #expect(await declined.value == .declined)

    let waiting = Task { await handoff.requestUserIfAttended(HandoffRequest(message: "Unlock")) }
    try await Task.sleep(for: .milliseconds(50))
    await handoff.close()
    #expect(await waiting.value == nil)

    let detached = DaemonHandoff(interactive: false, output: DaemonOutput(json: true))
    #expect(await detached.requestUserIfAttended(HandoffRequest(message: "Sign in")) == nil)
}

@Test func theDaemonsTerminalOffersASavedCodeWithAndWithoutTouchID() async throws {
    let actions = Mutex<[TerminalUnlock.Action]>([])
    let handoff = DaemonHandoff(interactive: true, output: DaemonOutput(json: true), unlock: { action, _ in
        actions.withLock { $0.append(action) }
        return action == .unlock
    })
    let request = HandoffRequest(deviceID: "phone", reason: .deviceLocked, message: "Unlock")
    let task = Task { await handoff.requestUserIfAttended(request) }
    defer { task.cancel() }
    for _ in 0..<100 {
        if await handoff.answer("remember without touchid") { break }
        try await Task.sleep(for: .milliseconds(10))
    }
    #expect(await handoff.answer("touchid"))
    #expect(await handoff.answer("unlock"))
    #expect(await task.value == .done)
    #expect(actions.withLock { $0 } == [.rememberWithoutTouchID, .touchid, .unlock])
}

@Test func theDaemonsTerminalKeepsAnUnverifiedUnlockPendingForAnotherAttempt() async throws {
    let attempts = Mutex<[DeviceID]>([])
    let handoff = DaemonHandoff(interactive: true, output: DaemonOutput(json: true), unlock: { action, id in
        #expect(action == .remember)
        return attempts.withLock {
            $0.append(id)
            return $0.count == 2
        }
    })
    let request = HandoffRequest(deviceID: "phone", reason: .deviceLocked, message: "Unlock")
    let task = Task { await handoff.requestUserIfAttended(request) }
    defer { task.cancel() }
    for _ in 0..<100 {
        if await handoff.answer("remember") { break }
        try await Task.sleep(for: .milliseconds(10))
    }
    try #require(attempts.withLock { $0.count } == 1)
    try #require(await handoff.answer("remember"))
    #expect(await task.value == .done)
    #expect(attempts.withLock { $0 } == ["phone", "phone"])
    #expect(await handoff.answer("remember") == false)
}
