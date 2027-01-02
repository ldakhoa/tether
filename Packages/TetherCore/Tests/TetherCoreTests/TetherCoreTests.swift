import CoreGraphics
import Foundation
import ImageIO
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting

@Suite struct KeyboardLayoutTests {
    @Test func mapsLettersDigitsAndShiftedSymbols() throws {
        #expect(USKeyboardLayout.keystroke(for: "a") == Keystroke(key: HIDKey(0x04)))
        #expect(USKeyboardLayout.keystroke(for: "Z") == Keystroke(key: HIDKey(0x1D), modifiers: .shift))
        #expect(USKeyboardLayout.keystroke(for: "0") == Keystroke(key: HIDKey(0x27)))
        #expect(USKeyboardLayout.keystroke(for: "@") == Keystroke(key: HIDKey(0x1F), modifiers: .shift))
        #expect(USKeyboardLayout.keystroke(for: "?") == Keystroke(key: HIDKey(0x38), modifiers: .shift))
        #expect(USKeyboardLayout.keystrokes(for: "héllo") == nil)
    }

    @Test func resolvesKeyNames() {
        #expect(HIDKey(name: "Return") == .returnKey)
        #expect(HIDKey(name: "backspace") == .deleteBackward)
        #expect(HIDKey(name: "v") == HIDKey(0x19))
        #expect(HIDKey(name: "nonsense") == nil)
    }
}

@Suite struct SessionDefaultsTests {
    private func makeSession() -> FakeSession {
        FakeSession(device: FakeBackend.sampleDevices()[0])
    }

    @Test func tapIsBeganThenEndedAtTheSamePoint() async throws {
        let session = makeSession()
        try await session.tap(at: CGPoint(x: 40, y: 80))
        #expect(session.events == [.touch(.began, CGPoint(x: 40, y: 80)), .touch(.ended, CGPoint(x: 40, y: 80))])
    }

    @Test func swipeInterpolatesAndEndsAtTheTarget() async throws {
        let session = makeSession()
        try await session.swipe(from: CGPoint(x: 0, y: 0), to: CGPoint(x: 0, y: 100), duration: .milliseconds(80))
        let events = session.events
        #expect(events.first == .touch(.began, .zero))
        #expect(events.last == .touch(.ended, CGPoint(x: 0, y: 100)))
        let moves = events.compactMap { event -> CGFloat? in
            if case .touch(.moved, let point) = event { return point.y }
            return nil
        }
        #expect(moves.count >= 2)
        #expect(moves == moves.sorted())
        #expect(moves.last == 100)
    }

    @Test func typingHoldsShiftAroundCapitals() async throws {
        let session = makeSession()
        try await session.typeText("Hi")
        #expect(session.events == [
            .key(.leftShift, .down), .key(HIDKey(0x0B), .down), .key(HIDKey(0x0B), .up), .key(.leftShift, .up),
            .key(HIDKey(0x0C), .down), .key(HIDKey(0x0C), .up),
        ])
    }

    @Test func typingUnmappableTextFailsBeforeSendingAnyKey() async {
        let session = makeSession()
        await #expect(throws: DeviceError.self) { try await session.typeText("naïve") }
        #expect(session.events.isEmpty)
    }
}

@Suite struct ScreenshotTests {
    @Test func surfaceSnapshotIsUprightAndScalesToPoints() async throws {
        let session = FakeSession(device: FakeBackend.sampleDevices()[0], pixelSize: CGSize(width: 300, height: 600), scale: 3)
        let screenshot = try await session.screenshot()
        #expect(screenshot.pixelSize == CGSize(width: 300, height: 600))
        #expect(screenshot.pointSize == CGSize(width: 100, height: 200))

        // FakeDisplay paints a near-white band across the top and a dark gradient below it.
        let top = try pixel(in: screenshot.image, x: 150, y: 10)
        let bottom = try pixel(in: screenshot.image, x: 150, y: 590)
        #expect(top.red > 200 && top.green > 200 && top.blue > 200)
        #expect(bottom.red < 120)

        let png = try screenshot.encoded(.png, resolution: .points)
        let decoded = try #require(CGImageSourceCreateWithData(png as CFData, nil).flatMap { CGImageSourceCreateImageAtIndex($0, 0, nil) })
        #expect(decoded.width == 100 && decoded.height == 200)

        let jpeg = try screenshot.encoded(.jpeg(quality: 0.7), resolution: .native)
        #expect(jpeg.starts(with: [0xFF, 0xD8]))
    }

    @Test func aLongestEdgeLimitScalesTheImageDownKeepingItsShape() async throws {
        let session = FakeSession(device: FakeBackend.sampleDevices()[0], pixelSize: CGSize(width: 300, height: 600), scale: 3)
        let screenshot = try await session.screenshot()
        func decoded(_ data: Data) throws -> CGImage {
            try #require(CGImageSourceCreateWithData(data as CFData, nil).flatMap { CGImageSourceCreateImageAtIndex($0, 0, nil) })
        }

        // Native pixels limited to 150 on the long side; points (100×200) limited to 50.
        let native = try decoded(screenshot.encoded(.png, resolution: .native, maxLongEdge: 150))
        #expect(native.width == 75 && native.height == 150)
        #expect(screenshot.encodedSize(resolution: .native, maxLongEdge: 150) == (75, 150))
        let points = try decoded(screenshot.encoded(.png, resolution: .points, maxLongEdge: 50))
        #expect(points.width == 25 && points.height == 50)

        // A limit above the size changes nothing: the image is never scaled up.
        let unscaled = try decoded(screenshot.encoded(.png, resolution: .points, maxLongEdge: 1000))
        #expect(unscaled.width == 100 && unscaled.height == 200)
        #expect(screenshot.encodedSize(resolution: .native) == (300, 600))
    }

    /// Reads one pixel with `y` measured from the top of the image.
    private func pixel(in image: CGImage, x: Int, y: Int) throws -> (red: UInt8, green: UInt8, blue: UInt8) {
        var bytes = [UInt8](repeating: 0, count: 4)
        let context = try #require(
            CGContext(
                data: &bytes, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
                space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            )
        )
        // Core Graphics draws with a bottom-left origin, so flip `y`.
        context.draw(image, in: CGRect(x: -x, y: -(image.height - 1 - y), width: image.width, height: image.height))
        return (bytes[0], bytes[1], bytes[2])
    }
}

@Suite struct DeviceRegistryTests {
    private final class Listener: DeviceLifecycleObserver {
        let events = Mutex<[(devices: [DeviceID], closing: DeviceID?)]>([])

        func devicesChanged(_ devices: [DeviceDescriptor], closing: DeviceID?) {
            events.withLock { $0.append((devices.map(\.id), closing)) }
        }
    }

