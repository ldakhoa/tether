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
            #expect(outcome == (scenario == "closed" || scenario == "oldProbe" ? .unknown : .changed))
        default:
            #expect(methods == (scenario == "peer" ? [] : ["hello"]))
            #expect(outcome == .helperUnavailable)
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
        #expect(probe.acceptedConnections == 0)
    }
}
