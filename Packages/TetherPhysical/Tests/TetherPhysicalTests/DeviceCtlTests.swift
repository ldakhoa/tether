import Foundation
import TetherCore
import Testing

@testable import TetherPhysical

@Suite("devicectl output")
struct DeviceCtlTests {
    @Test func successEnvelope() throws {
        let envelope = try Fixture.envelope("screenshot", as: ScreenshotResult.self)
        #expect(envelope.info?.outcome == "success")
        #expect(envelope.info?.jsonVersion == 5)
        #expect(envelope.error == nil)
        #expect(envelope.result?.width == 1320)
        #expect(envelope.result?.height == 2868)
    }

    @Test func lockState() throws {
        let lock = try Fixture.result("lockState", as: LockStateResult.self)
        #expect(lock.passcodeRequired == true)
        #expect(lock.unlockedSinceBoot == true)
    }

    @Test func appIconResultIsIgnorable() throws {
        // The icon itself goes to `--destination`; the JSON only describes it.
        let envelope = try Fixture.envelope("appIcon", as: IgnoredResult.self)
        #expect(envelope.info?.outcome == "success")
    }

    @Test func unsupportedCapability() throws {
        let envelope = try Fixture.envelope("error-unsupported", as: LockStateResult.self)
        let error = try #require(envelope.error)
        #expect(error.code == 1001)
        let mapped = DeviceCtlErrors.map(error, outcome: envelope.info?.outcome, operation: "read the lock state", deviceName: "iPhone")
        #expect(mapped == .unsupported("read the lock state (Get Lock State)"))
    }

    @Test func disconnectedReadsTheWholeChain() throws {
        let envelope = try Fixture.envelope("error-disconnected", as: DisplaysResult.self)
        let error = try #require(envelope.error)
        #expect(error.descriptionChain == ["The device disconnected.", "Connection reset."])
        let mapped = DeviceCtlErrors.map(error, outcome: "failed", operation: "read the screen", deviceName: "Test iPhone")
        guard case .operationFailed(let message) = mapped else {
            Issue.record("Expected operationFailed, got \(mapped)")
            return
        }
        #expect(message.contains("Test iPhone is not reachable"))
        #expect(message.contains("Connection reset."))
    }

    private func payload(_ description: String, code: Int = 1, domain: String = "com.apple.dt.CoreDeviceError") -> DeviceCtlErrorPayload {
        DeviceCtlErrorPayload(code: code, domain: domain, userInfo: ["NSLocalizedDescription": .object(["string": .string(description)])])
    }

    private func message(_ error: DeviceError) -> String {
        switch error {
        case .operationFailed(let text), .unsupported(let text), .timedOut(let text), .backendUnavailable(let text): text
        default: "\(error)"
        }
    }

    @Test(arguments: [
        ("Developer Mode is disabled.", "Developer Mode"),
        ("The app could not be launched because the developer has not been explicitly trusted.", "VPN & Device Management"),
        ("The device is locked.", "is locked"),
        ("The device is not paired.", "does not trust this Mac"),
        ("The developer disk image could not be mounted.", "developer disk image"),
    ])
    func actionableMessages(description: String, expected: String) {
        let mapped = DeviceCtlErrors.map(payload(description), outcome: "failed", operation: "launch the app", deviceName: "iPhone")
        #expect(message(mapped).contains(expected))
        #expect(message(mapped).hasPrefix("Could not launch the app"))
    }

    @Test func timeouts() {
        let mapped = DeviceCtlErrors.map(payload("The operation timed out."), outcome: "failed", operation: "list apps", deviceName: nil)
        #expect(mapped == .timedOut("list apps"))
    }

    @Test func cancelled() {
        let mapped = DeviceCtlErrors.map(payload("Whatever"), outcome: "cancelled", operation: "list apps", deviceName: nil)
        #expect(message(mapped).contains("cancelled"))
    }

    @Test func unknownErrorsKeepTheirText() {
        let mapped = DeviceCtlErrors.map(payload("Something odd."), outcome: "failed", operation: "list apps", deviceName: nil)
        #expect(mapped == .operationFailed("Could not list apps: Something odd."))
        let bare = DeviceCtlErrors.map(DeviceCtlErrorPayload(code: 9, domain: "X"), outcome: "failed", operation: "list apps", deviceName: nil)
        #expect(bare == .operationFailed("Could not list apps: X error 9"))
    }

    @Test func missingXcode() {
        let output = ProcessOutput(status: 72, standardOutput: Data(), standardError: Data("xcrun: error: unable to find utility \"devicectl\"".utf8))
        #expect(DeviceCtl.failureWithoutJSON(output, operation: "list devices") == .backendUnavailable(DeviceCtlErrors.xcodeMissing))
    }

    @Test func developerModeStatusForms() throws {
        let devices = try Fixture.result("list-devices", as: DeviceListResult.self).devices
        let phone = try #require(devices.first { $0.identifier == Fixture.phoneID })
        #expect(PhysicalMapping.developerModeStatus(phone) == "enabled")
        var legacy = phone
        legacy.properties?.state?.developerModeStatus = nil
        #expect(PhysicalMapping.developerModeStatus(legacy) == "enabled")
        var text = phone
        text.properties?.state?.developerModeStatus = .string("disabled")
        #expect(PhysicalMapping.developerModeStatus(text) == "disabled")
    }
}

@Suite("devicectl pasteboard")
struct DeviceCtlPasteboardTests {
    /// A runner that writes a successful envelope where devicectl would and prints `output`.
    private func deviceCtl(printing output: Data, seen: @escaping @Sendable ([String]) -> Void = { _ in }) -> DeviceCtl {
        DeviceCtl(runner: { _, arguments, _, _ in
            seen(arguments)
            if let index = arguments.firstIndex(of: "--json-output") {
                try Data(#"{"info":{"outcome":"success","jsonVersion":2},"result":{}}"#.utf8)
                    .write(to: URL(filePath: arguments[index + 1]))
            }
            return ProcessOutput(status: 0, standardOutput: output, standardError: Data())
        })
    }

    @Test func pasteReturnsWhatDevicectlPrints() async throws {
        let text = Data("café 👋\n".utf8)
        let ctl = deviceCtl(printing: text) { arguments in
            #expect(Array(arguments.prefix(6)) == ["devicectl", "device", "pasteboard", "paste", "--device", "00000000-0000-0000-0000-00000000A001"])
            #expect(arguments.contains("--quiet"))
        }
        let output = try await ctl.standardOutput(
            PhysicalDeviceSession.pasteboardPasteArguments(deviceID: "00000000-0000-0000-0000-00000000A001"), operation: "read the pasteboard")
        #expect(output == text)
    }

    @Test func copyReadsTheTextFromAFile() {
        let file = URL(filePath: "/tmp/pasteboard.txt")
        #expect(PhysicalDeviceSession.pasteboardCopyArguments(deviceID: "D", file: file)
            == ["device", "pasteboard", "copy", "--device", "D", "--file", "/tmp/pasteboard.txt"])
    }
}