    @Test func lifecycleListenersSeeEveryAppliedChangeAndAreNotRetained() async throws {
        let backend = FakeBackend()
        let registry = DeviceRegistry(backends: [backend])
        let original = await registry.refresh()
        let ids = original.map(\.id)
        weak var weakListener: Listener?
        do {
            let listener = Listener()
            weakListener = listener
            await registry.observeLifecycle(listener)
            _ = try await registry.session(for: ids[0])
            await registry.closeSession(for: ids[0])
            backend.setDevices([])
            await registry.refresh()
            backend.setDevices(original)
            await registry.refresh()
            await registry.refresh()
            #expect(listener.events.withLock { $0.map(\.devices) } == [ids, ids, [], ids])
            #expect(listener.events.withLock { $0.compactMap(\.closing) } == [ids[0]])
        }
        #expect(weakListener == nil)
    }

    @Test func resolvesByIDNameAndSoleBootedDevice() async throws {
        let registry = DeviceRegistry(backends: [FakeBackend()])
        await registry.refresh()

        #expect(try await registry.resolve(nil).id == "FAKE-IPHONE")
        #expect(try await registry.resolve("fake-ipad").id == "FAKE-IPAD")
        #expect(try await registry.resolve("Fake Phone").id == "FAKE-PHONE")
        await #expect(throws: DeviceError.deviceNotFound("Pixel")) { try await registry.resolve("Pixel") }
    }

    @Test func aQueuedComparisonStartCannotFollowAReusedID() async throws {
        let backend = FakeBackend()
        let registry = DeviceRegistry(backends: [backend])
        let original = await registry.refresh()
        let id: DeviceID = "FAKE-IPAD"
        let before = await registry.reviewDevices()
        let stopped = try #require(before.first { $0.device.id == id })
        #expect(stopped.device.state == .shutdown)
        backend.setDevices(original.filter { $0.id != id })
        await registry.refresh()
        backend.setDevices(original)
        await registry.refresh()
        #expect(!stopped.current())
        await #expect(throws: DeviceError.deviceNotFound(id.rawValue)) {
            try await registry.boot(id, reviewRegistration: stopped.registration)
        }
        await #expect(throws: DeviceError.deviceNotFound(id.rawValue)) {
            try await registry.eraseSimulator(id, reviewRegistration: stopped.registration)
        }
        await #expect(throws: DeviceError.deviceNotFound(id.rawValue)) {
            try await registry.wipeDeviceData(id, reviewRegistration: stopped.registration)
        }
        await #expect(throws: DeviceError.deviceNotFound(id.rawValue)) {
            try await registry.deleteDevice(id, reviewRegistration: stopped.registration)
        }
        let after = await registry.reviewDevices()
        let replacement = try #require(after.first { $0.device.id == id })
        #expect(replacement.device.state == .shutdown)
        #expect(replacement.registration != stopped.registration)
        try await registry.boot(id, reviewRegistration: replacement.registration)
        let started = await registry.reviewDevices()
        let running = try #require(started.first { $0.device.id == id })
        #expect(running.device.isBooted)
        #expect(running.registration == replacement.registration)
        try await registry.boot(id, reviewRegistration: running.registration, allowRunning: true)
        await #expect(throws: DeviceError.deviceNotFound(id.rawValue)) {
            try await registry.boot(id, reviewRegistration: stopped.registration, allowRunning: true)
        }
        await #expect(throws: DeviceError.deviceNotFound(id.rawValue)) {
            try await registry.boot(id, reviewRegistration: running.registration)
        }
        await #expect(throws: DeviceError.deviceNotFound(id.rawValue)) {
            try await registry.boot(id, options: BootOptions(coldBoot: true), reviewRegistration: running.registration, allowRunning: true)
        }
        await #expect(throws: DeviceError.deviceNotFound(id.rawValue)) {
            try await registry.shutdown(id, reviewRegistration: stopped.registration)
        }
        #expect(running.current())
        try await registry.shutdown(id, reviewRegistration: running.registration)
        #expect(!running.current())
    }

    @Test func aQueuedCallCannotOpenAnotherInstallationOfTheSameEmulator() async throws {
        var device = FakeBackend.sampleDevices()[0]
        device.kind = .emulator
        device.platform = .android
        device.emulatorGeneration = "original"
        let backend = FakeBackend(devices: [device])
        let registry = DeviceRegistry(backends: [backend])
        await registry.refresh()
        let before = try #require(await registry.reviewDevices().first)
        let id = before.device.id
        device.emulatorGeneration = "replacement"
        backend.setDevices([device])
        await registry.refresh()
        await #expect(throws: DeviceError.deviceNotFound(id.rawValue)) {
            _ = try await registry.session(for: id, expectedEmulatorGeneration: nil, reviewRegistration: before.registration)
        }
        #expect(backend.fakeSession(for: id) == nil)
        let after = try #require(await registry.reviewDevices().first)
        let current = try await registry.session(for: id, expectedEmulatorGeneration: nil, reviewRegistration: after.registration)
        #expect(current.device.emulatorGeneration == "replacement")
    }

    @Test func refusesToGuessBetweenTwoBootedDevices() async throws {
        let backend = FakeBackend()
        let registry = DeviceRegistry(backends: [backend])
        try await registry.boot("FAKE-IPAD")
        await #expect(throws: DeviceError.noDeviceSelected(booted: ["Fake iPhone", "Fake iPad"])) {
            try await registry.resolve(nil)
        }
    }

    @Test func sharesOneSessionPerDeviceAndRequiresBoot() async throws {
        let backend = FakeBackend()
        let registry = DeviceRegistry(backends: [backend])
        await registry.refresh()

        let first = try await registry.session(for: "FAKE-IPHONE")
        let second = try await registry.session(for: "FAKE-IPHONE")
        #expect(first === second)
        await #expect(throws: DeviceError.notBooted("Fake iPad")) { try await registry.session(for: "FAKE-IPAD") }
    }

    @Test func publishesStateChangesAndClosesSessionsOnShutdown() async throws {
        let backend = FakeBackend()
        let registry = DeviceRegistry(backends: [backend])
        await registry.start()
        await registry.refresh()

        let session = try await registry.session(for: "FAKE-IPHONE")
        let fake = try #require(backend.fakeSession(for: "FAKE-IPHONE"))
        #expect(session === fake)

        try await registry.shutdown("FAKE-IPHONE")
        #expect(fake.isInvalidated)

        var iterator = registry.deviceUpdates().makeAsyncIterator()
        let latest = try #require(await iterator.next())
        #expect(latest.first { $0.id == "FAKE-IPHONE" }?.state == .shutdown)
    }
}

