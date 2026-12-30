import CoreGraphics
import Foundation
import ImageIO
import IOSurface
import Synchronization
import TetherCore
import Testing

@testable import TetherPhysical

/// A real device moving between Wi-Fi and USB, through a fake `devicectl` and a fake live
/// stream: nothing here starts a process, opens a capture session or touches a device.
@Suite("Following the cable")
struct ConnectionSwitchTests {
    /// Answers `devicectl` from fixtures, with the phone listed on whichever transport the test
    /// sets, and counts the listings.
    final class FakeDeviceCtl: Sendable {
        private let transport: Mutex<String>
        private let name = Mutex<String?>(nil)
        private let listings = Mutex(0)
        let lockQueries = Mutex(0)
        let lockUnavailable = Mutex(false)
        /// How many of the next lock readings fail, as they do now and then over Wi-Fi.
        let failingLockQueries = Mutex(0)
        let lockDelay = Mutex(Duration.zero)
        let unlockedSinceBoot = Mutex(true)
        let listingDelay = Mutex(Duration.zero)
        let activePanel = Mutex<String?>(nil)
        let awake = Mutex(false)
        let passcodeRequired = Mutex(true)
        let captures = Mutex<[String]>([])
        let screenshotDelay = Mutex(Duration.zero)
        /// The arguments of each run of something other than `devicectl`.
        let otherCommands = Mutex<[[String]]>([])
        /// The features the phone is listed with.
        let features: [String]
        /// The phone's address on its CoreDevice tunnel, when it has one.
        let tunnelAddress: Mutex<String?>
        /// The phone's model, or nil for the fixture's.
        let model: String?

        init(
            transport: String, features: [String] = ["com.apple.coredevice.feature.capturescreenshot"], tunnelAddress: String? = nil,
            model: String? = nil
        ) {
            self.transport = Mutex(transport)
            self.features = features
            self.tunnelAddress = Mutex(tunnelAddress)
            self.model = model
        }

        var listCount: Int { listings.withLock { $0 } }
        func setTransport(_ value: String) { transport.withLock { $0 = value } }
        func setName(_ value: String) { name.withLock { $0 = value } }
        func setLocked(_ locked: Bool) { passcodeRequired.withLock { $0 = locked } }

