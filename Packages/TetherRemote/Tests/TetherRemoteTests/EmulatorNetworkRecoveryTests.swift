import Foundation
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
@testable import TetherRemoteClient
@testable import TetherRemoteHost

private final class EmulatorRunner: RemoteFlowRunner {
    enum Mode { case normal, online, unsupported, readFailure, partial, unknown, writeFailure, unchanged, approval, delayed, restartFailure, hostOnly, missingRead }
    private let mode: Mode
    private let calls = Mutex<[RemoteToolCall]>([])
    private let gate = AsyncStream<Void>.makeStream()

    init(_ mode: Mode = .normal) { self.mode = mode }

    var names: [String] { calls.withLock { $0.map(\.tool) } }
    func resume() { gate.continuation.finish() }
    func tools() async -> [RemoteTool] {
        var tools = ["restart_device", "erase_device", "set_device_setting"]
        if mode != .missingRead { tools.append("get_device_settings") }
        return tools.map { RemoteTool(name: $0, title: $0) }
    }

    func hostTools() async -> Set<String> { mode == .hostOnly ? ["get_device_settings"] : [] }

    func askingTools() async -> Set<String> { mode == .approval ? ["set_device_setting"] : [] }

    func replay(_ call: RemoteToolCall, permitted: @escaping @Sendable () -> Bool) async throws -> String {
        guard permitted(), call.argumentsJSON == #"{"mode":"check","step":"back"}"# else { throw CancellationError() }
        return #"{"status":"ready"}"#
    }