@Suite struct AgentSetupTests {
    /// A path with a space and a double quote, the hard case for shells, JSON and URLs.
    static let awkward = URL(filePath: #"/Applications/My "Apps"/Tether.app/Contents/MacOS/tether-mcp"#)
    static var awkwardPath: String { awkward.path(percentEncoded: false) }

    @Test func quotesTheBundledExecutablePath() throws {
        let executable = AgentSetup.executableURL(inAppBundle: URL(filePath: "/Applications/My Apps/Tether.app"))
        #expect(executable.path(percentEncoded: false) == "/Applications/My Apps/Tether.app/Contents/MacOS/tether-mcp")
        #expect(
            AgentSetup.snippet(for: .claudeCode, executableURL: executable)
                == #"claude mcp add --scope user tether -- "/Applications/My Apps/Tether.app/Contents/MacOS/tether-mcp""#
        )
        #expect(
            AgentSetup.snippet(for: .codex, executableURL: Self.awkward)
                == #"codex mcp add tether -- "/Applications/My \"Apps\"/Tether.app/Contents/MacOS/tether-mcp""#
        )
    }

    @Test func readsARemoteClientsIDAsAStableUUID() {
        let uuid = "00000000-0000-0000-0000-00000000A001"
        #expect(AgentClient.id(fromCoreID: uuid) == UUID(uuidString: uuid))
        #expect(AgentClient.id(fromCoreID: "000000000000000000000000000000a1") == UUID(uuidString: "00000000-0000-0000-0000-0000000000A1"))
        #expect(AgentClient.id(fromCoreID: "000000000000000000000000000000a1") == AgentClient.id(fromCoreID: "000000000000000000000000000000A1"))
        #expect(AgentClient.id(fromCoreID: "browser") == nil)
        #expect(AgentClient.id(fromCoreID: "zz000000000000000000000000000000") == nil)
    }

    @Test func snippetsSetTheHelpersEnvironment() throws {
        let helper = URL(filePath: "/Users/someone/bin/tether-mcp")
        let environment = ["TETHER_MCP_SOCKET": "/Users/someone/state/mcp.sock"]
        #expect(
            AgentSetup.snippet(for: .claudeCode, executableURL: helper, environment: environment)
                == #"claude mcp add --scope user --env "TETHER_MCP_SOCKET=/Users/someone/state/mcp.sock" tether -- "/Users/someone/bin/tether-mcp""#
        )
        #expect(
            AgentSetup.snippet(for: .codex, executableURL: helper, environment: environment)
                == #"codex mcp add tether --env "TETHER_MCP_SOCKET=/Users/someone/state/mcp.sock" -- "/Users/someone/bin/tether-mcp""#
        )
        for client in [AgentSetup.Client.cursor, .vsCode, .antigravity, .manual] {
            let json = AgentSetup.snippet(for: client, executableURL: helper, environment: environment)
            let decoded = try #require(try JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: [String: [String: Any]]])
            let entry = try #require(decoded.values.first?["tether"])
            #expect(entry["env"] as? [String: String] == environment)
        }
        // No environment, no `env` key.
        #expect(!AgentSetup.snippet(for: .cursor, executableURL: helper).contains("env"))
    }

    @Test func listsTheClientsWithOtherClientsLast() {
        #expect(AgentSetup.Client.allCases == [.claudeCode, .codex, .cursor, .vsCode, .antigravity, .manual])
        #expect(AgentSetup.Client.allCases.allSatisfy { !$0.displayName.isEmpty && !$0.snippetHint.isEmpty })
    }

    @Test(arguments: [AgentSetup.Client.cursor, .antigravity, .manual])
    func jsonSnippetsUseMcpServers(client: AgentSetup.Client) throws {
        let json = AgentSetup.snippet(for: client, executableURL: Self.awkward)
        let decoded = try #require(try JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: [String: [String: Any]]])
        #expect(decoded.keys.sorted() == ["mcpServers"])
        let entry = try #require(decoded["mcpServers"]?["tether"])
        #expect(entry["command"] as? String == Self.awkwardPath)
        #expect((entry["args"] as? [String]) == [])
    }

    @Test func vsCodeSnippetUsesServersWithAType() throws {
        let json = AgentSetup.snippet(for: .vsCode, executableURL: Self.awkward)
        let decoded = try #require(try JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: [String: [String: Any]]])
        let entry = try #require(decoded["servers"]?["tether"])
        #expect(decoded["mcpServers"] == nil)
        #expect(entry["type"] as? String == "stdio")
        #expect(entry["command"] as? String == Self.awkwardPath)
    }

    @Test func describesHowEachClientIsConnected() throws {
        let path = Self.awkwardPath
        #expect(AgentSetup.installation(for: .claudeCode, executableURL: Self.awkward) == .commands([
            .init(tool: "claude", arguments: ["mcp", "remove", "--scope", "user", "tether"], ignoresFailure: true),
            .init(tool: "claude", arguments: ["mcp", "add", "--scope", "user", "tether", "--", path]),
        ]))
        #expect(AgentSetup.installation(for: .codex, executableURL: Self.awkward) == .commands([
            .init(tool: "codex", arguments: ["mcp", "add", "tether", "--", path]),
        ]))
        #expect(AgentSetup.installation(for: .cursor, executableURL: Self.awkward)
            == .link(AgentSetup.cursorInstallURL(executableURL: Self.awkward)))
        #expect(AgentSetup.installation(for: .vsCode, executableURL: Self.awkward)
            == .link(AgentSetup.vsCodeInstallURL(executableURL: Self.awkward)))
        #expect(AgentSetup.installation(for: .antigravity, executableURL: Self.awkward)
            == .configFile(relativePath: ".gemini/config/mcp_config.json"))
        #expect(AgentSetup.installation(for: .manual, executableURL: Self.awkward) == nil)
    }

    @Test func cursorLinkCarriesTheServerEntryAsBase64() throws {
        let url = AgentSetup.cursorInstallURL(executableURL: Self.awkward)
        #expect(url.absoluteString.hasPrefix("cursor://anysphere.cursor-deeplink/mcp/install?name=tether&config="))
        let items = try #require(URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems)
        #expect(items.first { $0.name == "name" }?.value == "tether")
        let config = try #require(items.first { $0.name == "config" }?.value)
        let data = try #require(Data(base64Encoded: config))
        let entry = try #require(try JSONSerialization.jsonObject(with: data) as? [String: Any])
        #expect(entry["command"] as? String == Self.awkwardPath)
        #expect((entry["args"] as? [String]) == [])
        #expect(entry.count == 2)
    }

    @Test func vsCodeLinkCarriesThePercentEncodedServer() throws {
        let url = AgentSetup.vsCodeInstallURL(executableURL: Self.awkward)
        let text = url.absoluteString
        #expect(text.hasPrefix("vscode:mcp/install?%7B"))
        let query = try #require(text.split(separator: "?", maxSplits: 1).last.map(String.init))
        #expect(!query.contains(" ") && !query.contains("\""))
        let json = try #require(query.removingPercentEncoding)
        let entry = try #require(try JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any])
        #expect(entry["name"] as? String == "tether")
        #expect(entry["type"] as? String == "stdio")
        #expect(entry["command"] as? String == Self.awkwardPath)
        #expect((entry["args"] as? [String]) == [])
    }

    private func merged(_ text: String?) throws -> [String: Any] {
        let data = try AgentSetup.mergingServer(into: text.map { Data($0.utf8) }, executableURL: Self.awkward)
        return try #require(try JSONSerialization.jsonObject(with: data) as? [String: Any])
    }

    private func tetherEntry(_ document: [String: Any]) -> [String: Any]? {
        (document["mcpServers"] as? [String: Any])?["tether"] as? [String: Any]
    }

    @Test func mergeTreatsMissingAndEmptyFilesAsEmptyObjects() throws {
        for text in [nil, "", "  \n\t"] as [String?] {
            let document = try merged(text)
            #expect(document.keys.sorted() == ["mcpServers"])
            #expect(tetherEntry(document)?["command"] as? String == Self.awkwardPath)
            #expect((tetherEntry(document)?["args"] as? [String]) == [])
        }
    }

    @Test func mergeKeepsOtherServersAndKeysAndReplacesTether() throws {
        let existing = """
        {
          "theme": {"dark": true},
          "mcpServers": {
            "other": {"command": "/usr/local/bin/other", "args": ["--flag"], "env": {"A": "1"}},
            "tether": {"command": "/old/place/tether-mcp", "args": ["stale"]}
          }
        }
        """
        let document = try merged(existing)
        #expect((document["theme"] as? [String: Bool]) == ["dark": true])
        let servers = try #require(document["mcpServers"] as? [String: Any])
        #expect(servers.keys.sorted() == ["other", "tether"])
        let other = try #require(servers["other"] as? [String: Any])
        #expect(other["command"] as? String == "/usr/local/bin/other")
        #expect((other["args"] as? [String]) == ["--flag"])
        #expect((other["env"] as? [String: String]) == ["A": "1"])
        #expect(tetherEntry(document)?["command"] as? String == Self.awkwardPath)
        #expect((tetherEntry(document)?["args"] as? [String]) == [])
    }

    @Test(arguments: ["{not json", "[]", "// note\n{}", "\"text\"", "{\"mcpServers\": {} } trailing"])
    func mergeRefusesWhatIsNotAJSONObject(text: String) {
        #expect(throws: AgentSetup.ConfigFileError.notAJSONObject) {
            try AgentSetup.mergingServer(into: Data(text.utf8), executableURL: Self.awkward)
        }
    }

    @Test func mergeRefusesServersThatAreNotAnObject() {
        #expect(throws: AgentSetup.ConfigFileError.serversNotAnObject) {
            try AgentSetup.mergingServer(into: Data(#"{"mcpServers": []}"#.utf8), executableURL: Self.awkward)
        }
    }
}

