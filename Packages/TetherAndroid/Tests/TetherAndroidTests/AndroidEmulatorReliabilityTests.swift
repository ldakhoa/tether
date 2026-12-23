import Foundation
import Synchronization
import Testing
import TetherCore

@testable import TetherAndroid

struct AndroidEmulatorReliabilityTests {
    private final class ScriptedTransport: AdbTransport {
        private let closed = Mutex(false)
        private let replies: Mutex<[(String, Data)]>

        init(_ script: [(String, Data)]) {
            replies = Mutex(script)
        }

        var isClosed: Bool { closed.withLock { $0 } }
        func close() { closed.withLock { $0 = true } }

        func shell(_ command: String, timeout: Duration) async throws -> ShellResult {
            guard let (expected, output) = replies.withLock({ $0.isEmpty ? nil : $0.removeFirst() }) else {
                throw URLError(.networkConnectionLost)
            }
            #expect(command == expected)
            return ShellResult(standardOutput: output, standardError: Data(), exitStatus: 0)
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
        let adb = ScriptedTransport(["", "1\n"].map { ("getprop sys.boot_completed", Data($0.utf8)) })
        var connection: (any AdbTransport)? = adb
        let starting = await AndroidBackend.hasFinishedBooting(emulator, connection: &connection)
        #expect(!starting)
        try #require(connection as? ScriptedTransport === adb)
        let booted = await AndroidBackend.hasFinishedBooting(emulator, connection: &connection)
        #expect(booted)
        #expect(!adb.isClosed)
        try #require(connection as? ScriptedTransport === adb)
        let disconnected = await AndroidBackend.hasFinishedBooting(emulator, connection: &connection)
        #expect(!disconnected)
        #expect(adb.isClosed)
        #expect(connection == nil)
    }

    @Test func anEmulatorIsReadyOnceItsRealHomeScreenIsInFront() {
        func ready(_ setUp: String, _ home: String, _ focus: String) -> Bool {
            AndroidParsing.homeShows("set_up=\(setUp)\nhome=\(home)\n  mCurrentFocus=\(focus)\n")
        }
        let launcher = "com.example.launcher/.Launcher"
        #expect(ready("1", launcher, "Window{d56fc85 u0 com.example.launcher/com.example.launcher.Launcher}"))
        // What a new emulator says in the seconds after `sys.boot_completed`, in this order.
        let standIn = "Window{4d1dafe u0 com.android.settings/com.android.settings.FallbackHome}"
        #expect(!ready("0", "com.android.settings/.FallbackHome", standIn))
        #expect(!ready("1", "com.android.settings/.FallbackHome", standIn))
        #expect(!ready("0", "com.example.setup/.DefaultActivity", "null"))
        #expect(!ready("1", launcher, "null"))
        #expect(!ready("1", launcher, "Window{1f u0 ImmersiveModeConfirmation}"))
        #expect(!ready("1", launcher, "Window{2f u0 Application Not Responding: com.android.systemui}"))
        #expect(!ready("1", launcher, "Window{3f u0 com.example.app/.Main}"))
        #expect(!ready("1", "No activity found", "null"))
        #expect(!AndroidParsing.homeShows(""))
    }

    @Test func textAndroidMayHaveDroppedForItsAgeIsNotCalledTyped() async throws {
        let command = "input text 'a'"
        let adb = ScriptedTransport([(command, Data()), (command, Data())])
        try await AndroidInjectedKeys.type(command, operation: "typing", over: adb)
        await #expect(throws: DeviceError.self) {
            try await AndroidInjectedKeys.type(command, operation: "typing", over: adb, staleAfter: .zero)
        }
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

    /// The display is still while the emulator sends the same picture again, and not once a
    /// panel moves by one pixel.
    @Test func fingerprintTellsAMovedPictureFromARepeatedOne() {
        let width = 64, height = 48
        func picture(panelAt left: Int) -> [UInt32] {
            var pixels = [UInt32](repeating: 0xFFFF_FFFF, count: width * height)
            for y in 8..<40 {
                for x in left..<(left + 20) { pixels[y * width + x] = x == left ? 0xFF33_3333 : 0xFF88_8888 }
            }
            return pixels
        }
        func fingerprint(_ pixels: [UInt32]) -> UInt64 {
            pixels.withUnsafeBytes { AndroidDisplay.fingerprint($0.baseAddress!, width: width, height: height) }
        }
        #expect(fingerprint(picture(panelAt: 10)) == fingerprint(picture(panelAt: 10)))
        #expect(fingerprint(picture(panelAt: 10)) != fingerprint(picture(panelAt: 11)))
        #expect(fingerprint(picture(panelAt: 10)) != fingerprint(picture(panelAt: 12)))
    }

