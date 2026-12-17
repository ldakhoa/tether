import Darwin
import Foundation
import Testing
@testable import TetherViewProbe

struct SimulatorTextInputTests {
    @Test(arguments: ["bundle", "pid", "peer", "device", "inspector", "version", "closed", "success", "web"])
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
            return [.reply(ScriptedProbe.result(request.id, #"{"status":"changed"}"#))]
        }
        defer { probe.stop() }
        let outcome = await SimulatorTextInput.insert("é🙂", simulator: testDevice.id,
            bundleID: scenario == "bundle" ? "other" : "dev.tether.fixture", processID: peer, folder: folder.socketFolder,
            web: scenario == "web")
        let methods = probe.requests.map(\.method)
        switch scenario {
        case "success", "closed", "web":
            #expect(methods == ["hello", "insertText"])
            #expect(probe.requests.last?.params["text"] as? String == "é🙂")
            #expect(probe.requests.last?.params["web"] as? Bool == (scenario == "web"))
            #expect(outcome == (scenario == "closed" ? .unknown : .changed))
        default:
            #expect(methods == (scenario == "peer" ? [] : ["hello"]))
            #expect(outcome == .unavailable)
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