@Suite struct BroadcasterTests {
    @Test func clearingLatestDropsOnlyTheReplay() async {
        let frames = Broadcaster<Int>(delivery: .everyValue, replaysLatest: true)
        frames.send(1)
        var first = frames.stream().makeAsyncIterator()
        frames.clearLatest()
        #expect(frames.latest == nil)
        var second = frames.stream().makeAsyncIterator()
        frames.send(2)
        frames.finish()
        #expect(await first.next() == 1)
        #expect(await first.next() == 2)
        #expect(await second.next() == 2)
    }

    @Test func replaysLatestToNewSubscribersAndDeliversEveryEvent() async {
        let snapshots = Broadcaster<Int>(delivery: .latestOnly, replaysLatest: true)
        snapshots.send(1)
        snapshots.send(2)
        var snapshotIterator = snapshots.stream().makeAsyncIterator()
        #expect(await snapshotIterator.next() == 2)

        let events = Broadcaster<Int>(delivery: .everyValue, replaysLatest: false)
        events.send(0)
        let stream = events.stream()
        events.send(1)
        events.send(2)
        events.finish()
        var received: [Int] = []
        for await value in stream { received.append(value) }
        #expect(received == [1, 2])
    }

    @Test func aSubscriberThatIsBusyGetsAsManyOfTheNewestAsItAskedFor() async {
        let frames = Broadcaster<Int>(delivery: .latestOnly, replaysLatest: true)
        frames.send(0)
        let two = frames.stream(keeping: 2)
        let one = frames.stream()
        for frame in 1...3 { frames.send(frame) }
        frames.finish()
        #expect(await two.reduce(into: []) { $0.append($1) } == [2, 3])
        #expect(await one.reduce(into: []) { $0.append($1) } == [3])
    }

    @Test func aSourceHearsOnceWhenEachSubscriberIsGone() async {
        let ends = Mutex<[String]>([])
        let frames = Broadcaster<Int>(delivery: .latestOnly, replaysLatest: true)
        func subscribe(_ name: String) -> AsyncStream<Int> {
            frames.stream { ends.withLock { $0.append(name) } }
        }
        let leaving = subscribe("leaving")
        let listener = Task { for await _ in leaving {} }
        let staying = subscribe("staying")
        _ = subscribe("never listened")
        #expect(ends.withLock { $0 } == ["never listened"])
        listener.cancel()
        await listener.value
        #expect(ends.withLock { $0 } == ["never listened", "leaving"])
        frames.finish()
        for await _ in staying {}
        #expect(ends.withLock { $0 } == ["never listened", "leaving", "staying"])
        for await _ in subscribe("too late") {}
        #expect(ends.withLock { $0 } == ["never listened", "leaving", "staying", "too late"])
    }
}

/// A session with one finger and a display, and nothing else overridden.
private final class OneFingerSession: DeviceSession, @unchecked Sendable {
    let device = FakeBackend.sampleDevices()[0]
    let capabilities: DeviceCapabilities = [.display, .touch]
    let screen = FakeDisplay(pixelSize: CGSize(width: 800, height: 1600), scale: 2)
    private let recorded = Mutex<[TouchPoint]>([])

    var display: (any DeviceDisplay)? { screen }
    var touches: [TouchPoint] { recorded.withLock { $0 } }

    func sendTouch(_ phase: TouchPhase, at point: CGPoint) async throws {
        recorded.withLock { $0.append(TouchPoint(phase: phase, location: point)) }
    }
}

/// A session that implements only `sendTouches`, as a multi-touch backend that does not pace.
private final class MultiTouchSession: DeviceSession, @unchecked Sendable {
    let device = FakeBackend.sampleDevices()[0]
    let capabilities: DeviceCapabilities = [.touch, .multiTouch]
    private let recorded = Mutex<[[TouchPoint]]>([])

    var batches: [[TouchPoint]] { recorded.withLock { $0 } }

    func sendTouches(_ touches: [TouchPoint]) async throws {
        recorded.withLock { $0.append(touches) }
    }
}

