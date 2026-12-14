import Foundation
import Synchronization
import Testing

@testable import TetherAndroid

struct AndroidEmulatorReliabilityTests {
    private final class BootTransport: AdbTransport {
        private let closed = Mutex(false)
        private let replies = Mutex(["", "1\n"])

        var isClosed: Bool { closed.withLock { $0 } }
        func close() { closed.withLock { $0 = true } }

        func shell(_ command: String, timeout: Duration) async throws -> ShellResult {
            #expect(command == "getprop sys.boot_completed")
            guard let output = replies.withLock({ $0.isEmpty ? nil : $0.removeFirst() }) else {
                throw URLError(.networkConnectionLost)
            }
            return ShellResult(standardOutput: Data(output.utf8), standardError: Data(), exitStatus: 0)
        }

        func open(
            _ service: String, onData: @escaping @Sendable (Data) -> Void,
            onClose: @escaping @Sendable ((any Error)?) -> Void
        ) async throws -> any AdbStreamHandle {
            throw URLError(.unsupportedURL)
        }
    }

    @Test func bootPollsReuseTheSameConnectionUntilItFails() async throws {
        let emulator = RunningEmulator(listener: EmulatorListener(processID: 101, consolePort: 5610), avdName: "TetherTest-Fold")
        let adb = BootTransport()
        var connection: (any AdbTransport)? = adb
        let starting = await AndroidBackend.hasFinishedBooting(emulator, connection: &connection)
        #expect(!starting)
        try #require(connection as? BootTransport === adb)
        let booted = await AndroidBackend.hasFinishedBooting(emulator, connection: &connection)
        #expect(booted)
        #expect(!adb.isClosed)
        try #require(connection as? BootTransport === adb)
        let disconnected = await AndroidBackend.hasFinishedBooting(emulator, connection: &connection)
        #expect(!disconnected)
        #expect(adb.isClosed)
        #expect(connection == nil)
    }

    @Test func screenshotStreamDefaultsToInlinePixelsEvenOnTheCoverDisplay() {
        for environment in [[:], ["TETHER_ANDROID_EMULATOR_TRANSPORT": "unknown"]] {
            let transport = EmulatorTransport.selected(environment: environment)
            #expect(transport == .packet)
            var stream = AndroidDisplay.ScreenshotStream(transport: transport, byteCount: 4096)
            #expect(stream.mmap == nil)
            let request = stream.request(displayID: 1)
            #expect(request == Data([0x08, 0x01, 0x28, 0x01]))
            #expect(ProtoReader.bytes(request, field: 6) == nil)
            let retried = stream.fallBackToPacketIfRejected()
            #expect(!retried)
        }
    }

    @Test func mmapIsOptInAndFallsBackOnceIfRejectedOrUnavailable() throws {
        let transport = EmulatorTransport.selected(environment: ["TETHER_ANDROID_EMULATOR_TRANSPORT": "mmap"])
        var stream = AndroidDisplay.ScreenshotStream(transport: transport, byteCount: 4096)
        let request = stream.request(displayID: 0)
        let channel = try #require(ProtoReader.bytes(request, field: 6))
        #expect(ProtoReader.varint(channel, field: 1) == 1)
        let retried = stream.fallBackToPacketIfRejected()
        #expect(retried)
        #expect(stream.mmap == nil)
        #expect(stream.request(displayID: 0) == Data([0x08, 0x01]))
        let retriedAgain = stream.fallBackToPacketIfRejected()
        #expect(!retriedAgain)

        var unavailable = AndroidDisplay.ScreenshotStream(transport: transport, byteCount: 0)
        #expect(unavailable.request(displayID: 0) == Data([0x08, 0x01]))
    }