        var runner: DeviceCtl.Runner {
            { [self] _, arguments, _, _ in
                guard arguments.first == "devicectl", let flag = arguments.firstIndex(of: "--json-output") else {
                    otherCommands.withLock { $0.append(arguments) }
                    return ProcessOutput(status: 0, standardOutput: Data(), standardError: Data())
                }
                let command = Array(arguments[1..<flag])
                let body: Data
                if command.starts(with: ["list", "devices"]) {
                    listings.withLock { $0 += 1 }
                    try await Task.sleep(for: listingDelay.withLock { $0 })
                    body = try Self.listing(transport: transport.withLock { $0 }, features: features,
                                            tunnelAddress: tunnelAddress.withLock { $0 }, model: model, name: name.withLock { $0 })
                } else if command.starts(with: ["device", "info", "lockState"]) {
                    lockQueries.withLock { $0 += 1 }
                    try await Task.sleep(for: lockDelay.withLock { $0 })
                    let fails = failingLockQueries.withLock { count in
                        defer { count = max(0, count - 1) }
                        return count > 0
                    }
                    if fails { throw DeviceError.operationFailed("lock state unavailable") }
                    if !unlockedSinceBoot.withLock({ $0 }) {
                        body = Data(#"{"info":{"outcome":"success"},"result":{"unlockedSinceBoot":false,"passcodeRequired":true}}"#.utf8)
                    } else if lockUnavailable.withLock({ $0 }) {
                        throw DeviceError.operationFailed("lock state unavailable")
                    } else if passcodeRequired.withLock({ $0 }) {
                        body = try Fixture.data("lockState")
                    } else {
                        body = Data(#"{"info":{"outcome":"success"},"result":{"unlockedSinceBoot":true,"passcodeRequired":false}}"#.utf8)
                    }
                } else if command.starts(with: ["device", "info", "displays"]), let panel = activePanel.withLock({ $0 }) {
                    body = Data("""
                        {"info":{"jsonVersion":5,"outcome":"success"},"result":{
                          "orientation":{"currentDeviceNonFlatOrientation":"\(panel == "inner" ? "landscapeRight" : "portrait")"},
                          "displays":[
                            {"type":{"wireless":{}},"active":true,"uniqueId":"wireless","displayId":4},
                            {"type":{"integrated":{}},"active":\(panel == "cover"),"primary":true,"displayId":1,
                             "uniqueId":"cover","nativeSize":[1398,2034],"pointScale":3},
                            {"type":{"integrated":{}},"active":\(panel == "inner"),"primary":false,"displayId":2,
                             "uniqueId":"inner","nativeSize":[1878,2670],"bounds":[[0,0],[2007,2853]],"pointScale":3}
                          ]}}
                        """.utf8)
                } else if command.starts(with: ["device", "capture", "screenshot"]) {
                    // Only a device with several panels is asked for one of them.
                    let hasPanels = activePanel.withLock { $0 } != nil
                    let panel = hasPanels ? command[try #require(command.firstIndex(of: "--display-unique-id")) + 1] : "main"
                    captures.withLock { $0.append(panel) }
                    try await Task.sleep(for: screenshotDelay.withLock { $0 })
                    let path = command[try #require(command.firstIndex(of: "--destination")) + 1]
                    let output = try #require(CGImageDestinationCreateWithURL(URL(fileURLWithPath: path) as CFURL, "public.png" as CFString, 1, nil))
                    let context = try #require(CGContext(data: nil, width: panel == "inner" ? 6 : 2, height: 4, bitsPerComponent: 8,
                        bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
                    CGImageDestinationAddImage(output, try #require(context.makeImage()), nil)
                    try #require(CGImageDestinationFinalize(output))
                    body = try Fixture.data("screenshot")
                } else if command.starts(with: ["device", "info", "displays"]) {
                    let displays = try Fixture.data("displays")
                    if awake.withLock({ $0 }) {
                        body = Data(String(decoding: displays, as: UTF8.self).replacingOccurrences(of: "inactiveOn", with: "activeOn").utf8)
                    } else {
                        body = displays
                    }
                } else {
                    body = Data(#"{"info":{"jsonVersion":5,"outcome":"success"},"result":{}}"#.utf8)
                }
                try body.write(to: URL(fileURLWithPath: arguments[flag + 1]))
                return ProcessOutput(status: 0, standardOutput: Data(), standardError: Data())
            }
        }

        /// The fixture's phone alone, connected over `transport` ("wired" or "localNetwork"),
        /// with `features` (by default those of a connected phone that takes screenshots).
        static func listing(
            transport: String, features: [String] = ["com.apple.coredevice.feature.capturescreenshot"], tunnelAddress: String? = nil,
            model: String? = nil, name: String? = nil
        ) throws -> Data {
            let data = try Fixture.data("list-devices")
            var root = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
            var result = try #require(root["result"] as? [String: Any])
            let devices = try #require(result["devices"] as? [[String: Any]])
            var phone = try #require(devices.first { $0["identifier"] as? String == Fixture.phoneID })
            var connection = phone["connectionProperties"] as? [String: Any] ?? [:]
            connection["transportType"] = transport
            connection["tunnelState"] = "connected"
            if let tunnelAddress { connection["tunnelIPAddress"] = tunnelAddress }
            phone["connectionProperties"] = connection
            if var properties = phone["properties"] as? [String: Any], var inner = properties["connection"] as? [String: Any] {
                inner["transportType"] = transport
                inner["state"] = "connected"
                properties["connection"] = inner
                phone["properties"] = properties
            }
            if let model, var properties = phone["properties"] as? [String: Any], var hardware = properties["hardware"] as? [String: Any] {
                hardware["productType"] = model
                properties["hardware"] = hardware
                phone["properties"] = properties
            }
            if let name, var properties = phone["properties"] as? [String: Any], var state = properties["state"] as? [String: Any] {
                state["name"] = name
                properties["state"] = state
                phone["properties"] = properties
            }
            phone["capabilities"] = features.map { ["featureIdentifier": $0, "name": $0] }
            result["devices"] = [phone]
            root["result"] = result
            return try JSONSerialization.data(withJSONObject: root)
        }
    }

    /// A second phone with the name of the first is listed while the first one's screen is looked for.
    /// The options leave it out, and still its screen is not taken for the first one's. Once the second
    /// is gone and the first listed on the cable, the name is enough, though both stay listed.
    @Test func aSourceIsMatchedAgainstTheDevicesKnownAtEachLook() async throws {
        /// How the two are connected: the second is listed only once it is set.
        let transports = Mutex<(first: String, second: String??)>(("wired", nil))
        let runner: DeviceCtl.Runner = { _, arguments, _, _ in
            let flag = try #require(arguments.firstIndex(of: "--json-output"))
            var root = try #require(JSONSerialization.jsonObject(with: FakeDeviceCtl.listing(transport: transports.withLock { $0.first })) as? [String: Any])
            var result = try #require(root["result"] as? [String: Any])
            var devices = try #require(result["devices"] as? [[String: Any]])
            if let second = transports.withLock({ $0.second }) {
                let text = String(decoding: try JSONSerialization.data(withJSONObject: devices[0]), as: UTF8.self)
                    .replacingOccurrences(of: "00000000A001", with: "00000000A009")
                var twin = try #require(JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
                twin["connectionProperties"] = nil
                var properties = try #require(twin["properties"] as? [String: Any])
                properties["connection"] = ["pairingState": "paired", "transportType": second].compactMapValues { $0 }
                twin["properties"] = properties
                devices.append(twin)
            }
            result["devices"] = devices
            root["result"] = result
            try JSONSerialization.data(withJSONObject: root).write(to: URL(fileURLWithPath: arguments[flag + 1]))
            return ProcessOutput(status: 0, standardOutput: Data(), standardError: Data())
        }
        let udid = "00000000-000000000000A001"
        let backend = PhysicalDeviceBackend(options: PhysicalBackendOptions(onlyUDIDs: [udid]), deviceCtl: DeviceCtl(runner: runner))
        let known = backend.knownDevices
        #expect(try await backend.devices().count == 1)
        #expect(known.all.map(\.transport) == ["wired"])

        // The source appears only after the second listing.
        let appeared = Mutex(false)
        let search = Task {
            try await ScreenCaptureSources.find(
                udid: udid, coreDeviceID: Fixture.phoneID, name: "Test iPhone", wait: .seconds(3), every: .milliseconds(10),
                sources: { appeared.withLock { $0 } ? [(uniqueID: "unrelated-id", name: "Test iPhone")] : [] },
                known: { known.all })
        }
        transports.withLock { $0.second = .some("wired") }
        #expect(try await backend.devices().count == 1)
        #expect(known.all.map(\.name) == ["Test iPhone", "Test iPhone"])
        appeared.withLock { $0 = true }
        await #expect(throws: ScreenCaptureSources.NoMatch.nameOfAnotherDevice) { try await search.value }

        // The second is gone, but the first is not listed on the cable yet; the next listing has it.
        transports.withLock { $0 = ("localNetwork", .some(nil)) }
        _ = try await backend.devices()
        let looks = Mutex(0)
        let late = Task {
            try await ScreenCaptureSources.find(
                udid: udid, coreDeviceID: Fixture.phoneID, name: "Test iPhone", wait: .seconds(30), every: .milliseconds(10),
                sources: {
                    looks.withLock { $0 += 1 }
                    return [(uniqueID: "unrelated-id", name: "Test iPhone")]
                }, known: { known.all })
        }
        while looks.withLock({ $0 }) < 3 { try await Task.sleep(for: .milliseconds(5)) }
        #expect(known.all.map(\.transport) == ["localNetwork", nil])
        transports.withLock { $0.first = "wired" }
        _ = try await backend.devices()
        #expect(try await late.value.key == .name)
    }

    /// Stands in for the USB screen-capture stream.
    final class FakeCapture: OnDemandDisplay, DeviceAudioPreview {
        let info = DisplayInfo(pixelSize: CGSize(width: 1320, height: 2868), scale: 3)
        let video = Broadcaster<DisplayFrame>(delivery: .latestOnly, replaysLatest: true)
        var latestFrame: DisplayFrame? { video.latest }
        private let viewers = Mutex(0)
        var isRunning: Bool { viewers.withLock { $0 > 0 } }
        private let audio = Mutex(false)
        var previewsAudio: Bool { audio.withLock { $0 } }

        func setAudioPreviewEnabled(_ enabled: Bool, preferred: Bool) {
            audio.withLock { $0 = enabled }
        }

        init(frame: DisplayFrame? = nil) {
            if let frame { video.send(frame) }
        }

        private let stopped = Mutex<CaptureStop?>(nil)
        var stop: CaptureStop? { stopped.withLock { $0 } }

        func setStop(_ stop: CaptureStop?) { stopped.withLock { $0 = stop } }

        func close() { video.finish() }

        func frames() -> AsyncStream<DisplayFrame> {
            viewers.withLock { $0 += 1 }
            return video.stream { [weak self] in self?.viewers.withLock { $0 -= 1 } }
        }
    }

    /// Opens a `FakeCapture` while the test allows it, and counts the attempts.
    final class FakeCaptureSource: Sendable {
        private let available: Mutex<Bool>
        private let attempts = Mutex(0)
        /// Opening takes this long, whether it is still wanted or not.
        let openingDelay = Mutex(Duration.zero)
        /// What each capture shows from the start.
        private let frame: Mutex<DisplayFrame?>
        private let latest = Mutex<FakeCapture?>(nil)

        init(available: Bool = true, frame: DisplayFrame? = nil) {
            self.available = Mutex(available)
            self.frame = Mutex(frame)
        }

        var openCount: Int { attempts.withLock { $0 } }
        /// The capture opened last.
        var last: FakeCapture? { latest.withLock { $0 } }

        func setAvailable(_ value: Bool) { available.withLock { $0 = value } }
        /// What the captures opened from now on show.
        func setFrame(_ value: DisplayFrame?) { frame.withLock { $0 = value } }

        var opener: PhysicalDeviceSession.CaptureOpener {
            { [self] record, _ in
                attempts.withLock { $0 += 1 }
                let delay = openingDelay.withLock { $0 }
                if delay > .zero { await Task.detached { try? await Task.sleep(for: delay) }.value }
                guard record.descriptor.connection == .usb, available.withLock({ $0 }) else { return nil }
                let capture = FakeCapture(frame: frame.withLock { $0 })
                latest.withLock { $0 = capture }
                return capture
            }
        }
    }

    /// Starts a synthetic device's stream over the loopback interface, unless the test has another
    /// answer in store for a start, and keeps count. Whichever profile is asked for, the pictures are
    /// coded in 4:2:0, which every Mac codes and decodes: these tests are about when a stream is
    /// started, not about its pictures.
    final class FakeStreamSource: Sendable {
        enum Answer: Sendable {
            /// A stream that runs until it is stopped.
            case streams
            /// A stream that loses so many of its packets.
            case loses(Double)
            /// A stream that ends by itself once its first picture was decoded, and whose sender takes
            /// until `stopsMayEnd` to stop.
            case dies
            /// Another viewer has the device's stream server.
            case isBusy
            case refuses
            /// No answer for as long as the start is wanted.
            case hangs
        }

        private struct State {
            var answers: [Answer]
            var usual: Answer
            var profiles: [DeviceStreamProfile] = []
            var isStill = false
        }

        private let state: Mutex<State>
        /// The stream's picture, in pixels.
        private let size: (width: Int, height: Int)
        /// The size it answers with; nil is the picture's.
        private let answering: PanelResolution?
        /// Signalled by the test to let the sender of a stream that died finish stopping.
        let stopsMayEnd = DispatchSemaphore(value: 0)

        /// - Parameters:
        ///   - answers: To the first starts, in order.
        ///   - usual: To every later one.
        init(_ answers: [Answer] = [], then usual: Answer = .streams, size: (width: Int, height: Int) = (752, 1334),
             answering: PanelResolution? = nil) {
            state = Mutex(State(answers: answers, usual: usual))
            self.size = size
            self.answering = answering
        }

        /// The profile of each start so far.
        var profiles: [DeviceStreamProfile] { state.withLock { $0.profiles } }
        var startCount: Int { profiles.count }

        func setUsual(_ answer: Answer) { state.withLock { $0.usual = answer } }
        func setStill(_ still: Bool) { state.withLock { $0.isStill = still } }

        private struct Starter: DeviceStreamStarter {
            let answer: Answer
            let synthetic: SyntheticStreamStarter
            let stopsMayEnd: DispatchSemaphore

            func start(host: String, port: UInt16, active: () -> Bool) -> (answer: DeviceStreamAnswer, sender: any DeviceStreamSender)? {
                switch answer {
                case .streams, .loses: return synthetic.start(host: host, port: port, active: active)
                case .dies:
                    guard let (answer, sender) = synthetic.start(host: host, port: port, active: active) else { return nil }
                    return (answer, Dying(sender: sender, report: synthetic.report, stopsMayEnd: stopsMayEnd))
                case .isBusy:
                    var busy = DeviceStreamAnswer(port: 0, sender: 0, receiver: 0)
                    busy.error = "The device is already streaming its screen to another viewer."
                    busy.busy = true
                    return (busy, Stopped())
                case .refuses: return nil
                case .hangs:
                    while active() { usleep(5000) }
                    return nil
                }
            }
        }

        private final class Stopped: DeviceStreamSender {
            var isRunning: Bool { false }
            func stop() {}
        }

        private final class Dying: DeviceStreamSender {
            let sender: any DeviceStreamSender
            let report: SyntheticSenderReport
            let stopsMayEnd: DispatchSemaphore
            private let stopped = Mutex(false)

            init(sender: any DeviceStreamSender, report: SyntheticSenderReport, stopsMayEnd: DispatchSemaphore) {
                self.sender = sender
                self.report = report
                self.stopsMayEnd = stopsMayEnd
            }

            var isRunning: Bool { sender.isRunning && report.values.acknowledgements == 0 }

            func stop() {
                guard !stopped.withLock({ old in defer { old = true }; return old }) else { return }
                sender.stop()
                _ = stopsMayEnd.wait(timeout: .now() + 30)
                stopsMayEnd.signal()
            }
        }

        var starter: PhysicalDeviceSession.StreamStarter {
            { [self] profile in
                let answer = state.withLock { state in
                    state.profiles.append(profile)
                    return state.answers.isEmpty ? state.usual : state.answers.removeFirst()
                }
                var synthetic = SyntheticStreamStarter(profile: .standard, width: size.width, height: size.height, megabits: 4)
                synthetic.isStill = { [self] in state.withLock { $0.isStill } }
                synthetic.answeredSize = answering
                if case .loses(let part) = answer { synthetic.conditions.loss = part }
                return Starter(answer: answer, synthetic: synthetic, stopsMayEnd: stopsMayEnd)
            }
        }
    }

    private static let fastTiming = PhysicalDeviceBackend.WatchTiming(
        firstListingDelay: .milliseconds(10), settleInterval: .milliseconds(30), settleWindow: .milliseconds(600), tick: .milliseconds(10)
    )

    /// Whether `condition` came true; only one that never would takes the whole half minute.
    private static func reaches(_ condition: () -> Bool) async throws -> Bool {
        let start = ContinuousClock.now
        while ContinuousClock.now - start < .seconds(30) {
            if condition() { return true }
            try await Task.sleep(for: .milliseconds(10))
        }
        return condition()
    }

    private func backend(
        _ deviceCtl: FakeDeviceCtl, capture: FakeCaptureSource, pollInterval: Duration = .seconds(3600),
        captureRetry: Duration = .seconds(3600), settleWindow: Duration = fastTiming.settleWindow,
        now: @escaping @Sendable () -> ContinuousClock.Instant = { ContinuousClock.now }
    ) -> PhysicalDeviceBackend {
        var timing = Self.fastTiming
        timing.captureRetry = captureRetry
        timing.settleWindow = settleWindow
        timing.now = now
        return PhysicalDeviceBackend(
            options: PhysicalBackendOptions(pollInterval: pollInterval),
            deviceCtl: DeviceCtl(runner: deviceCtl.runner),
            timing: timing,
            captureOpener: capture.opener
        )
    }

    private static let phone = DeviceID(Fixture.phoneID)

    @Test("Simultaneous lists share work but a subsequent request checks for new devices")
    func overlappingLists() async throws {
        let fake = FakeDeviceCtl(transport: "wired")
        fake.listingDelay.withLock { $0 = .milliseconds(100) }
        let backend = backend(fake, capture: FakeCaptureSource())
        async let first = backend.devices()
        async let second = backend.devices()
        let (a, b) = try await (first, second)
        #expect(a == b && !a.isEmpty)
        #expect(fake.listCount == 1)
        _ = try await backend.devices()
        #expect(fake.listCount == 2)
        #expect(fake.lockQueries.withLock { $0 } == 1)
    }

    @Test("Failed lock reads cool down only for listings and only on the same connection")
    func lockReadFailure() async throws {
        let fake = FakeDeviceCtl(transport: "wired")
        fake.lockUnavailable.withLock { $0 = true }
        let backend = backend(fake, capture: FakeCaptureSource())
        for _ in 0..<4 { _ = try await backend.devices() }
        #expect(fake.lockQueries.withLock { $0 } == 1)
        #expect(await backend.isLocked(Self.phone) == nil)
        #expect(fake.lockQueries.withLock { $0 } == 2)
        fake.setTransport("localNetwork")
        _ = try await backend.devices()
        #expect(fake.lockQueries.withLock { $0 } == 3)
        fake.lockUnavailable.withLock { $0 = false }
        #expect(await backend.isLocked(Self.phone) == true)
        #expect(fake.lockQueries.withLock { $0 } == 4)
    }

    @Test("A failed lock read is retried after its short lifetime")
    func retryLockRead() async throws {
        let fake = FakeDeviceCtl(transport: "wired")
        fake.lockUnavailable.withLock { $0 = true }
        var timing = Self.fastTiming
        timing.lockFailureLifetime = .zero
        let backend = PhysicalDeviceBackend(deviceCtl: DeviceCtl(runner: fake.runner), timing: timing)
        _ = try await backend.devices()
        _ = try await backend.devices()
        let start = ContinuousClock.now
        while fake.lockQueries.withLock({ $0 }) < 2, ContinuousClock.now - start < .seconds(5) { try await Task.sleep(for: .milliseconds(10)) }
        #expect(fake.lockQueries.withLock { $0 } == 2)
    }

    @Test("A device slow to give its lock state holds up the first list briefly and later ones not at all")
    func slowLockRead() async throws {
        let fake = FakeDeviceCtl(transport: "localNetwork")
        fake.lockDelay.withLock { $0 = .seconds(60) }
        var timing = Self.fastTiming
        timing.firstLockWait = .milliseconds(100)
        let backend = PhysicalDeviceBackend(deviceCtl: DeviceCtl(runner: fake.runner), timing: timing)
        let start = ContinuousClock.now
        for _ in 0..<3 {
            #expect(try await backend.devices().first?.state == .booted)
        }
        #expect(ContinuousClock.now - start < .seconds(30))
        // One question is enough while the device has not answered it.
        #expect(fake.lockQueries.withLock { $0 } == 1)
    }

    @Test("The connection a lock read opens does not make the next list ask again")
    func lockReadOpensAConnection() async throws {
        let fake = FakeDeviceCtl(transport: "localNetwork")
        let backend = backend(fake, capture: FakeCaptureSource())
        _ = try await backend.devices()
        for address in ["fd00::1", nil] {
            fake.tunnelAddress.withLock { $0 = address }
            _ = try await backend.devices()
        }
        #expect(await backend.isLocked(Self.phone) == true)
        #expect(fake.lockQueries.withLock { $0 } == 1)

        // A connection made since the last answer: the device may have restarted.
        fake.tunnelAddress.withLock { $0 = "fd00::2" }
        _ = try await backend.devices()
        #expect(await backend.isLocked(Self.phone) == true)
        #expect(fake.lockQueries.withLock { $0 } == 2)
    }

    @Test("A list that did not wait for the lock state is corrected when the state arrives")
    func lateLockRead() async throws {
        let fake = FakeDeviceCtl(transport: "localNetwork")
        fake.unlockedSinceBoot.withLock { $0 = false }
        fake.lockDelay.withLock { $0 = .milliseconds(300) }
        var timing = Self.fastTiming
        timing.firstLockWait = .zero
        let backend = PhysicalDeviceBackend(
            options: PhysicalBackendOptions(pollInterval: .seconds(3600)), deviceCtl: DeviceCtl(runner: fake.runner), timing: timing)
        var states: [DeviceState] = []
        for await devices in backend.deviceChanges() {
            guard let state = devices.first?.state else { continue }
            states.append(state)
            if state == .unavailable { break }
        }
        #expect(states == [.booted, .unavailable])
    }

    /// White, unless told otherwise. The fake's screenshots are black.
    private func picture(width: Int, height: Int, brightness: Int32 = 255) throws -> IOSurface {
        let surface = try #require(IOSurface(properties: [.width: width, .height: height, .bytesPerElement: 4, .pixelFormat: UInt32(0x4247_5241)]))
        surface.lock(options: [], seed: nil)
        memset(surface.baseAddress, brightness, surface.bytesPerRow * surface.height)
        surface.unlock(options: [], seed: nil)
        return surface
    }

    @Test func earlyUSBVideoWaitsForTheMatchingPanel() async throws {
        let fake = FakeDeviceCtl(transport: "wired")
        fake.activePanel.withLock { $0 = "cover" }
        // Only the test moves the clock, so a slow Mac cannot make the early picture too old.
        let start = ContinuousClock.now
        let elapsed = Mutex(Duration.zero)
        let backend = backend(fake, capture: FakeCaptureSource(), now: { start + elapsed.withLock { $0 } })
        _ = try await backend.devices()
        let session = try #require(try await backend.openSession(for: Self.phone) as? PhysicalDeviceSession)
        let cover = try picture(width: 140, height: 203)
        let inner = try picture(width: 285, height: 201)
        #expect(session.routePanelFrame(DisplayFrame(surface: cover, sequence: 1)))
        #expect(!session.routePanelFrame(DisplayFrame(surface: inner, sequence: 2)))
        #expect(session.display?.latestFrame?.surface === cover)
        fake.activePanel.withLock { $0 = "inner" }
        _ = try await session.screenshot()
        let opened = try #require(session.display as? PollingDisplay)
        #expect(opened.receivingVideo)
        #expect(opened.latestFrame?.pixelSize == CGSize(width: 201, height: 285))
        let diagnostics = await session.diagnostics()
        #expect(diagnostics.mirror == "Screen capture · USB")
        #expect(diagnostics.quality == "201 × 285 px")
        let first = try #require(opened.latestFrame)
        opened.publish(try picture(width: 201, height: 285), video: true, pending: true)
        #expect(opened.latestFrame?.sequence == first.sequence)
        #expect(!session.routePanelFrame(DisplayFrame(surface: cover, sequence: 1)))
        elapsed.withLock { $0 = .milliseconds(450) }
        fake.activePanel.withLock { $0 = "cover" }
        _ = try await session.screenshot()
        #expect(session.display?.latestFrame?.surface !== cover)
        #expect(session.mirrorDescription == "Screenshots")
        await session.invalidate()
        #expect(!session.routePanelFrame(DisplayFrame(surface: cover, sequence: 1)))
    }

    @Test func foldReusesTheUSBStreamAcrossPanels() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "wired")
        deviceCtl.activePanel.withLock { $0 = "cover" }
        let cover = try picture(width: 140, height: 203)
        let inner = try picture(width: 201, height: 285)
        let capture = FakeCapture(frame: DisplayFrame(surface: cover, sequence: 1))
        let opens = Mutex(0)
        let backend = PhysicalDeviceBackend(deviceCtl: DeviceCtl(runner: deviceCtl.runner), captureOpener: { _, _ in
            opens.withLock { $0 += 1 }
            return capture
        })
        _ = try await backend.devices()
        let session = try #require(try await backend.openSession(for: Self.phone) as? PhysicalDeviceSession)
        let closed = try #require(session.display as? PollingDisplay)
        let first = Task { for await _ in closed.frames() {} }
        defer { first.cancel() }
        #expect(try await shows(cover, on: closed, from: capture))
        deviceCtl.activePanel.withLock { $0 = "inner" }
        _ = try await session.screenshot()
        let opened = try #require(session.display as? PollingDisplay)
        let second = Task { for await _ in opened.frames() {} }
        defer { second.cancel() }
        capture.video.send(DisplayFrame(surface: cover, sequence: 2))
        try await Task.sleep(for: .milliseconds(50))
        #expect(!opened.receivingVideo)
        #expect(try await shows(inner, on: opened, from: capture))
        #expect(opens.withLock { $0 } == 1)
        await session.invalidate()
    }

    /// Whether `display` comes to show `picture` while `capture` keeps sending it, as a real one does.
    ///
    /// A second after the last video picture the display goes back to screenshots. Of a picture sent only
    /// once, a busy Mac may see nothing: by the time the test looks, a screenshot has taken its place.
    private func shows(_ picture: IOSurface, on display: PollingDisplay, from capture: FakeCapture) async throws -> Bool {
        let start = ContinuousClock.now
        while display.latestFrame?.surface !== picture {
            guard ContinuousClock.now - start < .seconds(30) else { return false }
            capture.video.send(DisplayFrame(surface: picture, sequence: (capture.latestFrame?.sequence ?? 0) + 1))
            try await Task.sleep(for: .milliseconds(10))
        }
        return true
    }

    @Test func panelRecoversFromMissingSourceAndWrongPanelWithoutReconnecting() async throws {
        let fake = FakeDeviceCtl(transport: "wired")
        fake.activePanel.withLock { $0 = "inner" }
        let cover = FakeCapture(frame: DisplayFrame(surface: try picture(width: 140, height: 203), sequence: 1))
        let inner = FakeCapture(frame: DisplayFrame(surface: try picture(width: 201, height: 285), sequence: 1))
        let attempts = Mutex(0)
        let backend = PhysicalDeviceBackend(deviceCtl: DeviceCtl(runner: fake.runner), timing: Self.fastTiming, captureOpener: { _, _ in
            attempts.withLock { count -> FakeCapture? in
                count += 1
                if count == 1 { return nil }
                return count == 2 ? cover : inner
            }
        })
        _ = try await backend.devices()
        let session = try #require(try await backend.openSession(for: Self.phone) as? PhysicalDeviceSession)
        let display = try #require(session.display as? PollingDisplay)
        let consumer = Task { for await _ in display.frames() {} }
        defer { consumer.cancel() }
        let start = ContinuousClock.now
        while session.mirrorDescription == "Screenshots", ContinuousClock.now - start < .seconds(2) {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(session.mirrorDescription == "Screenshots · USB video unavailable")
        while !display.receivingVideo, ContinuousClock.now - start < .seconds(10) {
            try await Task.sleep(for: .milliseconds(20))
        }
        #expect(attempts.withLock { $0 } == 3)
        #expect(display.latestFrame?.surface === inner.latestFrame?.surface)
        #expect(session.mirrorDescription == "Screen capture · USB")
        await session.invalidate()
    }

    @Test func usbVideoTakesOverAndFallsBackOnDisconnect() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "wired")
        deviceCtl.activePanel.withLock { $0 = "inner" }
        let surface = try picture(width: 201, height: 285)
        let capture = FakeCapture(frame: DisplayFrame(surface: surface, sequence: 1))
        let backend = PhysicalDeviceBackend(deviceCtl: DeviceCtl(runner: deviceCtl.runner), captureOpener: { _, _ in capture })
        _ = try await backend.devices()
        let session = try #require(try await backend.openSession(for: Self.phone) as? PhysicalDeviceSession)
        let display = try #require(session.display as? PollingDisplay)
        session.setAudioPreviewEnabled(true)
        let consumer = Task { for await _ in display.frames() {} }
        defer { consumer.cancel() }
        let start = ContinuousClock.now
        while !display.receivingVideo, ContinuousClock.now - start < .seconds(2) { try await Task.sleep(for: .milliseconds(10)) }
        #expect(session.mirrorDescription == "Screen capture · USB")
        #expect(display.latestFrame?.surface === surface)
        #expect(session.display === display)
        #expect(capture.previewsAudio)
        deviceCtl.setTransport("localNetwork")
        _ = try await backend.devices()
        #expect(!capture.previewsAudio)
        let unplugged = ContinuousClock.now
        while display.latestFrame?.surface === surface, ContinuousClock.now - unplugged < .seconds(3) { try await Task.sleep(for: .milliseconds(20)) }
        #expect(session.mirrorDescription == "Screenshots")
        #expect(display.latestFrame?.pixelSize == CGSize(width: 4, height: 6))
        await session.invalidate()
    }

    @Test func panelPreviewUsesTheHelperShippedWithEachHost() throws {
        let files = FileManager.default
        let root = files.temporaryDirectory.resolvingSymlinksInPath().appending(path: UUID().uuidString)
        let bundle = root.appending(path: "Tether.app")
        let daemon = root.appending(path: "bin/tether-daemon")
        let appHelper = bundle.appending(path: "Contents/Helpers/tether-panel-preview")
        let daemonHelper = root.appending(path: "bin/tether-panel-preview")
        defer { try? files.removeItem(at: root) }
        for helper in [appHelper, daemonHelper] {
            try files.createDirectory(at: helper.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data().write(to: helper)
            try files.setAttributes([.posixPermissions: 0o755], ofItemAtPath: helper.path)
        }
        #expect(PhysicalDeviceBackend.panelPreview(bundle: bundle, executable: nil) == appHelper)
        #expect(PhysicalDeviceBackend.panelPreview(bundle: root, executable: daemon) == daemonHelper)
        try files.removeItem(at: daemonHelper)
        #expect(PhysicalDeviceBackend.panelPreview(bundle: root, executable: daemon) == nil)
    }

    @Test func deviceHubOnlyOpensOnRequestForTheSelectedDevice() async throws {
        let fake = FakeDeviceCtl(transport: "wired", features: [
            "com.apple.coredevice.feature.capturescreenshot", "com.apple.coredevice.feature.viewdevicescreen"
        ])
        fake.activePanel.withLock { $0 = "inner" }
        let helper = URL(fileURLWithPath: "/test/panel-preview")
        let attempts = Mutex<[[String]]>([])
        let ctl = DeviceCtl(panelPreview: helper) { executable, arguments, environment, timeout in
            if executable == helper {
                attempts.withLock { $0.append(arguments) }
                return ProcessOutput(status: 0, standardOutput: Data(), standardError: Data())
            }
            return try await fake.runner(executable, arguments, environment, timeout)
        }
        let backend = PhysicalDeviceBackend(options: PhysicalBackendOptions(), deviceCtl: ctl,
            timing: Self.fastTiming, captureOpener: FakeCaptureSource().opener)
        _ = try await backend.devices()
        let session = try #require(try await backend.openSession(for: Self.phone) as? PhysicalDeviceSession)
        #expect(session.canOpenDeviceHub)
        #expect(attempts.withLock { $0.isEmpty })
        try await session.openDeviceHub()
        #expect(attempts.withLock { $0 } == [["--view-screen", Fixture.phoneID]])
        await session.invalidate()
    }

    @Test func failedPreviewFallsBackOnceAndKeepsTargetingTheInnerScreen() async throws {
        let fake = FakeDeviceCtl(transport: "wired")
        fake.activePanel.withLock { $0 = "inner" }
        let helper = URL(fileURLWithPath: "/test/panel-preview")
        let attempts = Mutex<[[String]]>([])
        let ctl = DeviceCtl(panelPreview: helper) { executable, arguments, environment, timeout in
            if executable == helper {
                attempts.withLock { $0.append(arguments) }
                return ProcessOutput(status: 1, standardOutput: Data(), standardError: Data())
            }
            return try await fake.runner(executable, arguments, environment, timeout)
        }
        let backend = PhysicalDeviceBackend(options: PhysicalBackendOptions(), deviceCtl: ctl,
            timing: Self.fastTiming, captureOpener: FakeCaptureSource().opener)
        _ = try await backend.devices()
        let session = try await backend.openSession(for: Self.phone)
        let display = try #require(session.display as? PollingDisplay)
        _ = try await session.screenshot()
        #expect(attempts.withLock { $0.isEmpty })
        _ = try await display.refresh()
        _ = try await display.refresh()
        #expect(attempts.withLock { $0 } == [[Fixture.phoneID, "inner"]])
        #expect(fake.captures.withLock { $0 } == ["inner", "inner", "inner"])
        await session.invalidate()
    }

    @Test func physicalFoldFollowsTheLitPanelWithoutControllingIt() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "wired")
        deviceCtl.activePanel.withLock { $0 = "cover" }
        let capture = FakeCaptureSource()
        let backend = backend(deviceCtl, capture: capture)
        _ = try await backend.devices()
        let session = try #require(try await backend.openSession(for: Self.phone) as? PhysicalDeviceSession)
        let cover = try #require(session.display as? PollingDisplay)
        #expect(try await session.postureState().posture == .closed)
        _ = try await cover.refresh()
        deviceCtl.activePanel.withLock { $0 = "inner" }
        await #expect(throws: CancellationError.self) { try await cover.refresh() }
        let inner = try #require(session.display as? PollingDisplay)
        #expect(inner !== cover)
        #expect(inner.info.pointSize == CGSize(width: 669, height: 951))
        #expect(inner.latestFrame?.surface.width == 4)
        #expect(inner.latestFrame?.surface.height == 6)
        #expect(session.orientation == .landscapeRight)
        let state = try await session.postureState()
        #expect(state.posture == .open && state.settable.isEmpty && !state.angleSettable)
        var updates = session.activeDisplayUpdates().makeAsyncIterator()
        #expect(await updates.next()?.isCover == false)
        deviceCtl.activePanel.withLock { $0 = "off" }
        _ = try await session.screenshot()
        #expect(session.display === inner)
        deviceCtl.activePanel.withLock { $0 = "cover" }
        await #expect(throws: CancellationError.self) { try await inner.refresh() }
        #expect(try await session.postureState().posture == .closed)
        #expect(await updates.next()?.isCover == true)
        #expect(session.display?.info == cover.info)
        #expect(deviceCtl.captures.withLock { $0 } == ["cover", "inner", "inner", "cover"])
        #expect(capture.openCount == 0)
        await session.invalidate()
    }

    // MARK: The list after a USB notification

    @Test func aUSBNotificationKeepsListingUntilTheTransportChanges() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "localNetwork")
        let backend = backend(deviceCtl, capture: FakeCaptureSource(), settleWindow: .seconds(60))
        let changes = backend.deviceChanges()
        var iterator = changes.makeAsyncIterator()
        let first = try #require(await iterator.next())
        #expect(first.first?.connection == .wifi)