@Suite struct NewSessionDefaultsTests {
    @Test func automaticReplacementKeepsTheExistingCheckAndRequiresExplicitAppSupport() async throws {
        final class CheckedSession: DeviceSession {
            let device = FakeBackend.sampleDevices()[0]
            let capabilities: DeviceCapabilities = [.keyboard]
            func checkAutoReplacement(_ text: String) async throws {
                if text == "東京" { throw DeviceError.operationFailed("Unsupported text") }
            }
        }
        let session: any DeviceSession = CheckedSession()
        let target = try await session.autoReplacementTarget("ABC")
        #expect(target == nil)
        await #expect(throws: DeviceError.operationFailed("Unsupported text")) {
            try await session.autoReplacementTarget("東京")
        }
        await #expect(throws: DeviceError.unsupported("replacing text in an app")) {
            try await session.replaceTextInApp("ABC", target: ReplacementTarget(processID: 1, focus: "field"))
        }
    }

    @Test func liveTouchesGoThroughSendTouchesUnchanged() async throws {
        let session = MultiTouchSession()
        let touches = [
            TouchPoint(finger: 0, phase: .moved, location: CGPoint(x: 1, y: 2)),
            TouchPoint(finger: 1, phase: .began, location: CGPoint(x: 3, y: 4)),
        ]
        try await session.sendLiveTouches(touches)
        #expect(session.batches == [touches])
    }

    @Test func oneFingerUpdatesGoThroughSendTouchAndASecondFingerIsRefused() async throws {
        let session = OneFingerSession()
        try await session.sendTouches([TouchPoint(phase: .began, location: CGPoint(x: 5, y: 6))])
        #expect(session.touches == [TouchPoint(phase: .began, location: CGPoint(x: 5, y: 6))])

        await #expect(throws: DeviceError.self) {
            try await session.sendTouches([
                TouchPoint(finger: 0, phase: .moved, location: .zero),
                TouchPoint(finger: 1, phase: .began, location: .zero),
            ])
        }
        #expect(session.touches.count == 1, "nothing is sent when any finger is unsupported")
    }

    @Test func controlCenterIsASwipeDownFromTheTopRightCorner() async throws {
        let session = OneFingerSession()
        try await session.perform(.controlCenter)
        let touches = session.touches
        let first = try #require(touches.first)
        let last = try #require(touches.last)
        #expect(first.phase == .began && last.phase == .ended)
        // The screen is 400×800 points.
        #expect(first.location.x > 350 && first.location.y < 5)
        #expect(last.location.x == first.location.x && last.location.y > 250)
    }

    @Test func actionsWithNoGestureAreUnsupported() async {
        let session = OneFingerSession()
        await #expect(throws: DeviceError.self) { try await session.perform(.shake) }
        await #expect(throws: DeviceError.self) { _ = try await session.diagnosticReports() }
        await #expect(throws: DeviceError.self) {
            for try await _ in session.logStream(matching: .everything) {}
        }
        #expect(session.touches.isEmpty)
    }
}

@Suite struct DiagnosticsTests {
    private let entry = LogEntry(
        date: .now, level: .error, process: "NotesDemo", subsystem: "com.example.Notes", message: "Sync failed: 503"
    )

    @Test func logFiltersCombine() {
        #expect(LogFilter.everything.matches(entry))
        #expect(LogFilter(process: "NotesDemo", messageContains: "SYNC FAILED").matches(entry))
        #expect(!LogFilter(process: "SpringBoard").matches(entry))
        #expect(!LogFilter(subsystem: "com.apple.UIKit").matches(entry))
        #expect(!LogFilter(minimumLevel: .fault).matches(entry))
        #expect(!LogFilter(messageContains: "started").matches(entry))
    }

    @Test func fakeSessionServesReportsLogsAndAppData() async throws {
        let session = FakeSession(device: FakeBackend.sampleDevices()[0])
        let reports = try await session.diagnosticReports()
        #expect(reports.map(\.kind) == [.crash, .hang, .diagnostic], "newest first")
        let body = try await session.readDiagnosticReport(reports[0].id)
        #expect(String(decoding: body, as: UTF8.self).contains("EXC_BREAKPOINT"))
        try await session.deleteDiagnosticReport(reports[0].id)
        #expect(try await session.diagnosticReports().count == 2)

        let errors = try await session.recentLogs(
            matching: LogFilter(minimumLevel: .error), last: .seconds(60), limit: 10
        )
        #expect(errors.map(\.message) == ["Sync failed: the server returned 503"])

        let stream = session.logStream(matching: LogFilter(process: "NotesDemo"))
        async let firstLive = stream.first { _ in true }
        try await Task.sleep(for: .milliseconds(50))
        session.appendLog(LogEntry(date: .now, process: "SpringBoard", message: "ignored"))
        session.appendLog(LogEntry(date: .now, process: "NotesDemo", message: "live line"))
        #expect(try await firstLive?.message == "live line")

        let directory = FileManager.default.temporaryDirectory.appending(path: "tether-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: directory) }
        let package = try await session.downloadAppData(bundleID: "com.example.Notes", to: directory)
        #expect(package.lastPathComponent == "Notes Demo.xcappdata")
        #expect(FileManager.default.fileExists(atPath: package.appending(path: "AppData/Documents/notes.txt").path))
    }
}

@Suite struct OrientationTests {
    private let native = CGSize(width: 400, height: 800)

    @Test func uprightSizeSwapsOnlyInLandscape() {
        #expect(DeviceOrientation.portrait.uprightSize(for: native) == native)
        #expect(DeviceOrientation.portraitUpsideDown.uprightSize(for: native) == native)
        #expect(DeviceOrientation.landscapeLeft.uprightSize(for: native) == CGSize(width: 800, height: 400))
        #expect(DeviceOrientation.landscapeRight.uprightSize(for: native) == CGSize(width: 800, height: 400))
    }

    /// The native top-left corner is where the device's top-left is; turning the device moves it.
    @Test func theNativeTopLeftCornerLandsWhereTheDeviceCornerIs() {
        let corner = CGPoint.zero
        #expect(DeviceOrientation.portrait.uprightPoint(for: corner, in: native) == CGPoint(x: 0, y: 0))
        // Top edge points left: the device's top-left corner is at the viewer's bottom-left.
        #expect(DeviceOrientation.landscapeLeft.uprightPoint(for: corner, in: native) == CGPoint(x: 0, y: 400))
        #expect(DeviceOrientation.portraitUpsideDown.uprightPoint(for: corner, in: native) == CGPoint(x: 400, y: 800))
        // Top edge points right: the device's top-left corner is at the viewer's top-right.
        #expect(DeviceOrientation.landscapeRight.uprightPoint(for: corner, in: native) == CGPoint(x: 800, y: 0))
    }

    @Test(arguments: DeviceOrientation.allCases)
    func nativeAndUprightPointsRoundTrip(_ orientation: DeviceOrientation) {
        for point in [CGPoint(x: 0, y: 0), CGPoint(x: 37, y: 512), CGPoint(x: 400, y: 800)] {
            let upright = orientation.uprightPoint(for: point, in: native)
            let size = orientation.uprightSize(for: native)
            #expect((0...size.width).contains(upright.x) && (0...size.height).contains(upright.y))
            #expect(orientation.nativePoint(for: upright, in: native) == point)
        }
    }

    @Test func rectanglesKeepTheirAreaAndStayInside() {
        let rect = CGRect(x: 20, y: 100, width: 60, height: 30)
        for orientation in DeviceOrientation.allCases {
            let upright = orientation.uprightRect(for: rect, in: native)
            #expect(upright.width * upright.height == rect.width * rect.height)
            #expect(CGRect(origin: .zero, size: orientation.uprightSize(for: native)).contains(upright))
            #expect((upright.width == rect.width) == !orientation.isLandscape)
        }
    }