    /// A picture that has not changed since a tap is about to answer it, for a moment.
    @Test func aTapIsGivenTimeToStartAnAnimation() {
        let start = ContinuousClock.now
        let at = { (ms: Int) in start + .milliseconds(ms) }
        // No input: still since the last change.
        #expect(AndroidDisplay.stillness(changedAt: at(0), inputAt: nil, now: at(500)) == .milliseconds(500))
        // Tapped at 400 ms, nothing drawn yet: not still for the first 120 ms.
        #expect(AndroidDisplay.stillness(changedAt: at(0), inputAt: at(400), now: at(450)) == .zero)
        #expect(AndroidDisplay.stillness(changedAt: at(0), inputAt: at(400), now: at(600)) == .milliseconds(200))
        // The app drew at 430 ms: still since then.
        #expect(AndroidDisplay.stillness(changedAt: at(430), inputAt: at(400), now: at(450)) == .milliseconds(20))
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

    @Test func theAdbPortIsOnlyGivenForOneRunningEmulator() {
        func emulator(_ name: String, console: Int) -> RunningEmulator {
            RunningEmulator(listener: EmulatorListener(processID: Int32(console), consolePort: console), avdName: name)
        }
        let running = [
            emulator("TetherTest-Phone", console: 5610), emulator("TetherTest-Twin", console: 5612),
            emulator("TetherTest-Twin", console: 5614),
        ]
        #expect(EmulatorAdb.port(of: "TetherTest-Phone", among: running) == 5611)
        #expect(EmulatorAdb.port(of: "TetherTest-Twin", among: running) == nil)
        #expect(EmulatorAdb.port(of: "TetherTest-Gone", among: running) == nil)
    }

    @Test func theAdbPortOfAWorkersEmulatorIsOnlyGivenToThatWorker() throws {
        let name = "TetherTest-Fleet-CI-" + UUID().uuidString
        let running = [RunningEmulator(listener: EmulatorListener(processID: 101, consolePort: 5610), avdName: name)]
        #expect(EmulatorAdb.port(of: DeviceID(name), among: running, startedHere: { $0 == 101 }) == 5611)
        #expect(EmulatorAdb.port(of: DeviceID(name), among: running, startedHere: { _ in false }) == nil)
        let child = Process()
        child.executableURL = URL(filePath: "/bin/sleep")
        child.arguments = ["60"]
        try child.run()
        defer { child.terminate() }
        #expect(EmulatorAdb.isChild(child.processIdentifier))
        #expect(!EmulatorAdb.isChild(getppid()))
    }

    @Test func thePortsOfAdbAndEmulatorsAreKnown() {
        for port: UInt16 in [5037, 5554, 5555, 5585, 5600, 5681] {
            #expect(AndroidToolPorts.include(port, environment: [:]), "\(port)")
        }
        for port: UInt16 in [5038, 5553, 5586, 5599, 5682, 8081] {
            #expect(!AndroidToolPorts.include(port, environment: [:]), "\(port)")
        }
        let moved = ["ANDROID_ADB_SERVER_PORT": "5038"]
        #expect(AndroidToolPorts.include(5038, environment: moved))
        #expect(AndroidToolPorts.include(5037, environment: moved))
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

    @Test func pollingRefreshesThePanelAfterABrokenFrame() async throws {
        let listing = "dumpsys SurfaceFlinger --display-id"
        let info = "dumpsys display | grep -E 'DisplayDeviceInfo|mBaseDisplayInfo='"
        let cover = Data("DisplayDeviceInfo{uniqueId=local:9300000000000000002, state ON}".utf8)
        var frame = Data("[Warning] Multiple displays were found\n".utf8)
        for value: UInt32 in [16, 32, 1, 0] { frame.appendLE(value) }
        frame.append(Data(repeating: 0xff, count: 16 * 32 * 4))
        let adb = ScriptedTransport([
            (listing, Data()), ("screencap", frame.dropLast()),
            (listing, Data(panels.utf8)), (info, cover), ("screencap -d 9300000000000000002", frame),
        ])
        let display = AdbPollingDisplay(adb: adb, info: .init(pixelSize: CGSize(width: 64, height: 64), scale: 2))
        display.start()
        defer { display.invalidate() }
        let deadline = ContinuousClock.now + .seconds(4)
        while display.latestFrame == nil && ContinuousClock.now < deadline { try await Task.sleep(for: .milliseconds(10)) }
        #expect(display.latestFrame?.sequence == 1)
        #expect(display.info.pixelSize == CGSize(width: 16, height: 32))
    }

    @Test func rawCaptureLocatesPixelsAfterDisplayWarnings() throws {
        let warning = "[Warning] Multiple displays were found, but no display id was specified!"
        let pixels = Data(repeating: 0xab, count: 10 * 2 * 4)
        for prefix in ["", warning + "\n", warning + "\r\nUse -d.\r\nSee dumpsys SurfaceFlinger.\r\n"] {
            for colorSpace in [false, true] {
                var frame = Data(prefix.utf8)
                frame.appendLE(UInt32(10))
                frame.appendLE(UInt32(2))
                frame.appendLE(UInt32(1))
                if colorSpace { frame.appendLE(UInt32(0)) }
                frame.append(pixels)
                let layout = try #require(AdbScreencap.RawLayout(frame))
                #expect(layout.width == 10)
                #expect(layout.height == 2)
                #expect(frame.dropFirst(layout.pixelOffset) == pixels)
                #expect(AdbScreencap.RawLayout(frame.dropLast()) == nil)
            }
        }
    }

    @Test func rawCaptureRejectsMalformedFramesAndUnrelatedOutput() {
        let warning = Data("[Warning] Multiple displays were found\n".utf8)
        let frame = Data([1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 10, 0, 0, 0])
        for bad in [Data(), warning, Data(repeating: 0, count: 16), Data(repeating: 255, count: 16),
            Data("failure\n".utf8) + frame, warning + Data([0, 10]) + frame,
            warning + Data(repeating: 65, count: 4096) + Data([10]) + frame] {
            #expect(AdbScreencap.RawLayout(bad) == nil)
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