    func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        let wrote = calls.withLock { calls in
            calls.append(call)
            return calls.contains { $0.tool == "set_device_setting" }
        }
        #expect(call.deviceID == "TEST-DEVICE")
        #expect(!call.clientID.isEmpty)
        switch call.tool {
        case "restart_device", "erase_device":
            return RemoteToolOutput(text: "{}", isError: mode == .restartFailure)
        case "get_device_settings":
            #expect(call.argumentsJSON == #"{"format":"json"}"#)
            if mode == .delayed { for await _ in gate.stream {} }
            if mode == .readFailure { return RemoteToolOutput(text: "bad reply") }
            if mode == .partial { return RemoteToolOutput(text: #"{"readError":"private failure","settings":{"airplane_mode":{"supported":true,"value":true}}}"#) }
            if mode == .unknown { return RemoteToolOutput(text: #"{"settings":{"airplane_mode":{"supported":true,"value":null}}}"#) }
            let enabled = mode != .online && (!wrote || mode == .unchanged)
            return RemoteToolOutput(text: #"{"settings":{"airplane_mode":{"supported":\#(mode != .unsupported),"value":\#(enabled)}}}"#)
        case "set_device_setting":
            #expect(call.argumentsJSON == #"{"setting":"airplane_mode","value":false}"#)
            return RemoteToolOutput(text: "{}", isError: mode == .writeFailure)
        default:
            Issue.record("Unexpected tool")
            throw CancellationError()
        }
    }
}

@Suite(.serialized, .timeLimit(.minutes(1)))
struct EmulatorNetworkRecoveryTests {
    private let prepare = #"{"mode":"prepare_network"}"#
    private func host(_ runner: EmulatorRunner, kind: DeviceKind = .emulator, platform: DevicePlatform = .android,
                      state: DeviceState = .shutdown, keepsSessions: Bool = true) async throws -> BrowserLoopback {
        let device = DeviceDescriptor(id: "TEST-DEVICE", name: "Test Phone", kind: kind, platform: platform,
                                      osVersion: "16", modelName: "Test", state: state, backendID: "fake")
        let sessions = keepsSessions ? DeviceSessions { _ in } : nil
        await sessions?.update(devices: [SessionDevice(device)])
        return try await BrowserLoopback(toolRunner: runner, devices: [device], deviceSessions: sessions)
    }

    @Test func onlyAnActualStartRestoresAndChecksTheSameDeviceOnce() async throws {
        let runner = EmulatorRunner()
        let loop = try await host(runner)
        defer { loop.cleanUp() }
        let browser = try await loop.pairedSession()
        defer { browser.close() }
        try await browser.boot("TEST-DEVICE")
        #expect(runner.names == ["get_device_settings", "set_device_setting", "get_device_settings"])
        try await browser.boot("TEST-DEVICE")
        #expect(runner.names.count == 3)
        try await browser.endSession(on: "TEST-DEVICE")
        #expect(runner.names.count == 3)
    }

    @Test(arguments: [DevicePlatform.iOS, .iPadOS])
    func simulatorKeyboardPreparationNeedsAnExistingHoldButNotAFilter(platform: DevicePlatform) async throws {
        let runner = EmulatorRunner()
        let loop = try await host(runner, kind: .simulator, platform: platform, state: .booted)
        defer { loop.cleanUp() }
        let browser = try await loop.pairedSession()
        defer { browser.close() }
        let device = "TEST-DEVICE"
        let session = try await loop.registry.session(for: DeviceID(device))
        let fake = try #require(session as? FakeSession)
        fake.setRecentKeyboard(true)
        let keyboard = #"{"mode":"prepare_keyboard"}"#
        await #expect(throws: (any Error).self) { try await browser.callTool("flow_step", on: device, argumentsJSON: keyboard) }
        #expect(await loop.server.deviceSessions?.state(of: device) == nil)
        browser.show([device])
        await #expect(throws: (any Error).self) { try await browser.callTool("flow_step", on: device, argumentsJSON: keyboard) }
        let stream = try await browser.startStream(deviceID: device, maxFPS: 1, maxLongSide: 320)
        defer { browser.stopStream(stream) }
        _ = try await browser.callTool("flow_step", on: device, argumentsJSON: #"{"mode":"check","step":"back"}"#)
        for invalid in [#"{"mode":"prepare_keyboard","language":"en"}"#, #"{"mode":"check","mode":"prepare_keyboard"}"#] {
            await #expect(throws: (any Error).self) { try await browser.callTool("flow_step", on: device, argumentsJSON: invalid) }
        }
        #expect(try await fake.hasRecentKeyboard())
        for _ in 0..<2 {
            let result = try await browser.callTool("flow_step", on: device, argumentsJSON: keyboard)
            #expect(result.text == #"{"status":"keyboard-ready"}"#)
        }
        #expect(try await !fake.hasRecentKeyboard())
        try await browser.endSession(on: device)
        fake.setRecentKeyboard(true)
        await #expect(throws: (any Error).self) { try await browser.callTool("flow_step", on: device, argumentsJSON: keyboard) }
        #expect(try await fake.hasRecentKeyboard())
        #expect(fake.events.filter { $0 == .resetRecentKeyboard }.count == 1)
        #expect(runner.names.isEmpty)
    }

    @Test(arguments: ["approval", "hostOnly", "missingRead", "unmanaged", "emulator", "watch", "physical", "disabled"])
    func keyboardPreparationFailsClosed(reason: String) async throws {
        let mode: EmulatorRunner.Mode = switch reason {
        case "approval": .approval
        case "hostOnly": .hostOnly
        case "missingRead": .missingRead
        default: .normal
        }
        let runner = EmulatorRunner(mode)
        let kind: DeviceKind = reason == "emulator" ? .emulator : reason == "physical" ? .physical : .simulator
        let platform: DevicePlatform = reason == "watch" ? .watchOS : reason == "emulator" ? .android : .iOS
        let loop = try await host(runner, kind: kind, platform: platform, state: .booted, keepsSessions: reason != "unmanaged")
        defer { loop.cleanUp() }
        let browser = try await loop.pairedSession()
        defer { browser.close() }
        let device = "TEST-DEVICE"
        let session = try await loop.registry.session(for: DeviceID(device))
        let fake = try #require(session as? FakeSession)
        fake.setRecentKeyboard(true)
        browser.show([device])
        let stream = try await browser.startStream(deviceID: device, maxFPS: 1, maxLongSide: 320)
        defer { browser.stopStream(stream) }
        if reason == "disabled" { loop.server.setAllowsBrowserTools(false) }
        await #expect(throws: (any Error).self) {
            try await browser.callTool("flow_step", on: device, argumentsJSON: #"{"mode":"prepare_keyboard"}"#)
        }
        #expect(try await fake.hasRecentKeyboard())
        #expect(runner.names.isEmpty)
    }

    @Test func replayRequiresAnExistingHoldAndAnExplicitRequestAfterChecks() async throws {
        let runner = EmulatorRunner()
        let loop = try await host(runner, state: .booted)
        defer { loop.cleanUp() }
        let browser = try await loop.pairedSession()
        defer { browser.close() }
        let device = "TEST-DEVICE"
        await #expect(throws: (any Error).self) { try await browser.callTool("flow_step", on: device, argumentsJSON: prepare) }
        #expect(await loop.server.deviceSessions?.state(of: device) == nil)
        browser.show([device])
        let check = try await browser.callTool("flow_step", on: device, argumentsJSON: #"{"mode":"check","step":"back"}"#)
        #expect(check.text == #"{"status":"ready"}"#)
        for extra in [#"{"mode":"prepare_network","input":"secret"}"#, #"{"mode":"check","mode":"prepare_network"}"#] {
            await #expect(throws: (any Error).self) { try await browser.callTool("flow_step", on: device, argumentsJSON: extra) }
        }
        #expect(runner.names.isEmpty)
        for _ in 0..<2 {
            let result = try await browser.callTool("flow_step", on: device, argumentsJSON: prepare)
            #expect(result.text == #"{"status":"network-ready"}"#)
        }
        #expect(runner.names == ["get_device_settings", "set_device_setting", "get_device_settings", "get_device_settings"])
    }

    @Test func replayRefusesUnsupportedOrAmbiguousResultsWithoutDisclosingErrors() async throws {
        for mode in [EmulatorRunner.Mode.unsupported, .readFailure, .partial, .unknown, .writeFailure, .unchanged, .approval] {
            let runner = EmulatorRunner(mode)
            let loop = try await host(runner, state: .booted)
            defer { loop.cleanUp() }
            let browser = try await loop.pairedSession()
            defer { browser.close() }
            browser.show(["TEST-DEVICE"])
            let failure = await HostSessionsTests.failure {
                _ = try await browser.callTool("flow_step", on: "TEST-DEVICE", argumentsJSON: prepare)
            }
            #expect(failure?.code == .failed)
            #expect(failure?.message.contains("private") == false)
            #expect(runner.names.count == (mode == .approval ? 0 : mode == .writeFailure ? 2 : mode == .unchanged ? 3 : 1))
        }
    }

    @Test func aPendingReplayBlocksOtherStepsAndRejectsAStaleHoldOrPermission() async throws {
        for end in ["hold", "tools", "cancel"] {
            let runner = EmulatorRunner(.delayed)
            let loop = try await host(runner, state: .booted)
            defer { runner.resume(); loop.cleanUp() }
            let browser = try await loop.pairedSession()
            defer { browser.close() }
            browser.show(["TEST-DEVICE"])
            let pending = Task { try await browser.callTool("flow_step", on: "TEST-DEVICE", argumentsJSON: prepare) }
            try await eventually("replay network read") { runner.names == ["get_device_settings"] }
            let busy = await HostSessionsTests.failure {
                _ = try await browser.callTool("flow_step", on: "TEST-DEVICE", argumentsJSON: prepare)
            }
            #expect(busy?.code == .busy)
            if end == "hold" {
                try await browser.endSession(on: "TEST-DEVICE")
            } else if end == "tools" {
                loop.server.setAllowsBrowserTools(false)
                loop.server.setAllowsBrowserTools(true)
            } else {
                _ = try await browser.callTool("flow_cancel", on: "TEST-DEVICE", argumentsJSON: #"{"requestId":1}"#)
            }
            runner.resume()
            await #expect(throws: (any Error).self) { try await pending.value }
            #expect(runner.names == ["get_device_settings"])
        }
    }

    @Test func aSuccessfulRestartRestoresButAFailedRestartDoesNot() async throws {
        for mode in [EmulatorRunner.Mode.normal, .restartFailure] {
            let runner = EmulatorRunner(mode)
            let loop = try await host(runner, state: .booted)
            defer { loop.cleanUp() }
            let browser = try await loop.pairedSession()
            defer { browser.close() }
            let output = try await browser.callTool("restart_device", on: "TEST-DEVICE")
            if mode == .normal {
                #expect(!output.isError)
                #expect(runner.names == ["restart_device", "get_device_settings", "set_device_setting", "get_device_settings"])
            } else {
                #expect(output.isError)
                #expect(runner.names == ["restart_device"])
            }
        }
    }

    @Test func otherPlatformsPhysicalDevicesAndStandaloneNeverReachSettings() async throws {
        for (kind, platform, sessions) in [(DeviceKind.physical, DevicePlatform.android, true),
                                           (.simulator, .iOS, true), (.emulator, .iOS, true), (.emulator, .android, false)] {
            let runner = EmulatorRunner()
            let loop = try await host(runner, kind: kind, platform: platform, keepsSessions: sessions)
            defer { loop.cleanUp() }
            let browser = try await loop.pairedSession()
            defer { browser.close() }
            try await browser.boot("TEST-DEVICE")
            await #expect(throws: (any Error).self) {
                try await browser.callTool("flow_step", on: "TEST-DEVICE", argumentsJSON: prepare)
            }
            #expect(runner.names.isEmpty)
        }
    }

    @Test func neverWritesAnOnlineUnsupportedOrApprovalProtectedSetting() async throws {
        for mode in [EmulatorRunner.Mode.online, .unsupported, .approval] {
            let runner = EmulatorRunner(mode)
            let loop = try await host(runner)
            defer { loop.cleanUp() }
            let browser = try await loop.pairedSession()
            defer { browser.close() }
            try await browser.boot("TEST-DEVICE")
            #expect(runner.names == (mode == .approval ? [] : ["get_device_settings"]))
        }
    }

    @Test func failedReadsWritesAndVerificationReportPartialSuccess() async throws {
        for mode in [EmulatorRunner.Mode.readFailure, .writeFailure, .unchanged] {
            let runner = EmulatorRunner(mode)
            let loop = try await host(runner)
            defer { loop.cleanUp() }
            let browser = try await loop.pairedSession()
            defer { browser.close() }
            let failure = await HostSessionsTests.failure { try await browser.boot("TEST-DEVICE") }
            #expect(failure?.message.contains("emulator started") == true)
            #expect(runner.names.count == (mode == .readFailure ? 1 : mode == .writeFailure ? 2 : 3))
        }
    }

    @Test(arguments: [true, false])
    func losingTheHoldOrToolPermissionDuringTheReadPreventsTheWrite(loseHold: Bool) async throws {
        let runner = EmulatorRunner(.delayed)
        let loop = try await host(runner)
        defer { runner.resume(); loop.cleanUp() }
        let browser = try await loop.pairedSession()
        defer { browser.close() }
        let boot = Task { try await browser.boot("TEST-DEVICE") }
        try await eventually("airplane mode read") { runner.names == ["get_device_settings"] }
        if loseHold {
            try await browser.endSession(on: "TEST-DEVICE")
        } else {
            loop.server.setAllowsBrowserTools(false)
            loop.server.setAllowsBrowserTools(true)
        }
        runner.resume()
        let failure = await HostSessionsTests.failure { try await boot.value }
        #expect(failure != nil)
        #expect(runner.names == ["get_device_settings"])
    }
}