    @Test func fourQuarterTurnsComeBackAround() {
        for start in DeviceOrientation.allCases {
            #expect(start.rotatedLeft.rotatedLeft.rotatedLeft.rotatedLeft == start)
            #expect(start.rotatedLeft.rotatedRight == start)
            #expect(start.rotatedRight.quarterTurnsToUpright == (start.quarterTurnsToUpright + 1) % 4)
        }
        #expect(DeviceOrientation.portrait.rotatedLeft == .landscapeLeft)
        for start in DeviceOrientation.allCases {
            #expect(start.turned(by: .portrait) == start)
            #expect(start.turned(by: .landscapeRight) == start.rotatedRight)
            for turn in DeviceOrientation.allCases {
                #expect(start.turned(by: turn).turnedBack(by: turn) == start)
            }
        }
    }
}

@Suite struct DeviceManagementTests {
    @Test func aRuntimeWithoutAListSupportsItsWholePlatform() {
        let catalog = FakeBackend.sampleCatalog
        let pro = catalog.templates[1]
        let pad = catalog.templates[2]
        #expect(catalog.runtimes[0].supports(pro))
        #expect(!catalog.runtimes[0].supports(pad))
        #expect(!catalog.runtimes[1].supports(pro))
        #expect(catalog.runtimes[1].supports(pad))
        #expect(catalog.newestRuntime(for: pro)?.id == "fake.ios-27-0")
        #expect(catalog.newestRuntime(for: pad)?.id == "fake.ios-26-3")
    }

    @Test func theRegistryCreatesRenamesAndDeletesDevices() async throws {
        let backend = FakeBackend()
        let registry = DeviceRegistry(backends: [backend])
        let catalogs = await registry.catalogs()
        #expect(catalogs.map(\.backendID) == ["fake"])

        let created = try await registry.createDevice(
            backendID: "fake", name: "  Test Phone ", templateID: "fake.iphone-17", runtimeID: "fake.ios-26-3"
        )
        #expect(created.name == "Test Phone")
        #expect(created.state == .shutdown)
        #expect(await registry.devices().contains { $0.id == created.id })

        try await registry.renameDevice(created.id, to: "Renamed")
        #expect(await registry.devices().first { $0.id == created.id }?.name == "Renamed")
        await #expect(throws: DeviceError.self) { try await registry.renameDevice(created.id, to: "   ") }

        try await registry.deleteDevice(created.id)
        #expect(await registry.devices().contains { $0.id == created.id } == false)
        await #expect(throws: DeviceError.self) { try await registry.deleteDevice(created.id) }
    }

    @Test func aModelNameAndAVersionPickTheTypeAndTheOS() throws {
        let catalog = FakeBackend.sampleCatalog
        let newest = try catalog.resolve(model: "iphone 17", osVersion: nil)
        #expect(newest.template.id == "fake.iphone-17")
        #expect(newest.runtime.id == "fake.ios-27-0")
        let older = try catalog.resolve(model: " iPhone 17 ", osVersion: "26.3")
        #expect(older.runtime.id == "fake.ios-26-3")
        // The identifier, the OS name and a longer full version all name the same thing.
        #expect(try catalog.resolve(model: "fake.iphone-17", osVersion: "iOS 26.3").runtime.id == "fake.ios-26-3")
        #expect(try catalog.resolve(model: "iPad (A16)", osVersion: "fake.ios-26-3").template.id == "fake.ipad-a16")
        let patched = DeviceCatalog(
            templates: catalog.templates,
            runtimes: [OSRuntime(id: "fake.ios-26-3", name: "iOS 26.3", platform: .iOS, version: "26.3.1")])
        #expect(try patched.resolve(model: "iPhone 17", osVersion: "26.3").runtime.version == "26.3.1")
        #expect(try patched.resolve(model: "iPhone 17", osVersion: "26").runtime.version == "26.3.1")
    }

    @Test func aModelOrVersionThatMatchesNothingListsTheChoices() {
        let catalog = FakeBackend.sampleCatalog
        #expect(throws: DeviceError.self) { try catalog.resolve(model: "iPhone 99", osVersion: nil) }
        do {
            _ = try catalog.resolve(model: "iPhone 99", osVersion: nil)
        } catch {
            let message = "\(error)"
            #expect(message.contains("iPhone 17") && message.contains("iPad (A16)"), "\(message)")
        }
        do {
            // The iPad has no iOS 27.0 here; only 26.3 can run it.
            _ = try catalog.resolve(model: "iPad (A16)", osVersion: "27.0")
            Issue.record("27.0 cannot run the iPad")
        } catch {
            #expect("\(error)".contains("iOS 26.3"), "\(error)")
        }
        #expect(throws: DeviceError.self) { try catalog.resolve(model: "iPhone 17", osVersion: "2") }
    }

    @Test func anAndroidProfileIsChosenByItsShortNameAndAnImageByItsID() throws {
        let catalog = DeviceCatalog(
            templates: [DeviceTemplate(id: "pixel-9", name: "Pixel 9 (1080 × 2424, 420 dpi)", platform: .android)],
            runtimes: [
                OSRuntime(id: "system-images/android-36/google_apis/arm64-v8a/", name: "Android 16", platform: .android, version: "16"),
                OSRuntime(id: "system-images/android-35/google_apis/arm64-v8a/", name: "Android 15", platform: .android, version: "15"),
            ])
        let newest = try catalog.resolve(model: "pixel 9", osVersion: nil)
        #expect(newest.template.id == "pixel-9")
        #expect(newest.runtime.version == "16")
        let older = try catalog.resolve(model: "pixel-9", osVersion: "system-images/android-35/google_apis/arm64-v8a/")
        #expect(older.runtime.version == "15")
        #expect(catalog.templates[0].shortName == "Pixel 9")
        #expect(catalog.templates[0].hardwareSummary == "1080 × 2424, 420 dpi")
        // Apple's names stay whole.
        #expect(DeviceTemplate(id: "a", name: "iPad (A16)", platform: .iPadOS).shortName == "iPad (A16)")
        #expect(DeviceTemplate(id: "a", name: "iPad (A16)", platform: .iPadOS).hardwareSummary == nil)
    }

    @Test func anAndroidProfileWithoutASystemImageSaysWhatToInstall() {
        let catalog = DeviceCatalog(templates: [DeviceTemplate(id: "pixel-9", name: "Pixel 9", platform: .android)])
        do {
            _ = try catalog.resolve(model: "Pixel 9", osVersion: nil)
            Issue.record("there is no system image")
        } catch {
            #expect("\(error)".contains("arm64-v8a"), "\(error)")
        }
    }