        // CoreDevice still lists the phone on Wi-Fi for a while after the cable goes in.
        backend.requestRefresh()
        try #require(try await Self.reaches { deviceCtl.listCount >= 3 })
        deviceCtl.setTransport("wired")

        let next = try #require(await iterator.next())
        #expect(next.first?.connection == .usb)
    }

    @Test func listingStopsOnceTheListHasSettled() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "localNetwork")
        let backend = backend(deviceCtl, capture: FakeCaptureSource())
        let changes = backend.deviceChanges()
        var iterator = changes.makeAsyncIterator()
        _ = await iterator.next()

        deviceCtl.setTransport("wired")
        backend.requestRefresh()
        _ = await iterator.next()
        // One more listing finds the same list, and then the 30-second rhythm (here an hour) resumes.
        try await Task.sleep(for: .milliseconds(200))
        let settled = deviceCtl.listCount
        try await Task.sleep(for: .milliseconds(200))
        #expect(deviceCtl.listCount == settled)
    }

    @Test func listingStopsWhenNothingChangesWithinTheWindow() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "localNetwork")
        let backend = backend(deviceCtl, capture: FakeCaptureSource())
        let changes = backend.deviceChanges()
        var iterator = changes.makeAsyncIterator()
        _ = await iterator.next()

        backend.requestRefresh()
        #expect(try await Self.reaches { deviceCtl.listCount >= 2 })
        // Listings within the window follow each other closely, so a count that holds still means they stopped.
        var count = deviceCtl.listCount
        var changed = ContinuousClock.now
        let stopped = try await Self.reaches {
            if deviceCtl.listCount != count {
                count = deviceCtl.listCount
                changed = .now
            }
            return ContinuousClock.now - changed >= .milliseconds(300)
        }
        #expect(stopped)
    }

    /// The cable went in as Tether opened, and the first list there is still has the phone on Wi-Fi.
    @Test func aCableIsWaitedForFromTheFirstList() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "localNetwork")
        let backend = backend(deviceCtl, capture: FakeCaptureSource(), settleWindow: .seconds(60))
        backend.requestRefresh()
        let changes = backend.deviceChanges()
        var iterator = changes.makeAsyncIterator()
        #expect(try #require(await iterator.next()).first?.connection == .wifi)
        // Without a listing after these, nothing would ever tell of the cable.
        try #require(try await Self.reaches { deviceCtl.listCount >= 3 })

        deviceCtl.setTransport("wired")
        #expect(try #require(await iterator.next()).first?.connection == .usb)
    }

    @Test func settlingNeedsTheCableThenAStillList() {
        let start = PhysicalDeviceBackend.Settling(until: .now + .seconds(15))
        #expect(start.after(cableChanged: false, listingChanged: false) == start)
        #expect(start.after(cableChanged: false, listingChanged: true) == start)
        let changed = start.after(cableChanged: true, listingChanged: true)
        #expect(changed?.cableChanged == true)
        #expect(changed?.after(cableChanged: false, listingChanged: true) == changed)
        #expect(changed?.after(cableChanged: false, listingChanged: false) == nil)
    }

    // MARK: An open session

    @Test func audioPreviewFollowsTheUSBSourceAndStopsOnInvalidation() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "wired")
        let backend = backend(deviceCtl, capture: FakeCaptureSource())
        _ = try await backend.devices()
        let session = try #require(try await backend.openSession(for: Self.phone) as? PhysicalDeviceSession)
        let first = try #require(session.display as? FakeCapture)
        #expect(!first.previewsAudio)
        session.setAudioPreviewEnabled(true)
        #expect(first.previewsAudio)
        session.setAudioPreviewEnabled(false)
        #expect(!first.previewsAudio)
        session.setAudioPreviewEnabled(true)
        deviceCtl.setTransport("localNetwork")
        _ = try await backend.devices()
        await session.followingFinished()
        #expect(!first.previewsAudio)

        deviceCtl.setTransport("wired")
        _ = try await backend.devices()
        await session.followingFinished()
        let second = try #require(session.display as? FakeCapture)
        #expect(second.previewsAudio)
        await session.invalidate()
        session.setAudioPreviewEnabled(true)
        #expect(!second.previewsAudio)
    }

    /// A phone that offers the display stream, and a session on it that someone watches.
    private final class StreamingPhone: Sendable {
        let deviceCtl: FakeDeviceCtl
        let backend: PhysicalDeviceBackend
        let session: PhysicalDeviceSession
        private let viewer = Mutex<Task<Void, Never>?>(nil)

        /// - Parameters:
        ///   - decodes444: Whether the Mac is to decode 4:4:4, whatever this one does.
        ///   - panel: Makes it a foldable, with this panel lit ("cover" or "inner").
        init(transport: String = "wired", capture: FakeCaptureSource, stream: FakeStreamSource = FakeStreamSource(),
             decodes444: Bool = true, mirror: PhysicalBackendOptions.MirrorPolicy = .automatic, locked: Bool = false, panel: String? = nil,
             timing change: (inout PhysicalDeviceBackend.WatchTiming) -> Void = { _ in }) async throws {
            let deviceCtl = FakeDeviceCtl(transport: transport, features: [
                "com.apple.coredevice.feature.capturescreenshot", "com.apple.coredevice.feature.startmediastream"
            ], tunnelAddress: "::1", model: panel == nil ? nil : "iPhone19,4")
            deviceCtl.activePanel.withLock { $0 = panel }
            deviceCtl.awake.withLock { $0 = true }
            deviceCtl.passcodeRequired.withLock { $0 = locked }
            var timing = ConnectionSwitchTests.fastTiming
            timing.captureRetry = .seconds(3600)
            timing.streamRetry = .seconds(2)
            timing.streamBusyRetry = .milliseconds(50)
            change(&timing)
            backend = PhysicalDeviceBackend(
                options: PhysicalBackendOptions(pollInterval: .seconds(3600), mirror: mirror),
                deviceCtl: DeviceCtl(panelPreview: URL(fileURLWithPath: "/test/panel-preview"), runner: deviceCtl.runner),
                timing: timing, captureOpener: capture.opener, streamStarter: stream.starter, decodes444: { decodes444 })
            self.deviceCtl = deviceCtl
            _ = try await backend.devices()
            let session = try #require(try await backend.openSession(for: ConnectionSwitchTests.phone) as? PhysicalDeviceSession)
            self.session = session
            watch()
        }

        /// Someone shows the mirror. As the app does it, they take up each new display.
        func watch() {
            let session = session
            let task = Task {
                var frames: Task<Void, Never>?
                for await _ in session.activeDisplayUpdates() {
                    frames?.cancel()
                    guard let display = session.display else { continue }
                    frames = Task { for await _ in display.frames() {} }
                }
                frames?.cancel()
            }
            viewer.withLock { $0 = task }
        }

        /// Nobody shows the mirror any more.
        func leave() async {
            let task = viewer.withLock { viewer in defer { viewer = nil }; return viewer }
            task?.cancel()
            await task?.value
        }

        func move(to transport: String) async throws {
            deviceCtl.setTransport(transport)
            _ = try await backend.devices()
            await session.followingFinished()
        }

        /// The best profile this Mac can be sent.
        static func sharpest(_ decodes444: Bool) -> DeviceStreamProfile { decodes444 ? .remoteDesktop : .standard }

        var streams: Bool { (session.display as? PollingDisplay)?.receivingVideo == true }
        var capture: FakeCapture? { session.display as? FakeCapture }

        func reaches(_ condition: () -> Bool) async throws -> Bool {
            try await ConnectionSwitchTests.reaches(condition)
        }

        /// Ends the pauses of the refused streams once so many of them wait. With pauses too long to end by
        /// themselves, no Mac is too slow to notice that all of them wait at the same time.
        func endStreamPauses(of refused: Int) async throws {
            #expect(try await reaches { session.mirror.withLock { $0.displayStream.policy.failures.count } == refused })
            session.mirror.withLock { $0.displayStream.policy.forgetFailures() }
        }

        func close() async {
            await session.invalidate()
            await leave()
        }
    }

    @Test func preferredSoundFromTheStartUsesTheScreenCapture() async throws {
        let phone = try await StreamingPhone(capture: FakeCaptureSource())
        #expect(phone.session.display is PollingDisplay)
        phone.session.setAudioPreviewEnabled(true, preferred: true)
        await phone.session.followingFinished()
        #expect(phone.capture?.previewsAudio == true)
        #expect(phone.session.mirrorDescription == "Screen capture · USB")
        await phone.close()
    }

    @Test(arguments: [true, false])
    func preferringSoundMovesARunningMirrorBothWays(decodes444: Bool) async throws {
        let captures = FakeCaptureSource()
        let phone = try await StreamingPhone(capture: captures, decodes444: decodes444)
        phone.session.setAudioPreviewEnabled(true)
        #expect(try await phone.reaches { phone.streams })
        #expect(captures.openCount == 0)

        phone.session.setAudioPreviewEnabled(true, preferred: true)
        await phone.session.followingFinished()
        let capture = try #require(phone.capture)
        #expect(capture.previewsAudio)

        phone.session.setAudioPreviewEnabled(true, preferred: false)
        await phone.session.followingFinished()
        #expect(phone.capture == nil)
        #expect(!capture.previewsAudio)
        #expect(try await phone.reaches { phone.streams })
        #expect(captures.openCount == 1)
        await phone.close()
    }

    /// A foldable's panels come over a display stream of their own, which has no sound either.
    @Test func preferringSoundMovesAFoldablesMirrorBothWays() async throws {
        // This capture produces a single picture. Keep it fresh while the test
        // waits for each source to put its own picture on the same display.
        let now = ContinuousClock.now
        let frame = DisplayFrame(surface: try picture(width: 201, height: 285), sequence: 1)
        let captures = FakeCaptureSource(frame: frame)
        let phone = try await StreamingPhone(capture: captures, stream: FakeStreamSource(size: (704, 1000)), panel: "inner") {
            $0.now = { now }
        }
        let display = try #require(phone.session.display)
        phone.session.setAudioPreviewEnabled(true)
        #expect(try await phone.reaches { phone.session.mirrorDescription == "HEVC · USB" })
        #expect(captures.openCount == 0)

        phone.session.setAudioPreviewEnabled(true, preferred: true)
        #expect(try await phone.reaches {
            phone.session.mirrorDescription == "Screen capture · USB"
                && display.latestFrame?.surface === frame.surface && captures.last?.previewsAudio == true
        })
        let capture = try #require(captures.last)
        #expect(capture.previewsAudio)
        #expect(!phone.session.isStreaming)

        phone.session.setAudioPreviewEnabled(true, preferred: false)
        #expect(!capture.previewsAudio)
        #expect(try await phone.reaches {
            guard let surface = display.latestFrame?.surface else { return false }
            return phone.session.mirrorDescription == "HEVC · USB" && surface !== frame.surface
        })
        #expect(captures.openCount == 1)
        #expect(phone.session.display === display)
        await phone.close()
    }

    /// The device pads the coded pictures, and answers with a size that is padded too.
    @Test func aFoldablesStreamIsCutToTheSizeOfItsPanel() async throws {
        let phone = try await StreamingPhone(capture: FakeCaptureSource(available: false),
                                             stream: FakeStreamSource(size: (1398, 2034)), panel: "cover")
        #expect(try await phone.reaches { phone.streams })
        let surface = try #require(phone.session.display?.latestFrame).surface
        #expect(surface.width == 1398)
        #expect(surface.height == 2034)
        await phone.close()
    }

    /// The device scales the inner screen down to the width of the cover display, answers with the cover's
    /// size, and pads the height that is left.
    @Test func theInnerScreensStreamIsCutToTheScreensProportions() async throws {
        let phone = try await StreamingPhone(
            capture: FakeCaptureSource(available: false),
            stream: FakeStreamSource(size: (1408, 2002), answering: PanelResolution(width: 1398, height: 2034)), panel: "inner")
        #expect(try await phone.reaches { phone.streams })
        let surface = try #require(phone.session.display?.latestFrame).surface
        #expect(surface.width == 1408)
        #expect(surface.height == 2002)
        await phone.close()
    }

    @Test func aFoldableWithoutCameraAccessKeepsItsDisplayStream() async throws {
        let captures = FakeCaptureSource(available: false)
        let stream = FakeStreamSource(size: (704, 1000))
        let phone = try await StreamingPhone(capture: captures, stream: stream, panel: "inner")
        #expect(try await phone.reaches { phone.streams })
        phone.session.setAudioPreviewEnabled(true, preferred: true)
        #expect(try await phone.reaches { captures.openCount == 1 && stream.startCount == 2 && phone.streams })
        // It is not left again for a capture that cannot be opened.
        try await Task.sleep(for: .milliseconds(1500))
        #expect(captures.openCount == 1)
        #expect(stream.startCount == 2)
        #expect(phone.session.mirrorDescription == "HEVC · USB")

        // The person has allowed the camera and chooses the sound again.
        captures.setAvailable(true)
        phone.session.setAudioPreviewEnabled(true, preferred: false)
        phone.session.setAudioPreviewEnabled(true, preferred: true)
        #expect(try await phone.reaches { captures.last?.previewsAudio == true })
        #expect(captures.openCount == 2)
        await phone.close()
    }

    @Test func soundThatIsOffPrefersNothing() async throws {
        let captures = FakeCaptureSource()
        let phone = try await StreamingPhone(capture: captures)
        phone.session.setAudioPreviewEnabled(false, preferred: true)
        await phone.session.followingFinished()
        #expect(phone.session.display is PollingDisplay)
        #expect(captures.openCount == 0)
        await phone.close()
    }

    @Test func preferredSoundWithoutCameraAccessKeepsTheDisplayStream() async throws {
        let captures = FakeCaptureSource(available: false)
        let stream = FakeStreamSource()
        let phone = try await StreamingPhone(capture: captures, stream: stream)
        #expect(try await phone.reaches { phone.streams })
        let display = try #require(phone.session.display)
        phone.session.setAudioPreviewEnabled(true, preferred: true)
        await phone.session.followingFinished()
        #expect(captures.openCount == 1)
        #expect(phone.session.display === display)
        #expect(phone.streams)
        #expect(stream.startCount == 1)
        await phone.close()
    }

    /// The screen capture opens but never has a picture.
    @Test func preferredSoundReturnsFromACaptureThatShowsNothing() async throws {
        let captures = FakeCaptureSource()
        let phone = try await StreamingPhone(capture: captures) {
            $0.captureFirstPicture = .milliseconds(300)
            $0.captureRetry = .zero
        }
        #expect(try await phone.reaches { phone.streams })
        phone.session.setAudioPreviewEnabled(true, preferred: true)
        await phone.session.followingFinished()
        let silent = try #require(captures.last)
        #expect(try await phone.reaches { phone.streams })
        #expect(!silent.previewsAudio)
        // Later listings do not take it up again.
        try await phone.move(to: "wired")
        #expect(phone.streams)
        #expect(captures.openCount == 1)

        // The cable does, and this time it shows something.
        try await phone.move(to: "localNetwork")
        captures.setFrame(DisplayFrame(surface: try picture(width: 660, height: 1434), sequence: 1))
        try await phone.move(to: "wired")
        let second = try #require(phone.capture)
        #expect(second.previewsAudio)
        try await Task.sleep(for: .milliseconds(600))
        #expect(phone.capture === second)
        #expect(captures.openCount == 2)

        // So does a new choice.
        captures.setFrame(nil)
        phone.session.setAudioPreviewEnabled(true, preferred: false)
        await phone.session.followingFinished()
        phone.session.setAudioPreviewEnabled(true, preferred: true)
        await phone.session.followingFinished()
        #expect(captures.openCount == 3)
        #expect(try await phone.reaches { phone.streams })
        await phone.close()
    }

    /// Nothing comes from a locked device, whichever source is asked.
    @Test func aLockedDeviceKeepsTheScreenCaptureItWasGiven() async throws {
        let phone = try await StreamingPhone(capture: FakeCaptureSource(), locked: true) {
            $0.captureFirstPicture = .milliseconds(100)
        }
        let queries = phone.deviceCtl.lockQueries.withLock { $0 }
        phone.session.setAudioPreviewEnabled(true, preferred: true)
        await phone.session.followingFinished()
        let capture = try #require(phone.capture)
        #expect(try await phone.reaches { phone.deviceCtl.lockQueries.withLock { $0 } > queries + 3 })
        try await Task.sleep(for: .milliseconds(300))
        #expect(phone.capture === capture)

        // The capture still shows nothing once the device is unlocked.
        phone.deviceCtl.setLocked(false)
        #expect(try await phone.reaches { phone.streams })
        await phone.close()
    }

    /// Only the time with the screen on and unlocked counts for the capture's first picture.
    @Test func aDeviceUnlockedLateHasTheWholeTimeForItsFirstPicture() async throws {
        let phone = try await StreamingPhone(capture: FakeCaptureSource(), locked: true) {
            $0.captureFirstPicture = .seconds(2)
        }
        phone.session.setAudioPreviewEnabled(true, preferred: true)
        await phone.session.followingFinished()
        let capture = try #require(phone.capture)
        try await Task.sleep(for: .milliseconds(1700))
        phone.deviceCtl.setLocked(false)
        try await Task.sleep(for: .milliseconds(1200))
        #expect(phone.capture === capture)
        capture.video.send(DisplayFrame(surface: try picture(width: 660, height: 1434), sequence: 1))
        try await Task.sleep(for: .milliseconds(1500))
        #expect(phone.capture === capture)
        #expect(capture.previewsAudio)
        await phone.close()
    }

    /// A device that does not say whether it is locked may be.
    @Test func aCaptureIsKeptWhileTheDeviceDoesNotSayWhetherItIsLocked() async throws {
        let phone = try await StreamingPhone(capture: FakeCaptureSource()) {
            $0.captureFirstPicture = .milliseconds(200)
        }
        phone.deviceCtl.lockUnavailable.withLock { $0 = true }
        phone.session.setAudioPreviewEnabled(true, preferred: true)
        await phone.session.followingFinished()
        let capture = try #require(phone.capture)
        try await Task.sleep(for: .seconds(1))
        #expect(phone.capture === capture)

        phone.deviceCtl.lockUnavailable.withLock { $0 = false }
        #expect(try await phone.reaches { phone.streams })
        await phone.close()
    }

    /// The capture runs only while someone has its frames.
    @Test func aCaptureNobodyWatchesIsNeitherStartedNorGivenUp() async throws {
        let phone = try await StreamingPhone(capture: FakeCaptureSource()) {
            $0.captureFirstPicture = .milliseconds(200)
        }
        await phone.leave()
        phone.session.setAudioPreviewEnabled(true, preferred: true)
        await phone.session.followingFinished()
        let capture = try #require(phone.capture)
        #expect(!capture.isRunning)
        try await Task.sleep(for: .seconds(1))
        #expect(!capture.isRunning)
        #expect(phone.capture === capture)

        phone.watch()
        #expect(try await phone.reaches { phone.streams })
        #expect(try await phone.reaches { !capture.isRunning })
        await phone.close()
    }

    /// Both profiles are refused, and the screen capture that stands in for them shows nothing.
    @Test func aCaptureThatShowsNothingIsNotTakenUpAgainForARefusedStream() async throws {
        let captures = FakeCaptureSource()
        let stream = FakeStreamSource([.refuses, .refuses, .refuses, .refuses])
        let phone = try await StreamingPhone(capture: captures, stream: stream) {
            $0.captureFirstPicture = .milliseconds(200)
            $0.captureRetry = .zero
            $0.streamRetry = .seconds(3600)
        }
        #expect(try await phone.reaches { captures.openCount == 1 })
        try await phone.endStreamPauses(of: 2)
        // Refused again, they wait without the capture.
        #expect(try await phone.reaches { stream.startCount == 4 })
        try await phone.endStreamPauses(of: 2)
        #expect(try await phone.reaches { phone.streams })
        #expect(stream.startCount == 5)
        #expect(captures.openCount == 1)
        await phone.close()
    }

    @Test func aFoldableReturnsFromACaptureThatShowsNothing() async throws {
        let captures = FakeCaptureSource()
        let stream = FakeStreamSource(size: (704, 1000))
        let phone = try await StreamingPhone(capture: captures, stream: stream, panel: "inner") {
            $0.captureFirstPicture = .milliseconds(300)
        }
        #expect(try await phone.reaches { phone.streams })
        phone.session.setAudioPreviewEnabled(true, preferred: true)
        #expect(try await phone.reaches { captures.openCount == 1 })
        #expect(try await phone.reaches { phone.session.mirrorDescription == "HEVC · USB" })
        #expect(captures.last?.previewsAudio == false)
        #expect(stream.startCount == 2)
        try await Task.sleep(for: .seconds(1))
        #expect(captures.openCount == 1)
        await phone.close()
    }

    @Test func aLockedFoldableKeepsTheCaptureThatHasItsSound() async throws {
        let captures = FakeCaptureSource()
        let phone = try await StreamingPhone(capture: captures, stream: FakeStreamSource(size: (704, 1000)), locked: true, panel: "inner") {
            // From the unlocking on the picture has this long to come through, also on a busy Mac.
            $0.captureFirstPicture = .seconds(3)
        }
        phone.session.setAudioPreviewEnabled(true, preferred: true)
        #expect(try await phone.reaches { captures.last?.previewsAudio == true })
        let capture = try #require(captures.last)
        let first = DisplayFrame(surface: try picture(width: 201, height: 285), sequence: 1)
        // real-time: longer than a capture may show nothing, which must not count while it is locked.
        try await Task.sleep(for: .milliseconds(3500))
        #expect(captures.openCount == 1)
        #expect(capture.previewsAudio)

        phone.deviceCtl.setLocked(false)
        capture.video.send(first)
        #expect(try await phone.reaches { phone.session.mirrorDescription == "Screen capture · USB" })
        try await Task.sleep(for: .milliseconds(600))
        #expect(captures.openCount == 1)
        #expect(capture.previewsAudio)
        await phone.close()
    }

    /// A phone whose mirror is a screen capture that sent one picture and stays open. The screen itself is
    /// black.
    private func phoneWithOnePicture(brightness: Int32, offersStream: Bool = true, locked: Bool = false,
                                     silence: Duration = .milliseconds(200), captures: FakeCaptureSource) async throws -> StreamingPhone {
        captures.setFrame(DisplayFrame(surface: try picture(width: 660, height: 1434, brightness: brightness), sequence: 1))
        let phone = try await StreamingPhone(capture: captures, mirror: offersStream ? .automatic : .capture, locked: locked) {
            $0.captureSilence = silence
            $0.captureSilenceRetry = .milliseconds(400)
            $0.captureSilenceLongest = .milliseconds(800)
            $0.captureRetry = .zero
        }
        if offersStream {
            phone.session.setAudioPreviewEnabled(true, preferred: true)
            await phone.session.followingFinished()
        }
        return phone
    }

    @Test(arguments: [true, false])
    func aCaptureThatStandsStillWhileTheScreenMovesOnIsLeft(offersStream: Bool) async throws {
        let captures = FakeCaptureSource()
        let phone = try await phoneWithOnePicture(brightness: 255, offersStream: offersStream, captures: captures)
        #expect(try await phone.reaches { phone.session.display is PollingDisplay })
        #expect(phone.deviceCtl.captures.withLock { !$0.isEmpty })
        #expect(captures.openCount == 1)
        if offersStream {
            #expect(try await phone.reaches { phone.streams })
        }
        // Without a display stream to show instead, a listing takes the capture up again.
        try await phone.move(to: "wired")
        #expect(captures.openCount == (offersStream ? 1 : 2))
        await phone.close()
    }

    @Test func aStillScreenKeepsItsCapture() async throws {
        let captures = FakeCaptureSource()
        let phone = try await phoneWithOnePicture(brightness: 0, captures: captures)
        let capture = try #require(phone.capture)
        let shots = { phone.deviceCtl.captures.withLock { $0.count } }
        let before = shots()
        #expect(try await phone.reaches { shots() >= before + 3 })
        #expect(phone.capture === capture)

        // Then it stops while the screen shows something else.
        capture.video.send(DisplayFrame(surface: try picture(width: 660, height: 1434), sequence: 2))
        #expect(try await phone.reaches { phone.streams })
        #expect(captures.openCount == 1)
        await phone.close()
    }

    @Test func aCaptureThatGoesOnDuringTheComparisonIsKept() async throws {
        let phone = try await phoneWithOnePicture(brightness: 255, silence: .seconds(1), captures: FakeCaptureSource())
        phone.deviceCtl.screenshotDelay.withLock { $0 = .milliseconds(500) }
        let capture = try #require(phone.capture)
        let before = phone.deviceCtl.captures.withLock { $0.count }
        #expect(try await phone.reaches { phone.deviceCtl.captures.withLock { $0.count } > before })
        capture.video.send(DisplayFrame(surface: try picture(width: 660, height: 1434, brightness: 0), sequence: 2))
        try await Task.sleep(for: .milliseconds(1500))
        #expect(phone.capture === capture)
        await phone.close()
    }

    @Test(arguments: [true, false])
    func noScreenshotIsTakenForACaptureOfALockedDeviceOrWithoutAViewer(isLocked: Bool) async throws {
        let phone = try await phoneWithOnePicture(brightness: 255, locked: isLocked, silence: .seconds(1), captures: FakeCaptureSource())
        let capture = try #require(phone.capture)
        if !isLocked { await phone.leave() }
        // One that was under way for the display before the capture.
        try await Task.sleep(for: .milliseconds(300))
        let before = phone.deviceCtl.captures.withLock { $0.count }
        try await Task.sleep(for: .milliseconds(1500))
        #expect(phone.deviceCtl.captures.withLock { $0.count } == before)
        #expect(phone.capture === capture)

        if isLocked { phone.deviceCtl.setLocked(false) } else { phone.watch() }
        #expect(try await phone.reaches { phone.streams })
        await phone.close()
    }

    /// Its last picture is still right, so only macOS's word tells.
    @Test(arguments: [CaptureStop.failed, .disconnected])
    func aCaptureThatStoppedIsLeft(stop: CaptureStop) async throws {
        let captures = FakeCaptureSource()
        let phone = try await phoneWithOnePicture(brightness: 0, captures: captures)
        try #require(phone.capture).setStop(stop)
        #expect(try await phone.reaches { phone.streams })
        #expect(captures.openCount == 1)
        await phone.close()
    }

    /// The screen goes with the cable, a moment before the device is listed without it.
    @Test func aCaptureWhoseCableWasPulledIsLeftToTheListing() async throws {
        let captures = FakeCaptureSource()
        let phone = try await phoneWithOnePicture(brightness: 0, captures: captures)
        try #require(phone.capture).setStop(.disconnected)
        try await phone.move(to: "localNetwork")
        #expect(try await phone.reaches { phone.streams && phone.session.mirrorDescription.hasSuffix("Wi-Fi") })
        // The next cable is taken up as ever.
        try await phone.move(to: "wired")
        #expect(phone.capture != nil)
        #expect(captures.openCount == 2)
        await phone.close()
    }

    /// Someone, a recording for instance, keeps a display's frames when the session closes: they end.
    @Test(arguments: [false, true])
    func closingTheSessionEndsTheScreenCapture(hasPicture: Bool) async throws {
        let frame = hasPicture ? DisplayFrame(surface: try picture(width: 660, height: 1434), sequence: 1) : nil
        let backend = backend(FakeDeviceCtl(transport: "wired"), capture: FakeCaptureSource(frame: frame))
        _ = try await backend.devices()
        let session = try #require(try await backend.openSession(for: Self.phone) as? PhysicalDeviceSession)
        let capture = try #require(session.display as? FakeCapture)
        let early = capture.frames()
        await session.invalidate()
        #expect(await Self.count(early) == (hasPicture ? 1 : 0))
        #expect(await Self.count(capture.frames()) == 0)
        #expect(!capture.isRunning)
    }

    /// The mirror moved on to another source, and a recording stayed with the one it had.
    @Test func closingTheSessionEndsTheSourcesItLeft() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "wired")
        let backend = backend(deviceCtl, capture: FakeCaptureSource())
        _ = try await backend.devices()
        let session = try #require(try await backend.openSession(for: Self.phone) as? PhysicalDeviceSession)
        let capture = try #require(session.display as? FakeCapture)
        let captured = capture.frames()
        deviceCtl.setTransport("localNetwork")
        _ = try await backend.devices()
        await session.followingFinished()
        let screenshots = try #require(session.display as? PollingDisplay)
        let polled = screenshots.frames()
        deviceCtl.setTransport("wired")
        _ = try await backend.devices()
        await session.followingFinished()
        #expect(session.display is FakeCapture && session.display !== capture)

        // Until then they stay as they are.
        #expect(capture.isRunning)
        capture.video.send(DisplayFrame(surface: try picture(width: 660, height: 1434), sequence: 1))
        await session.invalidate()
        #expect(await Self.count(captured) == 1)
        _ = await Self.count(polled)
    }

    @Test(arguments: [nil, "inner"])
    func aCaptureThatOpensAfterTheSessionClosedIsEnded(panel: String?) async throws {
        let captures = FakeCaptureSource()
        let phone = try await StreamingPhone(capture: captures, stream: FakeStreamSource(size: panel == nil ? (752, 1334) : (704, 1000)), panel: panel)
        #expect(try await phone.reaches { phone.streams })
        captures.openingDelay.withLock { $0 = .milliseconds(500) }
        phone.session.setAudioPreviewEnabled(true, preferred: true)
        #expect(try await phone.reaches { captures.openCount == 1 })
        #expect(captures.last == nil)
        await phone.close()
        #expect(try await phone.reaches { captures.last != nil })
        let capture = try #require(captures.last)
        #expect(await Self.count(capture.frames()) == 0)
        #expect(phone.session.display !== capture)
    }

    /// The number of frames until the stream ends.
    private static func count(_ stream: AsyncStream<DisplayFrame>) async -> Int {
        var count = 0
        for await _ in stream { count += 1 }
        return count
    }

    @Test func preferredSoundFollowsTheCable() async throws {
        let phone = try await StreamingPhone(capture: FakeCaptureSource())
        phone.session.setAudioPreviewEnabled(true, preferred: true)
        await phone.session.followingFinished()
        let first = try #require(phone.capture)

        try await phone.move(to: "localNetwork")
        #expect(!first.previewsAudio)
        #expect(try await phone.reaches { phone.streams })

        // Over Wi-Fi the preference changes nothing.
        phone.session.setAudioPreviewEnabled(true, preferred: false)
        phone.session.setAudioPreviewEnabled(true, preferred: true)
        await phone.session.followingFinished()
        #expect(phone.streams)

        try await phone.move(to: "wired")
        let second = try #require(phone.capture)
        #expect(second !== first)
        #expect(second.previewsAudio)

        await phone.session.invalidate()
        #expect(!second.previewsAudio)
        phone.session.setAudioPreviewEnabled(true, preferred: true)
        await phone.session.followingFinished()
        #expect(!second.previewsAudio)
        await phone.close()
    }

    /// The device refuses the first two starts, and macOS's screen capture cannot be opened.
    @Test(arguments: [true, false])
    func aRefusedStreamIsTriedAgainWhenNothingElseCanBeOpened(decodes444: Bool) async throws {
        let captures = FakeCaptureSource(available: false)
        // Each profile this Mac decodes is refused once.
        let stream = FakeStreamSource(decodes444 ? [.refuses, .refuses] : [.refuses])
        let phone = try await StreamingPhone(capture: captures, stream: stream, decodes444: decodes444) {
            $0.streamRetry = .seconds(3600)
        }
        #expect(try await phone.reaches { captures.openCount == 1 })
        try await phone.endStreamPauses(of: decodes444 ? 2 : 1)
        #expect(try await phone.reaches { phone.streams })
        #expect(stream.profiles == (decodes444 ? [.remoteDesktop, .standard, .remoteDesktop] : [.standard, .standard]))
        #expect(captures.openCount == 1)
        await phone.close()
    }

    @Test(arguments: [true, false])
    func aRefusedStreamGivesWayToTheScreenCapture(decodes444: Bool) async throws {
        let stream = FakeStreamSource(then: .refuses)
        let phone = try await StreamingPhone(capture: FakeCaptureSource(), stream: stream, decodes444: decodes444)
        #expect(try await phone.reaches { phone.capture != nil })
        let starts = stream.startCount
        try await Task.sleep(for: .seconds(1))
        #expect(stream.startCount == starts)
        await phone.close()
    }

    /// A link that loses packets costs the 4:4:4 profile; it comes back once its pause is over, the
    /// standard stream has been good for a while and the screen stands still.
    @Test func theSharperProfileComesBackAtAStillMoment() async throws {
        let stream = FakeStreamSource([.loses(0.2)])
        let phone = try await StreamingPhone(capture: FakeCaptureSource(), stream: stream) {
            // Ended below: a busy Mac may take longer than a short pause to start the other profile.
            $0.streamRetry = .seconds(3600)
            $0.streamSteady = .milliseconds(500)
        }
        #expect(try await phone.reaches { phone.session.mirrorDescription.contains("of packets lost") && stream.startCount == 2 && phone.streams })
        #expect(stream.profiles == [.remoteDesktop, .standard])
        // The pause is over, and the picture still moves: changing over would be seen.
        try await phone.endStreamPauses(of: 1)
        try await Task.sleep(for: .milliseconds(2500))
        #expect(stream.profiles == [.remoteDesktop, .standard])
        #expect(phone.streams)

        stream.setStill(true)
        #expect(try await phone.reaches { stream.profiles.count == 3 && phone.streams })
        #expect(stream.profiles.last == .remoteDesktop)
        await phone.close()
    }

    /// What a device sends while it is being locked looks like a bad link.
    @Test func aLinkIsNotJudgedWhileTheDeviceIsLocked() async throws {
        let stream = FakeStreamSource([.loses(0.2)])
        let phone = try await StreamingPhone(capture: FakeCaptureSource(), stream: stream) { $0.streamRetry = .seconds(3600) }
        #expect(try await phone.reaches { phone.streams })
        phone.deviceCtl.setLocked(true)
        let queries = phone.deviceCtl.lockQueries.withLock { $0 }
        // The state is read when the link would be given up otherwise, and when a stream ends by itself.
        #expect(try await phone.reaches { phone.deviceCtl.lockQueries.withLock { $0 } >= queries + 2 })
        #expect(stream.profiles == [.remoteDesktop])
        #expect(phone.session.mirror.withLock { $0.displayStream.policy.failures.isEmpty })

        phone.deviceCtl.setLocked(false)
        #expect(try await phone.reaches { phone.streams })
        await phone.close()
    }

    @Test func aViewerWhoLeavesDuringTheStartCostsTheProfileNothing() async throws {
        let stream = FakeStreamSource([.hangs])
        let phone = try await StreamingPhone(capture: FakeCaptureSource(), stream: stream) { $0.streamRetry = .seconds(3600) }
        #expect(try await phone.reaches { stream.startCount == 1 })
        await phone.leave()
        phone.watch()
        #expect(try await phone.reaches { phone.streams })
        #expect(stream.profiles == [.remoteDesktop, .remoteDesktop])
        await phone.close()
    }

    /// It would otherwise start over for ever, a second at a time.
    @Test func aStreamThatDiesAfterItsFirstPictureLeadsToTheStandardProfile() async throws {
        let stream = FakeStreamSource([.dies])
        let phone = try await StreamingPhone(capture: FakeCaptureSource(), stream: stream) { $0.streamRetry = .seconds(3600) }
        stream.stopsMayEnd.signal()
        #expect(try await phone.reaches { phone.session.mirrorDescription.contains("4:4:4 off: The stream ended after") })
        #expect(stream.profiles == [.remoteDesktop, .standard])
        await phone.close()
    }

    @Test func screenshotsTakeOverWhileAStreamIsSlowToStop() async throws {
        let stream = FakeStreamSource([.dies])
        let phone = try await StreamingPhone(capture: FakeCaptureSource(), stream: stream)
        #expect(try await phone.reaches { phone.deviceCtl.captures.withLock { !$0.isEmpty } && stream.startCount == 1 })
        #expect(try await phone.reaches { !phone.streams })
        #expect(stream.startCount == 1)
        stream.stopsMayEnd.signal()
        #expect(try await phone.reaches { stream.startCount == 2 && phone.streams })
        await phone.close()
    }

    @Test(arguments: [true, false])
    func aLockedDeviceCostsNothingAndStreamsAsSoonAsItIsUnlocked(decodes444: Bool) async throws {
        let captures = FakeCaptureSource()
        let stream = FakeStreamSource(then: .refuses)
        let phone = try await StreamingPhone(capture: captures, stream: stream, decodes444: decodes444, locked: true) {
            $0.streamRetry = .seconds(3600)
        }
        #expect(try await phone.reaches { phone.session.mirrorDescription.contains("the device is locked") })
        #expect(stream.startCount == 1)
        stream.setUsual(.streams)
        phone.deviceCtl.passcodeRequired.withLock { $0 = false }
        #expect(try await phone.reaches { phone.streams })
        #expect(stream.profiles == Array(repeating: StreamingPhone.sharpest(decodes444), count: 2))
        #expect(captures.openCount == 0)
        await phone.close()
    }

    /// The device still stops our own last stream.
    @Test func aBusyStreamServerIsAskedAgainSoon() async throws {
        let captures = FakeCaptureSource()
        let stream = FakeStreamSource([.isBusy, .isBusy])
        let phone = try await StreamingPhone(capture: captures, stream: stream) { $0.streamRetry = .seconds(3600) }
        #expect(try await phone.reaches { phone.streams })
        #expect(stream.profiles == [.remoteDesktop, .remoteDesktop, .remoteDesktop])
        #expect(captures.openCount == 0)
        await phone.close()
    }

    @Test(arguments: [true, false])
    func aStreamServerThatStaysBusyGivesWayToTheScreenCapture(decodes444: Bool) async throws {
        let stream = FakeStreamSource(then: .isBusy)
        let phone = try await StreamingPhone(capture: FakeCaptureSource(), stream: stream, decodes444: decodes444) {
            $0.streamRetry = .seconds(3600)
        }
        #expect(try await phone.reaches { phone.capture != nil })
        // The start and three more. Another profile would meet the same viewer.
        #expect(stream.profiles == Array(repeating: StreamingPhone.sharpest(decodes444), count: 4))
        await phone.close()
    }

    @Test(arguments: [true, false])
    func overWiFiABusyStreamServerIsAskedUntilItIsFree(decodes444: Bool) async throws {
        let stream = FakeStreamSource(then: .isBusy)
        let phone = try await StreamingPhone(transport: "localNetwork", capture: FakeCaptureSource(), stream: stream, decodes444: decodes444) {
            $0.streamRetry = .seconds(1)
        }
        #expect(try await phone.reaches { phone.session.mirrorDescription.contains("another viewer") })
        #expect(try await phone.reaches { stream.startCount > 4 })
        stream.setUsual(.streams)
        #expect(try await phone.reaches { phone.streams })
        #expect(stream.profiles.allSatisfy { $0 == StreamingPhone.sharpest(decodes444) })
        await phone.close()
    }

    /// The cable is pulled or plugged in, and the stream's own look at the devices is the first to see it.
    @Test(arguments: [("wired", "localNetwork"), ("localNetwork", "wired")])
    func aStreamStartsOverTheConnectionTheDeviceIsOnNow(before: String, after: String) async throws {
        let captures = FakeCaptureSource()
        let stream = FakeStreamSource()
        let phone = try await StreamingPhone(transport: before, capture: captures, stream: stream) { $0.streamRetry = .seconds(3600) }
        #expect(try await phone.reaches { phone.streams })
        await phone.leave()
        #expect(try await phone.reaches { !phone.session.isStreaming })
        phone.deviceCtl.setTransport(after)
        phone.watch()
        #expect(try await phone.reaches { stream.startCount == 2 && phone.streams })
        #expect(phone.session.device.connection == (after == "wired" ? .usb : .wifi))
        #expect(try await phone.reaches { phone.session.mirrorDescription.hasSuffix(after == "wired" ? "USB" : "Wi-Fi") })
        // Nothing counted against the sharper profile.
        #expect(stream.profiles == [.remoteDesktop, .remoteDesktop])
        #expect(phone.session.mirror.withLock { $0.displayStream.policy.failures.isEmpty })
        #expect(captures.openCount == 0)
        await phone.close()
    }

    /// The cable goes in while the mirror plays over Wi-Fi, and something else about the devices
    /// changes before CoreDevice has moved the phone to it.
    @Test func aPlayingStreamMovesToTheCable() async throws {
        let captures = FakeCaptureSource()
        let stream = FakeStreamSource()
        let phone = try await StreamingPhone(transport: "localNetwork", capture: captures, stream: stream) {
            $0.settleWindow = .seconds(60)
        }
        var lists = phone.backend.deviceChanges().makeAsyncIterator()
        _ = await lists.next()
        #expect(try await phone.reaches { phone.streams && phone.session.mirrorDescription.hasSuffix("Wi-Fi") })

        phone.deviceCtl.setName("Another Name")
        phone.backend.requestRefresh()
        #expect(await lists.next()?.first?.name == "Another Name")
        let listed = phone.deviceCtl.listCount
        #expect(try await phone.reaches { phone.deviceCtl.listCount > listed + 1 })
        #expect(stream.startCount == 1)

        phone.deviceCtl.setTransport("wired")
        #expect(await lists.next()?.first?.connection == .usb)
        #expect(try await phone.reaches { stream.startCount == 2 && phone.streams })
        #expect(try await phone.reaches { phone.session.mirrorDescription.hasSuffix("USB") })
        #expect(phone.session.mirror.withLock { $0.displayStream.policy.failures.isEmpty })
        #expect(captures.openCount == 0)
        await phone.close()
    }

    @Test func aFoldableThatLeftTheCableIsNotCaptured() async throws {
        let captures = FakeCaptureSource()
        let stream = FakeStreamSource(size: (704, 1000))
        let phone = try await StreamingPhone(capture: captures, stream: stream, panel: "inner")
        #expect(try await phone.reaches { phone.streams })
        await phone.leave()
        #expect(try await phone.reaches { !phone.session.isStreaming })
        phone.deviceCtl.setTransport("localNetwork")
        phone.watch()
        #expect(try await phone.reaches { phone.session.device.connection == .wifi })
        try await Task.sleep(for: .milliseconds(600))
        #expect(stream.startCount == 1)
        #expect(captures.openCount == 0)
        #expect(try await phone.reaches { phone.session.mirrorDescription == "Screenshots" })

        try await phone.move(to: "wired")
        #expect(try await phone.reaches { phone.streams })
        #expect(captures.openCount == 0)
        await phone.close()
    }

    @Test func aDeviceOverAConnectionOfAnUnknownKindStreams() async throws {
        let stream = FakeStreamSource()
        let phone = try await StreamingPhone(transport: "somethingNew", capture: FakeCaptureSource(), stream: stream)
        #expect(phone.session.device.connection == nil)
        #expect(try await phone.reaches { phone.streams })
        #expect(stream.profiles == [.remoteDesktop])
        await phone.close()
    }

    /// The helper gave up on a stream because the device was out of reach, and now it is back.
    @Test func aListingStopsStreamsLeftBehindOnAConnectedDevice() async throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "tether-ledgers-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: folder) }
        let fake = FakeDeviceCtl(transport: "wired")
        let backend = PhysicalDeviceBackend(
            deviceCtl: DeviceCtl(panelPreview: URL(fileURLWithPath: "/test/panel-preview"), runner: fake.runner),
            timing: Self.fastTiming, streamLedgers: folder)
        let ledger = backend.streamLedger(of: Self.phone)
        let entry = try #require(ledger.claim(11))
        let stops = { fake.otherCommands.withLock { $0.filter { $0.first == "--stop" } } }

        // Someone watches that stream.
        _ = try await backend.devices()
        #expect(stops().isEmpty)
        entry.letGo()
        for _ in 0..<3 { _ = try await backend.devices() }
        let start = ContinuousClock.now
        while stops().isEmpty, ContinuousClock.now - start < .seconds(60) { try await Task.sleep(for: .milliseconds(10)) }
        #expect(stops() == [["--stop", Fixture.phoneID, "--ledger", ledger.folder.path]])
    }

    @Test func theCapturePolicyNeverStartsTheDisplayStream() async throws {
        let stream = FakeStreamSource()
        let captured = try await StreamingPhone(capture: FakeCaptureSource(), stream: stream, mirror: .capture)
        #expect(captured.capture != nil)
        await captured.close()
        let shots = try await StreamingPhone(capture: FakeCaptureSource(available: false), stream: stream, mirror: .capture)
        #expect(shots.session.display is PollingDisplay)
        try await Task.sleep(for: .milliseconds(300))
        #expect(!shots.streams)
        #expect(stream.startCount == 0)
        await shots.close()
    }

    @Test func aSessionOpenedOnWiFiMovesToTheLiveStreamWhenPluggedIn() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "localNetwork")
        let capture = FakeCaptureSource()
        let backend = backend(deviceCtl, capture: capture)
        _ = try await backend.devices()
        let session = try #require(try await backend.openSession(for: Self.phone) as? PhysicalDeviceSession)
        #expect(session.display is PollingDisplay)
        #expect(session.mirrorDescription == "Screenshots")
        #expect(session.device.connection == .wifi)
        #expect(capture.openCount == 0)

        var updates = session.activeDisplayUpdates().makeAsyncIterator()
        let before = try #require(await updates.next())

        deviceCtl.setTransport("wired")
        _ = try await backend.devices()
        await session.followingFinished()

        #expect(session.display is FakeCapture)
        #expect(session.mirrorDescription == "Screen capture · USB")
        #expect(session.device.connection == .usb)
        #expect(await session.diagnostics().engine == "devicectl · USB")
        let after = try #require(await updates.next())
        #expect(after.id != before.id)
        #expect(after.name == "Screen capture")
        #expect(session.capabilities.contains(.display))
    }

    @Test func pullingTheCableGoesBackToScreenshots() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "wired")
        let backend = backend(deviceCtl, capture: FakeCaptureSource())
        _ = try await backend.devices()
        let session = try #require(try await backend.openSession(for: Self.phone) as? PhysicalDeviceSession)
        #expect(session.display is FakeCapture)

        deviceCtl.setTransport("localNetwork")
        _ = try await backend.devices()
        await session.followingFinished()

        #expect(session.display is PollingDisplay)
        #expect(session.mirrorDescription == "Screenshots")
        #expect(session.device.connection == .wifi)
    }

    @Test func withoutTheLiveStreamTheSessionKeepsScreenshots() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "localNetwork")
        let capture = FakeCaptureSource(available: false)
        let backend = backend(deviceCtl, capture: capture)
        _ = try await backend.devices()
        let session = try #require(try await backend.openSession(for: Self.phone) as? PhysicalDeviceSession)
        let polling = try #require(session.display as? PollingDisplay)

        deviceCtl.setTransport("wired")
        _ = try await backend.devices()
        await session.followingFinished()

        #expect(capture.openCount == 1)
        #expect(session.display === polling)
        #expect(session.device.connection == .usb)
        // Listing again on the same transport does not try again straight away.
        _ = try await backend.devices()
        await session.followingFinished()
        #expect(capture.openCount == 1)
    }

    @Test func aSessionOpenedOnUSBWithoutTheLiveStreamTakesItOnceItCanBeOpened() async throws {
        // Camera access granted after the session opened, or a screen macOS listed late.
        let deviceCtl = FakeDeviceCtl(transport: "wired")
        let capture = FakeCaptureSource(available: false)
        let backend = backend(deviceCtl, capture: capture, captureRetry: .zero)
        _ = try await backend.devices()
        let session = try #require(try await backend.openSession(for: Self.phone) as? PhysicalDeviceSession)
        #expect(session.display is PollingDisplay)
        #expect(capture.openCount == 1)

        _ = try await backend.devices()
        await session.followingFinished()
        #expect(capture.openCount == 2)
        #expect(session.display is PollingDisplay)

        capture.setAvailable(true)
        _ = try await backend.devices()
        await session.followingFinished()
        #expect(session.display is FakeCapture)
        #expect(session.mirrorDescription == "Screen capture · USB")

        // With the live stream open, a listing has nothing left to try.
        _ = try await backend.devices()
        await session.followingFinished()
        #expect(capture.openCount == 3)
    }

    @Test func theWatchLoopMovesAnOpenSessionAfterAUSBNotification() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "localNetwork")
        let backend = backend(deviceCtl, capture: FakeCaptureSource(), settleWindow: .seconds(60))
        let changes = backend.deviceChanges()
        var iterator = changes.makeAsyncIterator()
        _ = await iterator.next()
        let session = try #require(try await backend.openSession(for: Self.phone) as? PhysicalDeviceSession)
        var updates = session.activeDisplayUpdates().makeAsyncIterator()
        _ = await updates.next()

        let listed = deviceCtl.listCount
        backend.requestRefresh()
        try #require(try await Self.reaches { deviceCtl.listCount > listed + 1 })
        deviceCtl.setTransport("wired")

        let moved = try #require(await updates.next())
        #expect(moved.name == "Screen capture")
        #expect(session.display is FakeCapture)
    }

    @Test func anInvalidatedSessionStopsFollowing() async throws {
        let deviceCtl = FakeDeviceCtl(transport: "localNetwork")
        let capture = FakeCaptureSource()
        let backend = backend(deviceCtl, capture: capture)
        _ = try await backend.devices()
        let session = try #require(try await backend.openSession(for: Self.phone) as? PhysicalDeviceSession)
        await session.invalidate()

        deviceCtl.setTransport("wired")
        _ = try await backend.devices()
        await session.followingFinished()
        #expect(capture.openCount == 0)
        #expect(session.display is PollingDisplay)
    }
}
