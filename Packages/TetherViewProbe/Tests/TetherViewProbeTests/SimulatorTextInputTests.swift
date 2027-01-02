import Darwin
import Foundation
import Testing
@testable import TetherViewProbe

struct SimulatorTextInputTests {
    @Test func missingHelperIsDistinctFromAnUnavailableField() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let result = await SimulatorTextInput.insert("hello", simulator: testDevice.id,
            bundleID: "dev.tether.fixture", processID: getpid(), folder: folder.socketFolder, replace: true)
        #expect(result == .helperUnavailable)
        let preparation = await SimulatorTextInput.prepareReplacement(simulator: testDevice.id,
            bundleID: "dev.tether.fixture", processID: getpid(), folder: folder.socketFolder, web: false, focus: UUID().uuidString)
        #expect(preparation == .helperUnavailable)
    }

    @Test(arguments: ["bundle", "pid", "peer", "device", "inspector", "version", "closed", "success", "web",
                      "replace", "replaceBundle", "replaceWeb", "clear", "oldProbe", "noFocus", "unexpectedReply"])
    func verifiesDestinationBeforeSendingOnce(scenario: String) async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let pid = getpid()
        let peer = scenario == "peer" ? pid + 1 : pid
        let probe = try ScriptedProbe(folder: folder.socketFolder, processID: peer) { request in
            if request.method == "hello" {
                return [.reply(ScriptedProbe.result(request.id, """
                    {"protocol":\(scenario == "version" ? 2 : 1),"typingOnly":\(scenario != "inspector"),
                     "processID":\(scenario == "pid" ? pid + 1 : pid),"bundleIdentifier":"dev.tether.fixture",
                     "simulatorUDID":"\(scenario == "device" ? "other" : testDevice.id)"}
                    """))]
            }
            if scenario == "closed" { return [.close] }
            if scenario == "oldProbe" {
                return [.reply(ScriptedProbe.error(request.id, code: "unknownMethod", message: "Typing only."))]
            }
            if scenario == "noFocus" {
                return [.reply(ScriptedProbe.result(request.id, #"{"status":"unavailable"}"#))]
            }
            if scenario == "unexpectedReply" {
                return [.reply(ScriptedProbe.result(request.id, #"{"status":"helperUnavailable"}"#))]
            }
            return [.reply(ScriptedProbe.result(request.id, #"{"status":"changed"}"#))]
        }
        defer { probe.stop() }
        let replacing = ["replace", "clear", "oldProbe", "replaceBundle", "replaceWeb"].contains(scenario)
        let web = scenario == "web" || scenario == "replaceWeb"
        let wrongBundle = scenario == "bundle" || scenario == "replaceBundle"
        let text = scenario == "clear" ? "" : "é🙂"
        let outcome = await SimulatorTextInput.insert(text, simulator: testDevice.id,
            bundleID: wrongBundle ? "other" : "dev.tether.fixture", processID: peer, folder: folder.socketFolder,
            web: web, replace: replacing)
        let methods = probe.requests.map(\.method)
        switch scenario {
        case "noFocus", "unexpectedReply":
            #expect(methods == ["hello", "insertText"])
            #expect(outcome == (scenario == "noFocus" ? .unavailable : .unknown))
        case "success", "closed", "web", "replace", "replaceWeb", "clear", "oldProbe":
            #expect(methods == ["hello", replacing ? "replaceText" : "insertText"])
            #expect(probe.requests.last?.params["text"] as? String == text)
            #expect(probe.requests.last?.params["web"] as? Bool == web)
            #expect(probe.requests.last?.params["focus"] == nil)
            #expect(outcome == (scenario == "closed" || scenario == "oldProbe" ? .unknown : .changed))
        default:
            #expect(methods == (scenario == "peer" ? [] : ["hello"]))
            #expect(outcome == .helperUnavailable)
        }
    }

    private func typingProbe(_ folder: TemporaryFolder, status: String) throws -> ScriptedProbe {
        let pid = getpid()
        return try ScriptedProbe(folder: folder.socketFolder, processID: pid) { request in
            if request.method == "hello" {
                return [.reply(ScriptedProbe.result(request.id, """
                    {"protocol":1,"typingOnly":true,"processID":\(pid),
                     "bundleIdentifier":"dev.tether.fixture","simulatorUDID":"\(testDevice.id)"}
                    """))]
            }
            if status == "oldProbe" {
                return [.reply(ScriptedProbe.error(request.id, code: "unknownMethod", message: "Typing only."))]
            }
            if status == "extra" {
                return [.reply(ScriptedProbe.result(request.id, #"{"status":"ready","other":"refused"}"#))]
            }
            if status == "mixed" {
                return [.reply(Data("""
                    {"id":\(request.id),"error":{"code":"unknownMethod","message":"Typing only."},"result":{"status":"ready"}}
                    """.utf8))]
            }
            return [.reply(ScriptedProbe.result(request.id, #"{"status":"\#(status)"}"#))]
        }
    }

    @Test(arguments: ["ready", "refused", "unavailable", "unsupported", "changed", "identical", "unchanged",
                      "helperUnavailable", "Ready", "oldProbe", "mixed", "extra", "wrongBundle"])
    func preparesOnlyTheSelectedFieldWithoutSendingText(status: String) async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let probe = try typingProbe(folder, status: status)
        defer { probe.stop() }
        let focus = UUID().uuidString
        let outcome = await SimulatorTextInput.prepareReplacement(simulator: testDevice.id,
            bundleID: status == "wrongBundle" ? "other" : "dev.tether.fixture", processID: getpid(),
            folder: folder.socketFolder, web: true, focus: focus)
        if status == "wrongBundle" {
            #expect(probe.requests.map(\.method) == ["hello"])
            #expect(outcome == .helperUnavailable)
            return
        }
        #expect(probe.requests.map(\.method) == ["hello", "prepareReplacement"])
        let params = try #require(probe.requests.last?.params)
        #expect(params.keys.sorted() == ["focus", "web"])
        #expect(params["web"] as? Bool == true)
        #expect(params["focus"] as? String == focus)
        switch status {
        case "ready": #expect(outcome == .ready)
        case "refused": #expect(outcome == .refused)
        case "unavailable": #expect(outcome == .unavailable)
        case "unsupported": #expect(outcome == .unsupported)
        default: #expect(outcome == .unknown)
        }
    }

    @Test(arguments: ["changed", "refused", "ready", "oldProbe"])
    func focusedReplacementNeverFallsBackToAnotherEdit(status: String) async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let probe = try typingProbe(folder, status: status)
        defer { probe.stop() }
        let focus = UUID().uuidString
        let outcome = await SimulatorTextInput.insert("é🙂", simulator: testDevice.id,
            bundleID: "dev.tether.fixture", processID: getpid(), folder: folder.socketFolder,
            web: false, replace: true, focus: focus)
        #expect(probe.requests.map(\.method) == ["hello", "replaceFocusedText"])
        let params = try #require(probe.requests.last?.params)
        #expect(params["focus"] as? String == focus)
        #expect(params["web"] as? Bool == false)
        #expect(params["text"] as? String == "é🙂")
        switch status {
        case "changed": #expect(outcome == .changed)
        case "refused": #expect(outcome == .refused)
        default: #expect(outcome == .unknown)
        }
    }

    @Test func rejectsInvalidOrCancelledInputBeforeConnecting() async throws {
        let folder = try TemporaryFolder()
        defer { folder.remove() }
        let probe = try ScriptedProbe(folder: folder.socketFolder, processID: getpid())
        defer { probe.stop() }
        for text in ["", String(repeating: "🙂", count: 65537), "é"] {
            let result = await Task {
                if text == "é" { withUnsafeCurrentTask { $0?.cancel() } }
                return await SimulatorTextInput.insert(text, simulator: testDevice.id, bundleID: "dev.tether.fixture",
                    processID: getpid(), folder: folder.socketFolder)
            }.value
            #expect(result == .unavailable)
        }
        for focus in ["", "invalid", "00000000-0000-0000-0000-00000000a001"] {
            let prepared = await SimulatorTextInput.prepareReplacement(simulator: testDevice.id,
                bundleID: "dev.tether.fixture", processID: getpid(), folder: folder.socketFolder, web: false, focus: focus)
            #expect(prepared == .unavailable)
            let replaced = await SimulatorTextInput.insert("hello", simulator: testDevice.id,
                bundleID: "dev.tether.fixture", processID: getpid(), folder: folder.socketFolder, replace: true, focus: focus)
            #expect(replaced == .unavailable)
        }
        let appended = await SimulatorTextInput.insert("hello", simulator: testDevice.id,
            bundleID: "dev.tether.fixture", processID: getpid(), folder: folder.socketFolder, focus: UUID().uuidString)
        #expect(appended == .unavailable)
        #expect(probe.acceptedConnections == 0)
    }
}