    @Test func theCreatableDevicesListAndroidOrSayWhyNot() {
        let withImages = CreatableDevices([
            BackendCatalog(backendID: "fake", displayName: "Fake", catalog: FakeBackend.sampleCatalogWithAndroid)
        ])
        let pixel = withImages.models.first { $0.id == "pixel-9" }
        #expect(pixel?.name == "Pixel 9")
        #expect(pixel?.platform == .android)
        #expect(pixel?.hardware == "1080 × 2424, 420 dpi")
        #expect(pixel?.runtimeIDs == ["system-images/android-36/google_apis/arm64-v8a/"])
        #expect(withImages.models.first { $0.id == "fake.iphone-17" }?.hardware == nil)
        #expect(withImages.unavailable.isEmpty)

        let sdkWithoutImages = DeviceCatalog(templates: [DeviceTemplate(id: "pixel-9", name: "Pixel 9", platform: .android)])
        let without = CreatableDevices([
            BackendCatalog(backendID: "fake", displayName: "Fake", catalog: FakeBackend.sampleCatalog),
            BackendCatalog(backendID: "android", displayName: "Android", catalog: sdkWithoutImages),
        ])
        #expect(!without.models.contains { $0.platform == .android })
        #expect(without.unavailable.map(\.platform) == [.android])
        #expect(without.unavailable.first?.reason == DeviceCatalog.noAndroidSystemImage)

        // No SDK: no Android catalog, nothing said.
        let none = CreatableDevices([BackendCatalog(backendID: "fake", displayName: "Fake", catalog: FakeBackend.sampleCatalog)])
        #expect(none.unavailable.isEmpty)
        #expect(!none.models.contains { $0.platform == .android })
    }

    @Test func theRegistryCreatesAnAndroidEmulatorFromWordsAndNeverReusesAnAVDID() async throws {
        let registry = DeviceRegistry(backends: [FakeBackend(catalog: FakeBackend.sampleCatalogWithAndroid)])
        let created = try await registry.createSimulator(name: "Test Pixel", model: "Pixel 9", osVersion: nil)
        #expect(created.kind == .emulator)
        #expect(created.platform == .android)
        #expect(created.id == DeviceID("Test_Pixel"))
        await #expect(throws: DeviceError.self) {
            try await registry.createSimulator(name: "test pixel", model: "pixel-9", osVersion: nil)
        }
    }

    @Test func theRegistryCreatesASimulatorFromWords() async throws {
        let registry = DeviceRegistry(backends: [FakeBackend()])
        let created = try await registry.createSimulator(name: "Words", model: "iPhone 17", osVersion: "26.3")
        #expect(created.name == "Words")
        #expect(created.osVersion == "26.3")
        #expect(created.state == .shutdown)
        await #expect(throws: DeviceError.self) {
            try await registry.createSimulator(name: "Nope", model: "iPhone 99", osVersion: nil)
        }
        #expect(await registry.devices().contains { $0.name == "Nope" } == false)
        await #expect(throws: DeviceError.self) {
            try await DeviceRegistry(backends: []).createSimulator(name: "x", model: "iPhone 17", osVersion: nil)
        }
    }

    @Test func theRegistryClonesAndErasesOnlyShutDownSimulators() async throws {
        let backend = FakeBackend(catalog: FakeBackend.sampleCatalogWithAndroid)
        let registry = DeviceRegistry(backends: [backend])
        let android = try await registry.createSimulator(name: "Test Pixel", model: "Pixel 9", osVersion: nil)
        for id in [DeviceID("FAKE-IPHONE"), DeviceID("FAKE-PHONE"), android.id] {
            await #expect(throws: DeviceError.self) { try await registry.cloneSimulator(id, name: "Copy") }
            await #expect(throws: DeviceError.self) { try await registry.eraseSimulator(id) }
        }
        let source = try await registry.resolve("Fake iPad")
        let copy = try await registry.cloneSimulator(source.id, name: "Test Copy")
        #expect(copy.id != source.id && copy.modelName == source.modelName && copy.state == .shutdown)
        #expect(try await registry.resolve("Test Copy") == copy)
        try await registry.eraseSimulator(copy.id)
        #expect(backend.wiped == [copy.id])
        #expect(try await registry.resolve("Fake iPad") == source)
        #expect(try await registry.resolve("Test Copy") == copy)
    }

    @Test func bootOptionsSavedBeforeColdBootStillDecode() throws {
        let old = try JSONDecoder().decode(BootOptions.self, from: Data(#"{"slim":true}"#.utf8))
        #expect(old == BootOptions(slim: true, coldBoot: false))
        let cold = BootOptions(coldBoot: true)
        #expect(try JSONDecoder().decode(BootOptions.self, from: JSONEncoder().encode(cold)) == cold)
    }

    @Test func slimIsRememberedWhileTheDeviceRuns() async throws {
        let registry = DeviceRegistry(backends: [FakeBackend()])
        try await registry.boot("FAKE-IPAD", options: BootOptions(slim: true))
        #expect(await registry.devices().first { $0.id == "FAKE-IPAD" }?.isSlim == true)
        try await registry.shutdown("FAKE-IPAD")
        #expect(await registry.devices().first { $0.id == "FAKE-IPAD" }?.isSlim == false)
        try await registry.boot("FAKE-IPAD")
        #expect(await registry.devices().first { $0.id == "FAKE-IPAD" }?.isSlim == false)
    }
}

@Suite struct DeviceSettingsTests {
    @Test func contentSizesAreOrdered() {
        #expect(ContentSize.extraSmall < .large)
        #expect(ContentSize.extraExtraExtraLarge < .accessibilityMedium)
        #expect(!ContentSize.large.isAccessibilitySize)
        #expect(ContentSize.accessibilityLarge.isAccessibilitySize)
        #expect(ContentSize(rawValue: "extra-extra-large") == .extraExtraLarge)
    }

    @Test func theFakeKeepsSettingsOrientationAndLocation() async throws {
        let session = FakeSession(device: FakeBackend.sampleDevices()[0])
        try await session.apply(.appearance(.dark))
        try await session.apply(.contentSize(.accessibilityLarge))
        try await session.setSimulatedLocation(GeoLocation(latitude: 10.77, longitude: 106.7))
        let settings = try await session.settings()
        #expect(settings.appearance == .dark)
        #expect(settings.contentSize == .accessibilityLarge)
        #expect(settings.simulatedLocation == GeoLocation(latitude: 10.77, longitude: 106.7))
        await #expect(throws: DeviceError.self) {
            try await session.setSimulatedLocation(GeoLocation(latitude: 120, longitude: 0))
        }

        var updates = session.orientationUpdates().makeAsyncIterator()
        #expect(await updates.next() == .portrait)
        try await session.setOrientation(.landscapeLeft)
        #expect(session.orientation == .landscapeLeft)
        #expect(await updates.next() == .landscapeLeft)
    }

    @Test func aPlainSessionDoesNotRotateOrChangeSettings() async throws {
        let session = OneFingerSession()
        #expect(session.orientation == .portrait)
        var updates = session.orientationUpdates().makeAsyncIterator()
        #expect(await updates.next() == .portrait)
        #expect(await updates.next() == nil)
        await #expect(throws: DeviceError.self) { try await session.setOrientation(.landscapeLeft) }
        await #expect(throws: DeviceError.self) { _ = try await session.settings() }
        #expect(try await session.refreshOrientation() == .portrait)
        await #expect(throws: DeviceError.self) { try await session.systemBack() }
        await #expect(throws: DeviceError.self) { _ = try await session.hideKeyboard() }
        await #expect(throws: DeviceError.self) { _ = try await session.runningApps() }
    }
}

