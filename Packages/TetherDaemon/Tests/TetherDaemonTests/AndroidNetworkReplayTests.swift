import Foundation
import Testing
import TetherAndroid
@testable import TetherRemoteClient

private func checkNetworkReplay(device: String, live: Bool) async throws {
    let state = FileManager.default.temporaryDirectory.appending(path: "td-network-\(UUID().uuidString)")
    defer { try? FileManager.default.removeItem(at: state) }
    let daemon = try TestDaemon(arguments: [
        "--android-only", "--no-real-devices", "--no-device-sound", "--device-sessions", "--load-limit", "off",
        "--web-api-only", "--web-port", "0", "--pair", "--state-dir", state.path,
    ], demo: !live)
    let browser = try await pairedBrowser(daemon)
    defer { browser.close() }
    var updates = browser.deviceUpdates().makeAsyncIterator()
    var target: RemoteDevice?
    while target?.state != .booted, let devices = await updates.next() {
        target = devices.first { $0.id == device }
    }
    try #require(target?.state == .booted && target?.kind == .emulator && target?.platform == .android)

    func call(_ tool: String, _ arguments: String) async throws -> String {
        let result = try await browser.callTool(tool, on: device, argumentsJSON: arguments)
        guard !result.isError, !result.truncated else { throw TestFailure("No complete reply from \(tool).") }
        return result.text
    }

    func airplaneMode() async throws -> Bool {
        struct Airplane: Decodable {
            struct Setting: Decodable {
                var supported: Bool
                var value: Bool
            }
            struct Values: Decodable { var airplane_mode: Setting }
            var settings: Values
        }
        let text = try await call("get_device_settings", #"{"format":"json"}"#)
        let setting = try JSONDecoder().decode(Airplane.self, from: Data(text.utf8)).settings.airplane_mode
        try #require(setting.supported)
        return setting.value
    }

    let prepare = #"{"mode":"prepare_network"}"#
    let check = #"{"mode":"check","step":"settle"}"#
    browser.show([device])
    _ = try await call("set_device_setting", #"{"setting":"airplane_mode","value":true}"#)
    try #require(try await airplaneMode())
    try await browser.endSession(on: device)
    await #expect(throws: RemoteSessionError.self) { try await call("flow_step", prepare) }
    browser.show([])
    browser.show([device])
    try #require(try await call("flow_step", check) == #"{"status":"ready"}"#)
    try #require(try await airplaneMode())
    for mode in ["match", "verify"] {
        try #require(try await call("flow_step", prepare) == #"{"status":"network-ready"}"#)
        try #require(try await !airplaneMode())
        let step = try await call("flow_step", #"{"mode":"\#(mode)","step":"settle"}"#)
        #expect(step.contains(#""status":"passed""#))
    }
    try await browser.endSession(on: device)
    browser.close()
    try await daemon.stop()
}

@Test(.timeLimit(.minutes(1))) func managedBrowserReplayRestoresTheDemoEmulator() async throws {
    try await checkNetworkReplay(device: "FAKE-PIXEL", live: false)
}

@Suite(.enabled(if: ProcessInfo.processInfo.environment["TETHER_NETWORK_LIVE_ANDROID"] == "1"))
struct AndroidNetworkReplayLiveTests {
    @Test(.timeLimit(.minutes(4))) func managedBrowserReplayRestoresTheDisposableEmulator() async throws {
        let environment = ProcessInfo.processInfo.environment
        try #require(environment["TETHER_ISOLATED_TEST_DEVICES"] == "1")
        let device = try #require(environment["TETHER_EMULATOR_AVD"])
        let pid = try #require(environment["TETHER_EMULATOR_PID"].flatMap(Int32.init))
        let serial = try #require(environment["TETHER_EMULATOR_SERIAL"])
        try #require(device.hasPrefix("TetherTest-Flow-"))
        let deadline = ContinuousClock.now + .seconds(60)
        while AndroidSDK.runningEmulators().isEmpty, .now < deadline {
            try await Task.sleep(for: .milliseconds(500))
        }
        let running = AndroidSDK.runningEmulators()
        try #require(running.count == 1 && running.first?.avdName == device)
        try #require(running.first?.processID == pid && running.first?.serial == serial)
        try await checkNetworkReplay(device: device, live: true)
    }
}