    @Test func adbModeOmitsBothGRPCFlags() {
        #expect(EmulatorTransport.selected(environment: ["TETHER_ANDROID_EMULATOR_TRANSPORT": "adb"]) == .adb)
        let arguments = AndroidBackend.emulatorArguments(
            avdName: "TetherTest-Phone", consolePort: 5610, grpcPort: nil, coldBoot: true)
        #expect(arguments == [
            "-avd", "TetherTest-Phone", "-no-window", "-no-audio", "-no-boot-anim", "-port", "5610", "-no-snapshot-load",
        ])
    }

    @Test func consoleDiscoveryWorksWithoutAnnouncements() throws {
        let listeners = [
            EmulatorListener(processID: 101, consolePort: 5610),
            EmulatorListener(processID: 102, consolePort: 5612),
            EmulatorListener(processID: 103, consolePort: 5614),
        ]
        let running = AndroidSDK.runningEmulators(announced: [], listeners: listeners) { port in
            [5610: "TetherTest-Phone\r\n", 5612: "  "][port]
        }
        #expect(running.count == 1)
        let emulator = try #require(running.first)
        #expect(emulator.avdName == "TetherTest-Phone")
        #expect(emulator.processID == 101)
        #expect(emulator.serial == "emulator-5610")
        #expect(emulator.adbPort == 5611)
        #expect(emulator.grpcPort == nil && emulator.grpcToken == nil)
    }

    @Test func discoveryKeepsAnnouncedCredentialsAndFindsOtherEmulators() throws {
        let announced = try #require(RunningEmulator(fileName: "pid_4242.ini", contents: try Fixture.text("running/pid_4242.ini")))
        let listeners = [
            EmulatorListener(processID: announced.processID, consolePort: announced.consolePort),
            EmulatorListener(processID: 101, consolePort: 5598),
        ]
        let running = AndroidSDK.runningEmulators(announced: [announced], listeners: listeners) { port in
            #expect(port == 5598)
            return "TetherTest-Fold"
        }
        #expect(running.map(\.avdName) == ["TetherTest-Fold", announced.avdName])
        #expect(running.last == announced)
    }

    private let panels = """
        Display 9300000000000000002 (HWC display 1): port=1 pnpId=GGL displayName="EMU_display_1"
        Display 9100000000000000001 (HWC display 0): port=0 pnpId=GGL displayName="EMU_display_0"
        """

    @Test func screencapUsesThePoweredPanelAndNotTheFirstListedPanel() {
        let displays = AdbScreencap.displays(panels)
        #expect(displays.map(\.hardwareID) == [1, 0])
        let inner = AdbScreencap(displays: displays, displayInfo: """
            DisplayDeviceInfo{"Screen": uniqueId="local:9300000000000000002", state OFF, committedState OFF}
            DisplayDeviceInfo{"Screen": uniqueId="local:9100000000000000001", state ON, committedState ON}
            """, preferred: 1)
        #expect(inner.command(png: false) == "screencap -d 9100000000000000001")
        #expect(inner.command(png: true) == "screencap -p -d 9100000000000000001")
        let cover = AdbScreencap(displays: displays, displayInfo: """
            mBaseDisplayInfo=DisplayInfo{"Screen", displayId 0, uniqueId "local:9300000000000000002"}
            """)
        #expect(cover.command(png: true) == "screencap -p -d 9300000000000000002")
        #expect(AdbScreencap(displays: displays, displayInfo: "").displayID == 9100000000000000001)
        #expect(AdbScreencap(displays: displays, displayInfo: "", preferred: 1).displayID == 9300000000000000002)
    }

    @Test func screencapFollowsTheSelectedPanelWhenBothAreOn() {
        let displays = AdbScreencap.displays(panels)
        let info = """
            DisplayDeviceInfo{"Screen": uniqueId="local:9100000000000000001", state ON}
            DisplayDeviceInfo{"Screen": uniqueId="local:9300000000000000002", state ON}
            mBaseDisplayInfo=DisplayInfo{"Screen", displayId 0, uniqueId "local:9100000000000000001"}
            """
        let primary = AdbScreencap(displays: displays, displayInfo: info)
        let cover = AdbScreencap(displays: displays, displayInfo: info, preferred: 1)
        #expect(primary.command(png: false) == "screencap -d 9100000000000000001")
        #expect(cover.command(png: true) == "screencap -p -d 9300000000000000002")
    }

    @Test func screencapKeepsPlainCommandForSingleOrUnavailableDisplay() {
        for listing in ["Display 203 (HWC display 0): port=0", "permission denied", "Display not-a-number"] {
            let capture = AdbScreencap(displays: AdbScreencap.displays(listing), displayInfo: "")
            #expect(capture.command(png: false) == "screencap")
            #expect(capture.command(png: true) == "screencap -p")
        }
    }

    @Test func pngDecoderSkipsWarningLinesButRequiresACompleteSignature() throws {
        let png = try #require(Data(base64Encoded: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="))
        let warning = Data("[Warning] Multiple displays were found, but no display id was specified!\r\n".utf8)
        #expect(AndroidSession.decodePNG(png)?.width == 1)
        #expect(AndroidSession.decodePNG(warning + png)?.height == 1)
        #expect(AndroidSession.decodePNG(warning + png.prefix(4)) == nil)
    }
}