@Suite struct DisplayColorTests {
    @Test func aScreenshotKeepsTheDisplaysColourSpace() throws {
        let display = FakeDisplay(pixelSize: CGSize(width: 40, height: 80), scale: 2)
        let frame = try #require(display.latestFrame)
        let p3 = try #require(CGColorSpace(name: CGColorSpace.displayP3))

        let plain = try Screenshot(surface: frame.surface, scale: 2)
        #expect(plain.image.colorSpace?.name == CGColorSpace.sRGB)
        let wide = try Screenshot(surface: frame.surface, scale: 2, colorSpace: p3)
        #expect(wide.image.colorSpace?.name == CGColorSpace.displayP3)
        // Tagging changes how the numbers are read, not the numbers.
        #expect(try pixel(of: plain.image, x: 20, y: 2) == pixel(of: wide.image, x: 20, y: 2))
        #expect(DisplayInfo(pixelSize: .zero, scale: 1, colorSpaceName: CGColorSpace.displayP3 as String).colorSpace?.name == CGColorSpace.displayP3)
        #expect(DisplayInfo(pixelSize: .zero, scale: 1).colorSpace == nil)
    }

    /// The stored RGBA bytes of one pixel, row 0 at the top.
    private func pixel(of image: CGImage, x: Int, y: Int) throws -> [UInt8] {
        let data = try #require(image.dataProvider?.data as Data?)
        let offset = y * image.bytesPerRow + x * 4
        return Array(data[offset..<offset + 4])
    }
}

@Suite struct ExtendedSettingsTests {
    @Test func everySettingRoundTripsThroughASession() async throws {
        let session = FakeSession(device: FakeBackend.sampleDevices(backendID: "fake")[0])
        let changes: [DeviceSetting] = [
            .appearance(.dark), .contentSize(.accessibilityLarge), .increaseContrast(true), .reduceMotion(true),
            .reduceTransparency(true), .showBorders(true), .voiceOver(true), .slowAnimations(true), .colorFilter(.deuteranopia),
            .liquidGlass(0.75), .volume(0.25), .audioOutput(.device(uid: "speaker")), .audioInput(.device(uid: "mic")),
        ]
        for change in changes { try await session.apply(change) }

        let expected = DeviceSettingsState(
            appearance: .dark, contentSize: .accessibilityLarge, increaseContrast: true, reduceMotion: true,
            reduceTransparency: true, showBorders: true, voiceOver: true, slowAnimations: true, colorFilter: .deuteranopia,
            liquidGlass: 0.75, volume: 0.25, audioOutput: .device(uid: "speaker"), audioInput: .device(uid: "mic")
        )
        #expect(try await session.settings() == expected)
    }

    @Test func slidersAreClampedToTheirRange() {
        let state = DeviceSettingsState().applying(.volume(1.5)).applying(.liquidGlass(-2))
        #expect(state.volume == 1)
        #expect(state.liquidGlass == 0)
    }

    @Test func slowAnimationsHasItsOwnKeyAndIsSupportedWhenReported() {
        let state = DeviceSettingsState().applying(.slowAnimations(true))
        #expect(state.slowAnimations == true)
        #expect(state.reports(.slowAnimations))
        #expect(DeviceSetting.slowAnimations(false).key == .slowAnimations)
        #expect(DeviceSettingsSupport.inferred(from: state, supportsLocation: false).isSupported(.slowAnimations))
        #expect(!DeviceSettingsSupport.inferred(from: DeviceSettingsState(), supportsLocation: false).isSupported(.slowAnimations))
    }
}

@Suite struct AppManagementTests {
    @Test func appsSayWhetherTheyCanBeRemovedAndWhetherTheirDataIsReadable() {
        let system = AppInfo(bundleID: "com.apple.Maps", name: "Maps", isSystemApp: true)
        #expect(!system.isRemovable && !system.isDeveloperApp)
        let store = AppInfo(bundleID: "com.shop.app", name: "Shop")
        #expect(store.isRemovable && !store.isDeveloperApp)
        let removableSystem = AppInfo(bundleID: "com.apple.news", name: "News", isSystemApp: true, isRemovable: true)
        #expect(removableSystem.isRemovable)
    }
}

@Suite struct SettingsSupportTests {
    final class MinimalSession: DeviceSession {
        let device = FakeBackend.sampleDevices()[0]
        let capabilities: DeviceCapabilities
        let state: DeviceSettingsState?
        init(capabilities: DeviceCapabilities, state: DeviceSettingsState?) {
            self.capabilities = capabilities
            self.state = state
        }
        func settings() async throws -> DeviceSettingsState {
            guard let state else { throw DeviceError.operationFailed("unreadable") }
            return state
        }
    }

    @Test func defaultInfersSupportFromReportedFields() async {
        let session = MinimalSession(capabilities: [.settings], state: DeviceSettingsState(appearance: .dark, reduceMotion: false))
        let support = await session.settingsSupport()
        #expect(support.isSupported(.appearance))
        #expect(support.isSupported(.reduceMotion))
        #expect(!support.isSupported(.volume))
        #expect(support.reason(for: .volume) != nil)
        #expect(support.reason(for: .simulatedLocation) == "This device cannot simulate a location.")
        #expect(support.supportedKeys == [.appearance, .reduceMotion])
    }

    @Test func withoutTheCapabilityNothingIsSupportedButLocationCanBe() async {
        let session = MinimalSession(capabilities: [.location], state: nil)
        let support = await session.settingsSupport()
        #expect(support.supportedKeys == [.simulatedLocation])
        #expect(support.reason(for: .appearance) == "This device cannot change settings.")
    }

    @Test func aFailedReadExplainsItself() async {
        let session = MinimalSession(capabilities: [.settings], state: nil)
        let support = await session.settingsSupport()
        #expect(support.reason(for: .appearance)?.contains("unreadable") == true)
    }

    @Test func fakeReportsAndEnforcesUnsupportedSettings() async throws {
        let session = FakeSession(device: FakeBackend.sampleDevices()[0])
        // A sample iPhone simulator changes everything but an emulator's battery and network link,
        // and Android's airplane mode.
        #expect(await session.settingsSupport().supportedKeys
            == DeviceSettingKey.allCases.filter { !DeviceSettingsSupport.emulatorOnlyKeys.contains($0) && $0 != .airplaneMode })
        await #expect(throws: DeviceError.unsupported(FakeSession.noAirplaneModeReason)) { try await session.apply(.airplaneMode(true)) }
        session.setUnsupportedSettings([.volume: "No volume here."])
        #expect(try await session.settings().volume == nil)
        #expect(await session.settingsSupport().reason(for: .volume) == "No volume here.")
        await #expect(throws: DeviceError.unsupported("No volume here.")) { try await session.apply(.volume(0.3)) }
        try await session.apply(.appearance(.dark))
    }

    @Test func everySettingNamesItsKeyAndSupportRoundTripsThroughJSON() throws {
        #expect(DeviceSetting.audioInput(.system).key == .audioInput)
        let support = DeviceSettingsSupport([.appearance: .supported, .volume: .unsupported(reason: "no")], fallbackReason: "fallback")
        let decoded = try JSONDecoder().decode(DeviceSettingsSupport.self, from: JSONEncoder().encode(support))
        #expect(decoded == support)
        #expect(decoded.reason(for: .voiceOver) == "fallback")
    }
}
