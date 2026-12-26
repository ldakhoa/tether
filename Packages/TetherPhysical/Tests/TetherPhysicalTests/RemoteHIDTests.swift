import CoreGraphics
import Foundation
import Synchronization
import TetherCore
import TetherPhysicalBridge
import Testing
import XPC

@testable import TetherPhysical

/// Stands in for the connection to a device's HID service and remembers what was sent.
final class FakeHIDChannel: RemoteHIDChannel {
    enum Sent: Equatable {
        case frame(first: CGPoint, second: CGPoint?, event: UInt64, edge: UInt64)
        case button(page: UInt64, usage: UInt64, down: Bool)
        case key(usage: UInt64, down: Bool)
    }

    private struct State {
        var sent: [Sent] = []
        var times: [ContinuousClock.Instant] = []
        var invalidated = false
        var failsSends = false
    }

    private let state = Mutex(State())

    var sent: [Sent] { state.withLock { $0.sent } }
    /// When each of `sent` arrived.
    var times: [ContinuousClock.Instant] { state.withLock { $0.times } }
    var frames: [Sent] { sent.filter { if case .frame = $0 { true } else { false } } }
    var isInvalidated: Bool { state.withLock { $0.invalidated } }

    /// From now on every send fails, as when the device closed the connection.
    func breakConnection() { state.withLock { $0.failsSends = true } }

    private func record(_ item: Sent) throws {
        try state.withLock { state in
            if state.failsSends || state.invalidated {
                state.invalidated = true
                throw NSError(domain: TPBErrorDomain, code: TPBError.connectionClosed.rawValue)
            }
            state.sent.append(item)
            state.times.append(.now)
        }
    }

    func sendDigitizerFrame(withFirst first: CGPoint, second: CGPoint, hasSecond: Bool, event: TPBDigitizerEvent, edge: UInt64) throws {
        try record(.frame(first: first, second: hasSecond ? second : nil, event: event.rawValue, edge: edge))
    }

    func sendButton(withPage page: UInt64, usage: UInt64, down: Bool) throws {
        try record(.button(page: page, usage: usage, down: down))
    }

    func sendKey(withUsage usage: UInt64, down: Bool) throws {
        try record(.key(usage: usage, down: down))
    }

    func invalidate() { state.withLock { $0.invalidated = true } }
}

/// Opens fake channels, or fails, and counts the attempts.
final class FakeHIDOpener: Sendable {
    private let state = Mutex<(attempts: Int, channels: [FakeHIDChannel], fails: Bool)>((0, [], false))

    init(fails: Bool = false) { state.withLock { $0.fails = fails } }

    var attempts: Int { state.withLock { $0.attempts } }
    var channels: [FakeHIDChannel] { state.withLock { $0.channels } }
    var latest: FakeHIDChannel? { channels.last }
    func setFails(_ fails: Bool) { state.withLock { $0.fails = fails } }

    func open() throws -> any RemoteHIDChannel {
        try state.withLock { state in
            state.attempts += 1
            if state.fails { throw DeviceError.operationFailed("The input service did not answer.") }
            let channel = FakeHIDChannel()
            state.channels.append(channel)
            return channel
        }
    }
}

// MARK: - Messages

@Suite("Remote HID messages")
struct RemoteHIDMessageTests {
    private func payload(_ message: [String: Any]) throws -> [String: Any] {
        try #require(message["payload"] as? [String: Any])
    }

    private func point(_ value: Any?) throws -> CGPoint {
        let point = try #require(value as? [String: Any])
        return CGPoint(x: try #require(point["x"] as? Double), y: try #require(point["y"] as? Double))
    }

    @Test func aDigitizerFrameIsDtuhiddsIndigoDigitizerEvent() throws {
        let one = TPBDigitizerMessageSummary(CGPoint(x: 0.25, y: 0.5), .zero, false, .start, DigitizerEdge.bottom.rawValue)
        #expect(one["messageType"] as? String == "IndigoDigitizerEvent")
        #expect(one["isBarrier"] as? Bool == false)
        #expect(one["featureIdentifier"] as? String == RemoteHIDInput.digitizerFeature)
        let body = try payload(one)
        #expect(try point(body["pointOne"]) == CGPoint(x: 0.25, y: 0.5))
        #expect(body["pointTwo"] == nil)
        #expect((body["eventType"] as? NSNumber)?.uint64Value == 0)
        #expect((body["edge"] as? NSNumber)?.uint64Value == 3)
        #expect((body["target"] as? NSNumber)?.uint64Value == 0)

        // A second finger adds pointTwo; the last lift is event 2.
        let two = try payload(TPBDigitizerMessageSummary(CGPoint(x: 0.1, y: 0.2), CGPoint(x: 0.3, y: 0.4), true, .position, 0))
        #expect(try point(two["pointTwo"]) == CGPoint(x: 0.3, y: 0.4))
        #expect((two["eventType"] as? NSNumber)?.uint64Value == 1)
        let end = try payload(TPBDigitizerMessageSummary(.zero, .zero, false, .end, 0))
        #expect((end["eventType"] as? NSNumber)?.uint64Value == 2)
    }

    @Test func buttonsAndKeysAreOneBasedStates() throws {
        let down = TPBButtonMessageSummary(0x0C, 0x40, true)
        #expect(down["messageType"] as? String == "IndigoButtonEvent")
        let body = try payload(down)
        #expect((body["usagePage"] as? NSNumber)?.uint64Value == 0x0C)
        #expect((body["usageCode"] as? NSNumber)?.uint64Value == 0x40)
        #expect((body["state"] as? NSNumber)?.uint64Value == 1)
        #expect((try payload(TPBButtonMessageSummary(0x0C, 0x40, false))["state"] as? NSNumber)?.uint64Value == 2)

        let key = TPBKeyMessageSummary(0x04, true)
        #expect(key["messageType"] as? String == "IndigoKeyboardButtonEvent")
        #expect((try payload(key)["usageCode"] as? NSNumber)?.uint64Value == 0x04)
        #expect((try payload(TPBKeyMessageSummary(0x04, false))["state"] as? NSNumber)?.uint64Value == 2)
    }

    @Test func theServiceListingGivesEachServicesPortAndFeatures() throws {
        func service(port: String?, features: [String]) -> xpc_object_t {
            let value = xpc_dictionary_create(nil, nil, 0)
            if let port { xpc_dictionary_set_string(value, "Port", port) }
            let list = xpc_array_create(nil, 0)
            for feature in features { xpc_array_append_value(list, xpc_string_create(feature)) }
            let properties = xpc_dictionary_create(nil, nil, 0)
            xpc_dictionary_set_value(properties, "Features", list)
            xpc_dictionary_set_value(value, "Properties", properties)
            return value
        }
        let services = xpc_dictionary_create(nil, nil, 0)
        xpc_dictionary_set_value(services, TPBIndigoHIDServiceName, service(port: "54321", features: [RemoteHIDInput.digitizerFeature]))
        xpc_dictionary_set_value(services, "com.example.noport", service(port: nil, features: []))
        xpc_dictionary_set_value(services, "com.example.toolarge", service(port: "70000", features: []))
        let message = xpc_dictionary_create(nil, nil, 0)
        xpc_dictionary_set_string(message, "MessageType", "Handshake")
        xpc_dictionary_set_value(message, "Services", services)

        let parsed = try #require(TPBServicesFromHandshake(message))
        let hid = try #require(parsed[TPBIndigoHIDServiceName])
        #expect(hid.port == 54321)
        #expect(hid.features == [RemoteHIDInput.digitizerFeature])
        #expect(parsed["com.example.noport"]?.port == 0)
        #expect(parsed["com.example.toolarge"]?.port == 0)

        // Anything but a handshake is not a listing.
        let other = xpc_dictionary_create(nil, nil, 0)
        xpc_dictionary_set_string(other, "MessageType", "Heartbeat")
        #expect(TPBServicesFromHandshake(other) == nil)
        #expect(TPBServicesFromHandshake(xpc_string_create("Handshake")) == nil)
    }
}

// MARK: - Finding the service

@Suite("Remote HID discovery")
struct RemoteHIDDiscoveryTests {
    /// `nettop -L 1 -m tcp -n -x -p remoted -J state` as it prints remoted's connections, with
    /// made-up addresses.
    static let tunnel = "fd00:1234:5678:9abc::1"
    static let nettop = """
        ,state,
        remoted.368,,
        tcp6 fd00:1234:5678:9abc::2.59908<->*.*,Listen,
        tcp6 fd00:1234:5678:9abc::2.50791<->fd00:1234:5678:9abc::1.60001,Established,
        tcp6 fd00:1234:5678:9abc::2.50790<->fd00:1234:5678:9abc::1.58268,Established,
        tcp6 fd00:1234:5678:9abc::2.50792<->fd00:1234:5678:9abc::1.58268,Established,
        tcp6 fd00:1234:5678:9abc::2.50794<->fd00:1234:5678:9abc::1.62000,CloseWait,
        tcp6 fd00:1234:5678:9abc::2.50795<->fd00:1234:5678:9abc::10.63000,Established,
        tcp6 fe80::1%anpi1.58723<->fe80::2%anpi1.58783,Established,
        tcp4 192.0.2.4.50796<->192.0.2.5.443,Established,
        """

    @Test func remotedsConnectionsToTheTunnelAreTheCandidates() {
        // Oldest connection first, each port once; other states and other addresses are left out.
        #expect(RemoteHIDLocator.discoveryPorts(nettop: Self.nettop, tunnelAddress: Self.tunnel) == [58268, 60001])
        #expect(RemoteHIDLocator.discoveryPorts(nettop: Self.nettop, tunnelAddress: "192.0.2.5") == [443])
        #expect(RemoteHIDLocator.discoveryPorts(nettop: Self.nettop, tunnelAddress: "FE80::2") == [58783])
        // An address must match whole.
        #expect(RemoteHIDLocator.discoveryPorts(nettop: Self.nettop, tunnelAddress: "192.0.2.50").isEmpty)
        #expect(RemoteHIDLocator.discoveryPorts(nettop: "", tunnelAddress: Self.tunnel).isEmpty)
    }

    private static func listing(hidPort: UInt16) -> [String: TPBRemoteService] {
        // TPBRemoteService has no public initializer: build it from a handshake, as the device does.
        let services = xpc_dictionary_create(nil, nil, 0)
        let hid = xpc_dictionary_create(nil, nil, 0)
        xpc_dictionary_set_string(hid, "Port", String(hidPort))
        xpc_dictionary_set_value(services, TPBIndigoHIDServiceName, hid)
        let message = xpc_dictionary_create(nil, nil, 0)
        xpc_dictionary_set_string(message, "MessageType", "Handshake")
        xpc_dictionary_set_value(message, "Services", services)
        return TPBServicesFromHandshake(message) ?? [:]
    }

    @Test func theListingPortGivesTheServiceAndIsRemembered() async throws {
        let reads = Mutex(0)
        let locator = RemoteHIDLocator(
            readConnections: {
                reads.withLock { $0 += 1 }
                return Self.nettop
            },
            readListing: { _, port in
                // Only the discovery port answers; the other times out.
                guard port == 58268 else { throw DeviceError.operationFailed("timed out") }
                return Self.listing(hidPort: 54680)
            }
        )
        let endpoint = try await locator.endpoint(tunnelAddress: Self.tunnel, deviceName: "Test iPhone")
        #expect(endpoint == RemoteHIDEndpoint(address: Self.tunnel, port: 54680))
        _ = try await locator.endpoint(tunnelAddress: Self.tunnel, deviceName: "Test iPhone")
        #expect(reads.withLock { $0 } == 1)
        // After a failed connection it looks again.
        locator.forget(Self.tunnel)
        _ = try await locator.endpoint(tunnelAddress: Self.tunnel, deviceName: "Test iPhone")
        #expect(reads.withLock { $0 } == 2)
    }

    @Test func aDeviceWithoutTheServiceSaysWhatToDo() async throws {
        let noTunnel = RemoteHIDLocator(readConnections: { "" }, readListing: { _, _ in [:] })
        await #expect(throws: DeviceError.self) {
            try await noTunnel.endpoint(tunnelAddress: Self.tunnel, deviceName: "Test iPhone")
        }
        let noService = RemoteHIDLocator(readConnections: { Self.nettop }, readListing: { _, _ in [:] })
        do {
            _ = try await noService.endpoint(tunnelAddress: Self.tunnel, deviceName: "Test iPhone")
            Issue.record("found a service that is not listed")
        } catch {
            #expect(error.localizedDescription.contains("Test iPhone does not offer its input service"))
        }
    }
}

// MARK: - Live input

@Suite("Remote HID input")
struct RemoteHIDInputTests {
    static let geometry = RemoteHIDInput.Geometry(pointSize: CGSize(width: 400, height: 800), orientation: .portrait, homeGesture: true)

    private func touch(_ finger: Int, _ phase: TouchPhase, _ x: CGFloat, _ y: CGFloat) -> TouchPoint {
        TouchPoint(finger: finger, phase: phase, location: CGPoint(x: x, y: y))
    }

    @Test func eachPhaseIsSentAsItArrivesInFractionsOfTheScreen() async throws {
        let opener = FakeHIDOpener()
        let input = RemoteHIDInput(deviceName: "Test iPhone") { try opener.open() }
        #expect(input.mayTry)
        #expect(input.status.contains("connects on first use"))

        try await input.deliver([touch(0, .began, 100, 200)], paced: false, geometry: Self.geometry)
        let channel = try #require(opener.latest)
        // Sent while the finger is still down.
        #expect(channel.frames == [.frame(first: CGPoint(x: 0.25, y: 0.25), second: nil, event: 0, edge: 0)])
        #expect(input.fingersDown == 1)
        #expect(input.status == "Live · CoreDevice HID")

        try await input.deliver([touch(0, .moved, 200, 400)], paced: false, geometry: Self.geometry)
        try await input.deliver([touch(0, .ended, 200, 400)], paced: false, geometry: Self.geometry)
        #expect(channel.frames.suffix(2) == [
            .frame(first: CGPoint(x: 0.5, y: 0.5), second: nil, event: 1, edge: 0),
            .frame(first: CGPoint(x: 0.5, y: 0.5), second: nil, event: 2, edge: 0),
        ])
        #expect(input.fingersDown == 0)
        #expect(opener.attempts == 1)
    }

    @Test func aTouchFromTheBottomEdgeCarriesTheEdgeUntilItLifts() async throws {
        let opener = FakeHIDOpener()
        let input = RemoteHIDInput(deviceName: "Test iPhone") { try opener.open() }
        try await input.deliver([touch(0, .began, 200, 799)], paced: false, geometry: Self.geometry)
        try await input.deliver([touch(0, .moved, 200, 500)], paced: false, geometry: Self.geometry)
        try await input.deliver([touch(0, .ended, 200, 400)], paced: false, geometry: Self.geometry)
        let edges = try #require(opener.latest).frames.map { frame -> UInt64 in
            if case .frame(_, _, _, let edge) = frame { edge } else { 99 }
        }
        #expect(edges == [DigitizerEdge.bottom.rawValue, DigitizerEdge.bottom.rawValue, DigitizerEdge.bottom.rawValue])

        // The next contact starts afresh.
        try await input.deliver([touch(0, .began, 200, 400)], paced: false, geometry: Self.geometry)
        #expect(try #require(opener.latest).frames.last == .frame(first: CGPoint(x: 0.5, y: 0.5), second: nil, event: 0, edge: 0))
    }

    @Test func twoFingersGoInOneFrame() async throws {
        let opener = FakeHIDOpener()
        let input = RemoteHIDInput(deviceName: "Test iPhone") { try opener.open() }
        try await input.deliver([touch(0, .began, 100, 400), touch(1, .began, 300, 400)], paced: false, geometry: Self.geometry)
        #expect(try #require(opener.latest).frames == [
            .frame(first: CGPoint(x: 0.25, y: 0.5), second: CGPoint(x: 0.75, y: 0.5), event: 0, edge: 0)
        ])
        try await input.deliver([touch(0, .ended, 100, 400), touch(1, .ended, 300, 400)], paced: false, geometry: Self.geometry)
        #expect(input.fingersDown == 0)
    }

    @Test func aScriptedStrokeIsPacedAndEndsUp() async throws {
        let opener = FakeHIDOpener()
        let input = RemoteHIDInput(deviceName: "Test iPhone") { try opener.open() }
        try await input.deliver([touch(0, .began, 100, 100)], paced: true, geometry: Self.geometry)
        try await input.deliver([touch(0, .moved, 100, 300)], paced: true, geometry: Self.geometry)
        try await input.deliver([touch(0, .ended, 100, 300)], paced: true, geometry: Self.geometry)
        let events = try #require(opener.latest).frames.map { frame -> UInt64 in
            if case .frame(_, _, let event, _) = frame { event } else { 99 }
        }
        #expect(events.first == 0)
        #expect(events.last == 2)
        #expect(input.fingersDown == 0)
    }

    @Test func aDroppedConnectionLiftsEverythingAndTheNextTouchReconnects() async throws {
        let opener = FakeHIDOpener()
        let input = RemoteHIDInput(deviceName: "Test iPhone") { try opener.open() }
        try await input.deliver([touch(0, .began, 100, 100)], paced: false, geometry: Self.geometry)
        try #require(opener.latest).breakConnection()
        await #expect(throws: DeviceError.self) {
            try await input.deliver([touch(0, .moved, 100, 200)], paced: false, geometry: Self.geometry)
        }
        #expect(input.fingersDown == 0)
        #expect(input.mayTry)
        try await input.deliver([touch(0, .began, 100, 100)], paced: false, geometry: Self.geometry)
        #expect(opener.attempts == 2)
        #expect(opener.latest?.frames.count == 1)
    }

    @Test func aFailedOpenSendsInputElsewhereForAWhile() async throws {
        let opener = FakeHIDOpener(fails: true)
        let input = RemoteHIDInput(deviceName: "Test iPhone") { try opener.open() }
        await #expect(throws: DeviceError.self) { try await input.connect() }
        #expect(!input.mayTry)
        #expect(input.failureMessage == "The input service did not answer.")
        #expect(input.status.hasPrefix("CoreDevice HID unavailable"))
    }

    @Test func closingLiftsAFingerStillDown() async throws {
        let opener = FakeHIDOpener()
        let input = RemoteHIDInput(deviceName: "Test iPhone") { try opener.open() }
        try await input.deliver([touch(0, .began, 100, 100)], paced: false, geometry: Self.geometry)
        input.invalidate()
        let channel = try #require(opener.latest)
        #expect(channel.frames.last == .frame(first: CGPoint(x: 0.25, y: 0.125), second: nil, event: 2, edge: 0))
        #expect(channel.isInvalidated)
        #expect(!input.mayTry)
        await #expect(throws: DeviceError.self) { try await input.connect() }
    }

    @Test func buttonsAreConsumerUsages() async throws {
        #expect(RemoteHIDInput.usage(for: .home)! == (0x0C, 0x40))
        #expect(RemoteHIDInput.usage(for: .lock)! == (0x0C, 0x30))
        #expect(RemoteHIDInput.usage(for: .siri)! == (0x0C, 0xCF))
        #expect(RemoteHIDInput.usage(for: .volumeUp)! == (0x0C, 0xE9))
        #expect(RemoteHIDInput.usage(for: .volumeDown)! == (0x0C, 0xEA))
        #expect(RemoteHIDInput.usage(for: .appSwitcher) == nil)
        #expect(RemoteHIDInput.usage(for: .side) == nil)

        let opener = FakeHIDOpener()
        let input = RemoteHIDInput(deviceName: "Test iPhone") { try opener.open() }
        try await input.press(.volumeUp, hold: .milliseconds(1))
        try await input.sendKey(HIDKey(0x04), down: true)
        try await input.sendKey(HIDKey(0x04), down: false)
        #expect(opener.latest?.sent == [
            .button(page: 0x0C, usage: 0xE9, down: true), .button(page: 0x0C, usage: 0xE9, down: false),
            .key(usage: 0x04, down: true), .key(usage: 0x04, down: false),
        ])
    }

    @Test func theFeaturesSayWhatLiveInputGives() {
        func feature(_ suffix: String) -> String { "com.apple.coredevice.feature.\(suffix)" }
        #expect(PhysicalMapping.liveInputCapabilities(features: [feature("remote.hid.button")]).isEmpty)
        #expect(PhysicalMapping.liveInputCapabilities(features: [RemoteHIDInput.digitizerFeature]) == [.touch, .multiTouch, .systemActions])
        #expect(
            PhysicalMapping.liveInputCapabilities(features: [RemoteHIDInput.digitizerFeature, feature("remote.hid.button"), feature("remote.hid.keyboard")])
                == [.touch, .multiTouch, .systemActions, .hardwareButtons, .keyboard]
        )
    }

    @Test func theListingGivesTheTunnelAddress() throws {
        let data = try ConnectionSwitchTests.FakeDeviceCtl.listing(transport: "wired", tunnelAddress: "fd00::1")
        let result = try #require(try JSONDecoder().decode(DeviceCtlEnvelope<DeviceListResult>.self, from: data).result)
        let record = try #require(result.devices.first.flatMap { PhysicalMapping.record(for: $0, includeSimulators: false) })
        #expect(record.tunnelAddress == "fd00::1")
    }
}

// MARK: - A session on a real device

@Suite("Live input on a real device")
struct LiveInputSessionTests {
    static let features = [
        "com.apple.coredevice.feature.capturescreenshot",
        RemoteHIDInput.digitizerFeature,
        "com.apple.coredevice.feature.remote.hid.button",
        "com.apple.coredevice.feature.remote.hid.keyboard",
    ]

    static let missingProject = URL(filePath: "/nonexistent/TetherDriver.xcodeproj")

    private struct Setup {
        let backend: PhysicalDeviceBackend
        let deviceCtl: ConnectionSwitchTests.FakeDeviceCtl
        let consent: DeviceControlConsent
        let opener: FakeHIDOpener
        let phone = DeviceID(Fixture.phoneID)
    }

    private func setup(
        consents: Bool = true, team: String? = nil, opener: FakeHIDOpener = FakeHIDOpener(),
        locator: RemoteHIDLocator = RemoteHIDLocator(readConnections: { "" }), channel: FixtureChannel? = nil,
        driverStarted: @escaping @Sendable (DeviceID, PhysicalBackendOptions.DriverBackend) -> Void = { _, _ in }
    ) async throws -> Setup {
        let folder = FileManager.default.temporaryDirectory.appending(path: "LiveInputTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        let consent = DeviceControlConsent(
            storage: DeviceControlFile(url: folder.appending(path: "DeviceControl.json")), setupHint: "run tether control on",
            runnerHint: "it needs Tether's test runner; run tether control on with a team"
        )
        consent.teamID = team
        let fake = ConnectionSwitchTests.FakeDeviceCtl(transport: "wired", features: Self.features, tunnelAddress: "fd00::1")
        let backend = PhysicalDeviceBackend(
            options: PhysicalBackendOptions(
                driverPolicy: .consented(consent), // A project that is not there, so a runner build fails at once instead of
                // running xcodebuild.
                driverConfiguration: { consent.configuration(projectURL: Self.missingProject, environment: [:]) },
                pollInterval: .seconds(3600), mirror: .screenshots, driverStarted: driverStarted
            ),
            deviceCtl: DeviceCtl(runner: fake.runner),
            remoteHIDOpener: { _, _ in try opener.open() },
            hidLocator: locator,
            connectAX: { endpoint in
                #expect(endpoint == RemoteHIDEndpoint(address: "fd00::1", port: 52000))
                return try #require(channel)
            }
        )
        let phone = DeviceID(Fixture.phoneID)
        _ = try await backend.devices()
        if consents {
            let udid = try #require(await backend.hardwareUDID(for: phone))
            consent.grant(udid: udid, deviceID: phone)
        }
        return Setup(backend: backend, deviceCtl: fake, consent: consent, opener: opener)
    }

    private func session(_ setup: Setup) async throws -> PhysicalDeviceSession {
        try #require(try await setup.backend.openSession(for: setup.phone) as? PhysicalDeviceSession)
    }

    @Test func consentAloneGivesLiveTouchKeysAndButtons() async throws {
        let setup = try await setup()
        let session = try await session(setup)
        #expect(session.capabilities.isSuperset(of: [.display, .touch, .multiTouch, .keyboard, .hardwareButtons]))
        #expect(!session.capabilities.contains(.uiTree))
        #expect(session.driver == nil)
        #expect(await session.diagnostics().input?.contains("CoreDevice HID") == true)
        // Nothing is opened until the first input.
        #expect(setup.opener.attempts == 0)
        await session.invalidate()
    }

    @Test func theStartOfLiveInputIsToldOnceItOpened() async throws {
        let told = Mutex<[String]>([])
        let setup = try await setup(driverStarted: { device, backend in
            told.withLock { $0.append("\(device.rawValue) \(backend.rawValue)") }
        })
        let session = try await session(setup)
        #expect(told.withLock { $0.isEmpty })
        try await session.sendLiveTouches([TouchPoint(finger: 0, phase: .began, location: CGPoint(x: 10, y: 10))])
        #expect(told.withLock { $0 } == ["\(Fixture.phoneID) hid"])
        await session.invalidate()
    }

    @Test func withoutConsentTheDeviceOnlyMirrors() async throws {
        let channel = FixtureChannel(try AXFixture.stream())
        let setup = try await setup(consents: false, locator: AXFixture.locator(), channel: channel)
        let session = try await session(setup)
        #expect(session.remoteHID == nil)
        #expect(!session.supportsLockScreenKeypad)
        #expect(!session.capabilities.contains(.touch))
        #expect(!session.capabilities.contains(.uiTree))
        await #expect(throws: DeviceError.self) { try await session.uiTree() }
        #expect(channel.sent.isEmpty)
        await #expect(throws: DeviceError.self) {
            try await session.sendLiveTouches([TouchPoint(finger: 0, phase: .began, location: CGPoint(x: 10, y: 10))])
        }
        #expect(setup.opener.attempts == 0)
        await session.invalidate()
    }

    @Test func controlWithoutATeamReadsTheTreeOnlyOnDemand() async throws {
        let channel = FixtureChannel(try AXFixture.stream())
        let setup = try await setup(locator: AXFixture.locator(), channel: channel)
        let registry = DeviceRegistry(backends: [setup.backend])
        let device = try #require(await registry.refresh().first)
        #expect(try await DeviceControlSetup.setUp(device, in: registry) == .live(installsRunner: false))
        let session = try #require(await registry.openedSession(for: device.id) as? PhysicalDeviceSession)
        #expect(session.driver == nil && session.hasLiveAccessibility && session.capabilities.contains(.uiTree))
        #expect(await session.diagnostics().input?.contains("CoreDevice accessibility") == true)
        #expect(channel.sent.isEmpty)
        let root = try await session.uiTree()
        #expect(root.frame.size == session.displayInfo.pointSize)
        #expect(root.children.first?.identifier == "save")
        #expect(setup.opener.latest?.sent.isEmpty == true)
        setup.consent.revoke(udid: nil, deviceID: device.id)
        await #expect(throws: DeviceError.self) { try await session.uiTree() }
        #expect(channel.sent.count == 4)
        await registry.closeSession(for: device.id)
        await #expect(throws: CancellationError.self) { try await session.uiTree() }
    }

    @Test func aForeignOrEncryptedServiceDoesNotOfferATree() async throws {
        for locator in [AXFixture.locator(udid: "another-device"), AXFixture.locator(encrypted: true)] {
            let setup = try await setup(locator: locator)
            let session = try await session(setup)
            #expect(session.hasLiveInput && !session.hasLiveAccessibility && !session.capabilities.contains(.uiTree))
            await #expect(throws: DeviceError.self) { try await session.uiTree() }
            await session.invalidate()
        }
    }

    @Test func unavailableAccessibilityFallsBackToAnApprovedRunner() async throws {
        let channel = FixtureChannel(Data(repeating: 0, count: 32))
        let setup = try await setup(team: "ABCDE12345", locator: AXFixture.locator(), channel: channel)
        let session = try await session(setup)
        #expect(session.driver != nil && session.hasLiveAccessibility)
        await expectDriverWasAsked { _ = try await session.uiTree() }
        #expect(channel.isClosed)
        await session.invalidate()
    }

    /// The runner's start may wait for the passcode on the screen that is watched.
    @Test func followingTheScreenNeverStartsTheRunner() async throws {
        let broken = FixtureChannel(Data(repeating: 0, count: 32))
        let setup = try await setup(team: "ABCDE12345", locator: AXFixture.locator(), channel: broken)
        let session = try await session(setup)
        do {
            _ = try await session.watchedTree()
            Issue.record("There was nothing to read.")
        } catch DeviceError.unsupported {
            Issue.record("A watcher would give up on the device.")
        } catch {}
        #expect(await session.runnerState() == .startsOnFirstUse)
        await session.invalidate()
    }

    @Test func startingRunnersAreToldAsTheyChange() async throws {
        let setup = try await setup()
        var starting = setup.backend.startingRunners().makeAsyncIterator()
        #expect(await starting.next() == [])
        setup.backend.runnerStarts.set(setup.phone, isStarting: true)
        #expect(await starting.next() == [setup.phone])
        // One that comes later learns what holds now.
        var late = setup.backend.startingRunners().makeAsyncIterator()
        #expect(await late.next() == [setup.phone])
        setup.backend.runnerStarts.set(setup.phone, isStarting: false)
        #expect(await starting.next() == [])
    }

    @Test func aReadableTreeDoesNotStartAnAvailableRunner() async throws {
        let channel = FixtureChannel(try AXFixture.stream())
        let setup = try await setup(team: "ABCDE12345", locator: AXFixture.locator(), channel: channel)
        let session = try await session(setup)
        #expect(session.driver != nil)
        #expect(try await session.uiTree().children.first?.label == "Save")
        #expect(await session.runnerState() == .startsOnFirstUse)
        #expect(setup.opener.attempts == 0)
        await session.invalidate()
    }

    @Test func lockScreenInputUsesLiveKeysOnlyWhileTheDeviceStillNeedsAPasscode() async throws {
        let setup = try await setup()
        setup.deviceCtl.awake.withLock { $0 = true }
        let session = try await session(setup)
        #expect(session.supportsLockScreenKeypad)
        await #expect(throws: DeviceError.self) { try await session.sendLockScreenInput([.digit(2)], by: "app") }
        #expect(setup.opener.attempts == 0)
        var states = session.screenStateUpdates().makeAsyncIterator()
        try #require(await states.next() == .locked)
        try await session.sendLockScreenInput([.showKeypad], by: "app")
        try await session.sendLockScreenInput([.digit(2), .delete], by: "app")
        try await session.sendLockScreenInput([.submit], by: "app")
        let channel = try #require(setup.opener.latest)
        #expect(channel.sent == [
            .button(page: 0x0C, usage: 0x40, down: true), .button(page: 0x0C, usage: 0x40, down: false),
            .key(usage: 0x1F, down: true), .key(usage: 0x1F, down: false),
            .key(usage: 0x2A, down: true), .key(usage: 0x2A, down: false),
            .key(usage: 0x28, down: true), .key(usage: 0x28, down: false),
        ])
        await #expect(throws: DeviceError.self) { try await session.sendLockScreenInput([.digit(2), .digit(10)], by: "app") }
        #expect(try await !session.confirmsUnlock())
        setup.deviceCtl.passcodeRequired.withLock { $0 = false }
        #expect(try await session.confirmsUnlock())
        await #expect(throws: DeviceError.self) { try await session.sendLockScreenInput([.digit(3)], by: "app") }
        #expect(channel.sent.count == 8)
        await session.invalidate()
    }

    private func keys(_ usages: [UInt64]) -> [FakeHIDChannel.Sent] {
        usages.flatMap { [.key(usage: $0, down: true), .key(usage: $0, down: false)] }
    }

    /// What comes before a passcode of four or six digits: digits left in the field would make it wrong.
    private var emptied: [FakeHIDChannel.Sent] { keys(Array(repeating: 0x2A, count: 6)) }

    /// The same where the device may have a longer passcode: taps on the mirror can leave more then.
    private var emptiedOfMore: [FakeHIDChannel.Sent] { keys(Array(repeating: 0x2A, count: 20)) }

    @Test func aPasscodeIsTypedInOnePieceAfterOneLockReading() async throws {
        let setup = try await setup()
        setup.deviceCtl.awake.withLock { $0 = true }
        let session = try await session(setup)
        var states = session.screenStateUpdates().makeAsyncIterator()
        try #require(await states.next() == .locked)
        // As over Wi-Fi: a reading takes longer than the whole code. From the first key on it takes far
        // longer than the slowest Mac needs for all of them, so a key that waited for one would show.
        let deviceCtl = setup.deviceCtl
        deviceCtl.lockDelay.withLock { $0 = .seconds(1) }
        let firstKey = Mutex<ContinuousClock.Instant?>(nil)
        try await session.enterPasscode(try #require(Passcode("012345")), onFirstKey: {
            deviceCtl.lockDelay.withLock { $0 = .seconds(60) }
            firstKey.withLock { $0 = .now }
        })
        let began = try #require(firstKey.withLock { $0 })
        #expect(ContinuousClock.now - began < .seconds(60))
        let channel = try #require(setup.opener.latest)
        #expect(channel.sent == emptied + keys([0x27, 0x1E, 0x1F, 0x20, 0x21, 0x22]))
        for (earlier, later) in zip(channel.times, channel.times.dropFirst()) {
            #expect(later - earlier >= .milliseconds(50))
        }
        await #expect(throws: DeviceError.self) { try await session.enterPasscode(try #require(Passcode("12ä4"))) }
        #expect(channel.sent.count == 24)
        await session.invalidate()
    }

    /// Only four and six digits are taken by themselves; everything else waits for Return.
    @Test func aLongPasscodeAndOneWithLettersEndWithReturn() async throws {
        let setup = try await setup()
        setup.deviceCtl.awake.withLock { $0 = true }
        let session = try await session(setup)
        var states = session.screenStateUpdates().makeAsyncIterator()
        try #require(await states.next() == .locked)
        try await session.enterPasscode(try #require(Passcode("01234567")))
        let channel = try #require(setup.opener.latest)
        let long = emptiedOfMore + keys([0x27, 0x1E, 0x1F, 0x20, 0x21, 0x22, 0x23, 0x24, 0x28])
        #expect(channel.sent == long)
        try await session.enterPasscode(try #require(Passcode("aB1!")))
        let shift: UInt64 = 0xE1
        func shifted(_ usage: UInt64) -> [FakeHIDChannel.Sent] {
            [.key(usage: shift, down: true)] + keys([usage]) + [.key(usage: shift, down: false)]
        }
        #expect(channel.sent == long + emptiedOfMore + keys([0x04]) + shifted(0x05) + keys([0x1E]) + shifted(0x1E) + keys([0x28]))
        await session.invalidate()
    }

    @Test func aKeypadThatOpensRemovesAllThatWasTypedBefore() async throws {
        let setup = try await setup()
        setup.deviceCtl.awake.withLock { $0 = true }
        let session = try await session(setup)
        var states = session.screenStateUpdates().makeAsyncIterator()
        try #require(await states.next() == .locked)
        try await session.sendLockScreenInput(Array(repeating: .digit(1), count: 25) + [.delete], by: "app")
        let before = try #require(setup.opener.latest).sent
        try await session.sendLockScreenInput([.clear], by: "app")
        try await session.sendLockScreenInput([.clear], by: "app")
        #expect(setup.opener.latest?.sent == before + keys(Array(repeating: 0x2A, count: 24)) + emptiedOfMore)
        await session.invalidate()
    }

    @Test func aPasscodeIsNeverCutShortOnceItsFirstKeyIsOut() async throws {
        let setup = try await setup()
        setup.deviceCtl.awake.withLock { $0 = true }
        let session = try await session(setup)
        var states = session.screenStateUpdates().makeAsyncIterator()
        try #require(await states.next() == .locked)
        let code = try #require(Passcode("012345"))
        // Called off before the first key: nothing is typed.
        setup.deviceCtl.lockDelay.withLock { $0 = .milliseconds(300) }
        let early = Task { try await session.enterPasscode(code) }
        try await Task.sleep(for: .milliseconds(50))
        early.cancel()
        await #expect(throws: CancellationError.self) { try await early.value }
        setup.deviceCtl.lockDelay.withLock { $0 = .zero }
        // Called off after it, as when the keypad closes: the rest follows.
        let late = Task { try await session.enterPasscode(code) }
        while setup.opener.latest?.sent.isEmpty ?? true { try await Task.sleep(for: .milliseconds(5)) }
        late.cancel()
        try await late.value
        #expect(setup.opener.latest?.sent == emptied + keys([0x27, 0x1E, 0x1F, 0x20, 0x21, 0x22]))
        await session.invalidate()
    }

    @Test func digitsWaitForTheKeypadHomeBringsUp() async throws {
        let setup = try await setup()
        setup.deviceCtl.awake.withLock { $0 = true }
        let session = try await session(setup)
        var states = session.screenStateUpdates().makeAsyncIterator()
        try #require(await states.next() == .locked)
        try await session.enterPasscode(try #require(Passcode("0123")), showingKeypad: true)
        let channel = try #require(setup.opener.latest)
        #expect(channel.sent == [.button(page: 0x0C, usage: 0x40, down: true), .button(page: 0x0C, usage: 0x40, down: false)]
                + emptied + keys([0x27, 0x1E, 0x1F, 0x20]))
        #expect(channel.times[2] - channel.times[1] >= .milliseconds(1400))
        await session.invalidate()
    }

    @Test func aFailedLockReadingIsTriedAgainAroundAPasscode() async throws {
        let setup = try await setup()
        setup.deviceCtl.awake.withLock { $0 = true }
        let session = try await session(setup)
        var states = session.screenStateUpdates().makeAsyncIterator()
        try #require(await states.next() == .locked)
        setup.deviceCtl.failingLockQueries.withLock { $0 = 1 }
        try await session.enterPasscode(try #require(Passcode("0123")))
        #expect(setup.opener.latest?.sent == emptied + keys([0x27, 0x1E, 0x1F, 0x20]))
        setup.deviceCtl.passcodeRequired.withLock { $0 = false }
        setup.deviceCtl.failingLockQueries.withLock { $0 = 1 }
        #expect(try await session.confirmsUnlock())
        // A device that never answers has not confirmed anything.
        setup.deviceCtl.lockUnavailable.withLock { $0 = true }
        await #expect(throws: DeviceError.self) { _ = try await session.confirmsUnlock() }
        await session.invalidate()
    }

    // MARK: Unlocking for a browser, an agent or the command line

    private func unlocker(_ setup: Setup, touchID: Bool = false) async -> (PasscodeUnlock, MirrorPasscode, DeviceRegistry) {
        setup.deviceCtl.awake.withLock { $0 = true }
        let registry = DeviceRegistry(backends: [setup.backend])
        await registry.refresh()
        // A profile no host uses: the Keychain never holds an item for it.
        let store = MirrorPasscode(standaloneProfile: "tests-only-000000000000", plain: InMemoryPasscodeStore())
        return (PasscodeUnlock(registry: registry, store: store, isTouchIDAvailable: { touchID }, watchTime: .seconds(30)), store, registry)
    }

    /// Unlocks the phone once `count` keys and buttons have been sent to it.
    private func unlocks(_ setup: Setup, after count: Int) -> Task<Void, any Error> {
        Task {
            while (setup.opener.latest?.sent.count ?? 0) < count { try await Task.sleep(for: .milliseconds(5)) }
            setup.deviceCtl.setLocked(false)
        }
    }

    private var keypadOpens: [FakeHIDChannel.Sent] {
        [.button(page: 0x0C, usage: 0x40, down: true), .button(page: 0x0C, usage: 0x40, down: false)] + emptied
    }

    @Test func aTypedPasscodeIsSavedOnlyAfterItUnlockedAndThenUnlocksByItself() async throws {
        let setup = try await setup()
        let (unlock, store, registry) = await unlocker(setup)
        var status = await unlock.unlockStatus(of: setup.phone, fresh: true)
        #expect(status == DeviceUnlockStatus(canUnlock: true, isLocked: true, saved: .none))
        #expect(await unlock.useSavedPasscode(on: setup.phone, for: "Agent", allowingWithoutTouchID: { true }) == .failed("No passcode is saved for this device."))
        #expect(setup.opener.attempts == 0)

        // The device stays locked: the code is not kept.
        let code = try #require(Passcode("0123"))
        #expect(await unlock.enterPasscode(code, on: setup.phone, remembering: .withoutTouchID) == .stillLocked)
        #expect(await store.status(setup.phone) == .missing)
        let sent = keypadOpens + keys([0x27, 0x1E, 0x1F, 0x20])
        #expect(setup.opener.latest?.sent == sent)

        var unlocked = unlocks(setup, after: sent.count * 2)
        #expect(await unlock.enterPasscode(code, on: setup.phone, remembering: .withoutTouchID) == .unlocked)
        try await unlocked.value
        status = await unlock.unlockStatus(of: setup.phone, fresh: true)
        #expect(status.isLocked == false && status.saved == .withoutTouchID)
        // Nothing is typed into an unlocked device.
        #expect(await unlock.useSavedPasscode(on: setup.phone, for: "Agent", allowingWithoutTouchID: { true }) == .unlocked)
        #expect(await unlock.enterPasscode(code, on: setup.phone, remembering: .no) == .failed("The device isn’t locked, so nothing was sent."))
        #expect(setup.opener.latest?.sent.count == sent.count * 2)

        setup.deviceCtl.setLocked(true)
        unlocked = unlocks(setup, after: sent.count * 3)
        #expect(await unlock.useSavedPasscode(on: setup.phone, for: "Agent", allowingWithoutTouchID: { true }) == .unlocked)
        try await unlocked.value
        #expect(setup.opener.latest?.sent == sent + sent + sent)
        await registry.closeSession(for: setup.phone)
    }

    @Test func aPromptForThePasscodeOfAnUnlockedDeviceIsAnswered() async throws {
        let setup = try await setup()
        let (unlock, store, registry) = await unlocker(setup)
        setup.deviceCtl.setLocked(false)
        let code = try #require(Passcode("0123"))
        let result = Mutex(PasscodeEntryResult.rejected)
        let answers = Mutex(0)
        await unlock.setPrompts(PasscodePrompts(isShown: { _ in true }, answer: { _, _ in
            answers.withLock { $0 += 1 }
            return result.withLock { $0 }
        }))
        let status = await unlock.unlockStatus(of: setup.phone, fresh: true)
        #expect(status.isLocked == false && status.asksForPasscode)

        // A wrong one, and one whose prompt somebody may have closed, are not kept.
        guard case .failed = await unlock.enterPasscode(code, on: setup.phone, remembering: .withoutTouchID) else {
            Issue.record("The device still asks.")
            return
        }
        result.withLock { $0 = .dismissed }
        #expect(await unlock.enterPasscode(code, on: setup.phone, remembering: .withoutTouchID) == .unlockedNotSaved)
        #expect(await store.status(setup.phone) == .missing)

        result.withLock { $0 = .accepted }
        #expect(await unlock.enterPasscode(code, on: setup.phone, remembering: .withoutTouchID) == .unlocked)
        #expect(await store.status(setup.phone) == .savedWithoutTouchID)
        #expect(await unlock.useSavedPasscode(on: setup.phone, for: "Agent", allowingWithoutTouchID: { true }) == .unlocked)
        #expect(answers.withLock { $0 } == 4)

        // The saved one is wrong by now: it is sent once.
        result.withLock { $0 = .rejected }
        for _ in 0..<2 {
            guard case .failed = await unlock.useSavedPasscode(on: setup.phone, for: "Agent", allowingWithoutTouchID: { true }) else {
                Issue.record("The device still asks.")
                return
            }
        }
        #expect(answers.withLock { $0 } == 5)
        // Nothing went to the lock screen.
        #expect(setup.opener.attempts == 0)
        await registry.closeSession(for: setup.phone)
    }

    @Test func aSavedPasscodeThatDoesNotUnlockIsSentOnce() async throws {
        let setup = try await setup()
        let (unlock, store, registry) = await unlocker(setup)
        try await store.save(try #require(Passcode("0123")), for: setup.phone, name: "Test iPhone", requiringTouchID: false)
        #expect(await unlock.useSavedPasscode(on: setup.phone, for: nil, allowingWithoutTouchID: { true }) == .stillLocked)
        let sent = setup.opener.latest?.sent.count
        guard case .failed = await unlock.useSavedPasscode(on: setup.phone, for: nil, allowingWithoutTouchID: { true }) else {
            Issue.record("The wrong passcode was sent again.")
            return
        }
        #expect(setup.opener.latest?.sent.count == sent)
        // Forgetting it, then saving another, starts afresh.
        try await unlock.forgetPasscode(of: setup.phone)
        #expect(await store.status(setup.phone) == .missing)
        try await store.save(try #require(Passcode("0124")), for: setup.phone, name: "Test iPhone", requiringTouchID: false)
        #expect(await unlock.useSavedPasscode(on: setup.phone, for: nil, allowingWithoutTouchID: { true }) == .stillLocked)
        await registry.closeSession(for: setup.phone)
    }

    @Test func aSavedPasscodeNobodySawWorkIsNotSentAgain() async throws {
        let setup = try await setup()
        let (unlock, store, registry) = await unlocker(setup)
        func use(allowed: Bool = true) async -> DeviceUnlockOutcome {
            await unlock.useSavedPasscode(on: setup.phone, for: "Agent", allowingWithoutTouchID: { allowed })
        }
        var sent: Int { setup.opener.latest?.sent.count ?? 0 }
        let code = try #require(Passcode("0123"))
        let whole = keypadOpens.count + 8
        try await store.save(code, for: setup.phone, name: "Test iPhone", requiringTouchID: false)

        // Nobody agreed to a passcode that needs no fingerprint: nothing is sent, and nothing is held against it.
        guard case .failed = await use(allowed: false) else { Issue.record("Used without permission."); return }
        #expect(sent == 0)

        // The caller leaves once the code is on its way. The device's answer still counts.
        let leaving = Task { await use() }
        while sent == 0 { try await Task.sleep(for: .milliseconds(5)) }
        leaving.cancel()
        #expect(await leaving.value == .stillLocked)
        #expect(sent == whole)
        guard case .failed = await use() else { Issue.record("Sent again after the caller left."); return }
        #expect(sent == whole)

        // The device stops answering after the last key: unknown is not a yes either.
        try await store.save(code, for: setup.phone, name: "Test iPhone", requiringTouchID: false)
        let unanswered = Task { await use() }
        while sent == whole { try await Task.sleep(for: .milliseconds(5)) }
        setup.deviceCtl.lockUnavailable.withLock { $0 = true }
        guard case .failed = await unanswered.value else { Issue.record("Called an unanswered try a success."); return }
        setup.deviceCtl.lockUnavailable.withLock { $0 = false }
        #expect(sent == whole * 2)
        guard case .failed = await use() else { Issue.record("Sent again without an answer."); return }
        #expect(sent == whole * 2)

        // Seen to work, as when the person at the Mac used it in the app: it may be used again.
        await store.trust(setup.phone)
        #expect(await use() == .stillLocked)
        #expect(sent == whole * 3)
        await registry.closeSession(for: setup.phone)
    }

    @Test func automationTypesOnlyIntoAnEmptiedField() async throws {
        let setup = try await setup()
        setup.deviceCtl.awake.withLock { $0 = true }
        let session = try await session(setup)
        let typed = Mutex(0)
        func type() async throws {
            try await session.typingAloneOnLockScreen(deletingFirst: 8) { typed.withLock { $0 += 1 } }
        }
        // Nobody follows the lock state: no mirror, no browser, no keypad.
        try await type()
        let deletes = keys(Array(repeating: 0x2A, count: 8))
        #expect(setup.opener.latest?.sent == deletes)
        #expect(typed.withLock { $0 } == 1)
        // The device does not say whether it is locked: something may be left in the field.
        setup.deviceCtl.lockUnavailable.withLock { $0 = true }
        await #expect(throws: (any Error).self) { try await type() }
        #expect(typed.withLock { $0 } == 1)
        setup.deviceCtl.lockUnavailable.withLock { $0 = false }
        // An unlocked device: an app's own passcode prompt gets no keys.
        setup.deviceCtl.setLocked(false)
        try await type()
        #expect(setup.opener.latest?.sent == deletes)
        #expect(typed.withLock { $0 } == 2)
        await session.invalidate()
    }

    @Test func twoPasscodesForOneDeviceNeverMix() async throws {
        let setup = try await setup()
        setup.deviceCtl.awake.withLock { $0 = true }
        let session = try await session(setup)
        var states = session.screenStateUpdates().makeAsyncIterator()
        try #require(await states.next() == .locked)
        let first = Task { try await session.enterPasscode(try #require(Passcode("0123"))) }
        while setup.opener.latest?.sent.isEmpty ?? true { try await Task.sleep(for: .milliseconds(5)) }
        let second = Task { try await session.enterPasscode(try #require(Passcode("4567"))) }
        try await Task.sleep(for: .milliseconds(20))
        // One that gave up while it waited sends nothing.
        let third = Task { try await session.enterPasscode(try #require(Passcode("8901"))) }
        third.cancel()
        // Automation types by touch, and waits for its turn as well.
        let alone = Task { [opener = setup.opener] in
            let sent = Mutex(0)
            try await session.typingAloneOnLockScreen(deletingFirst: 6) { sent.withLock { $0 = opener.latest?.sent.count ?? 0 } }
            return sent.withLock { $0 }
        }
        try await first.value
        try await second.value
        await #expect(throws: CancellationError.self) { try await third.value }
        let both = emptied + keys([0x27, 0x1E, 0x1F, 0x20]) + emptied + keys([0x21, 0x22, 0x23, 0x24])
        // It types into an empty field, too.
        #expect(try await alone.value == both.count + emptied.count)
        #expect(setup.opener.latest?.sent == both + emptied)
        await session.invalidate()
    }

    @Test func twoKeypadsForOneDeviceNeverMixTheirDigits() async throws {
        let setup = try await setup()
        setup.deviceCtl.awake.withLock { $0 = true }
        let session = try await session(setup)
        var states = session.screenStateUpdates().makeAsyncIterator()
        try #require(await states.next() == .locked)
        var sent: Int { setup.opener.latest?.sent.count ?? 0 }
        func press(_ inputs: [PhysicalDeviceSession.LockScreenInput], by typist: String) async throws {
            try await session.sendLockScreenInput(inputs, by: typist)
        }
        func isRefused(_ inputs: [PhysicalDeviceSession.LockScreenInput], by typist: String) async -> Bool {
            let before = sent
            do {
                try await press(inputs, by: typist)
                return false
            } catch {
                return (error as? DeviceUnlockError)?.isBusy == true && sent == before
            }
        }
        // An open keypad with nothing typed holds nobody back.
        try await press([.clear], by: "app")
        try await press([.clear], by: "page")
        try await press([.digit(1)], by: "app")
        // Now neither a key nor opening the other keypad gets through.
        #expect(await isRefused([.digit(2)], by: "page"))
        #expect(await isRefused([.clear], by: "page"))
        try await press([.digit(2)], by: "app")

        // Once the first person has paused, the other may begin anew, and the first one's digits are gone.
        session.setLockScreenTypistPause(.zero)
        #expect(await isRefused([.digit(2)], by: "page"))
        try await press([.clear], by: "page")
        try await press([.digit(3)], by: "page")
        #expect(await isRefused([.digit(4)], by: "app"))
        session.setLockScreenTypistPause(.seconds(60))

        // A whole code empties the field: whoever was typing begins again, at once.
        try await session.enterPasscode(try #require(Passcode("0123")))
        #expect(await isRefused([.digit(4)], by: "page"))
        try await press([.clear], by: "page")
        try await press([.digit(4)], by: "page")
        // Unless it is that keypad's own.
        try await session.enterPasscode(try #require(Passcode("0123")), by: "page")
        try await press([.digit(5)], by: "page")
        #expect(await isRefused([.digit(5)], by: "app"))
        await session.invalidate()
    }

    /// The owner turns off the use of saved passcodes while a request waits for the device.
    @Test func consentTakenBackWhileARequestWaitsCounts() async throws {
        let setup = try await setup()
        let (unlock, store, registry) = await unlocker(setup)
        try await store.save(try #require(Passcode("0123")), for: setup.phone, name: "Test iPhone", requiringTouchID: false)
        let isAllowed = Mutex(true)
        setup.deviceCtl.lockDelay.withLock { $0 = .milliseconds(500) }
        let waiting = Task {
            await unlock.useSavedPasscode(on: setup.phone, for: "Page", allowingWithoutTouchID: { isAllowed.withLock { $0 } })
        }
        try await Task.sleep(for: .milliseconds(100))
        isAllowed.withLock { $0 = false }
        guard case .failed = await waiting.value else { Issue.record("Used after the consent was taken back."); return }
        #expect(setup.opener.latest?.sent.isEmpty ?? true)
        await registry.closeSession(for: setup.phone)
    }

    @Test func keysFromAPageGoOutInOrderAndOneRequestRunsAtATime() async throws {
        let setup = try await setup()
        let (unlock, _, registry) = await unlocker(setup)
        let opened: [FakeHIDChannel.Sent] = [.button(page: 0x0C, usage: 0x40, down: true), .button(page: 0x0C, usage: 0x40, down: false)]
            + emptiedOfMore
        try await unlock.openKeypad(on: setup.phone, by: "page")
        #expect(setup.opener.latest?.sent == opened)
        try await unlock.pressKeys([.digit(1), .digit(2), .delete], on: setup.phone, by: "page")
        try await unlock.pressKeys([.submit], on: setup.phone, by: "page")
        #expect(setup.opener.latest?.sent == opened + keys([0x1E, 0x1F, 0x2A, 0x28]))
        #expect(await unlock.unlockStatus(of: setup.phone, fresh: false).isLocked == true)

        setup.deviceCtl.lockDelay.withLock { $0 = .milliseconds(400) }
        let first = Task { try await unlock.pressKeys([.digit(3)], on: setup.phone, by: "page") }
        try await Task.sleep(for: .milliseconds(100))
        await #expect(throws: DeviceUnlockError.self) { try await unlock.pressKeys([.digit(4)], on: setup.phone, by: "page") }
        try await first.value
        #expect(setup.opener.latest?.sent.last == .key(usage: 0x20, down: false))

        // An unlocked device has no keypad: opening it succeeds, sends nothing and says so.
        setup.deviceCtl.lockDelay.withLock { $0 = .zero }
        setup.deviceCtl.setLocked(false)
        let sent = setup.opener.latest?.sent.count
        try await unlock.openKeypad(on: setup.phone, by: "page")
        #expect(setup.opener.latest?.sent.count == sent)
        #expect(await unlock.unlockStatus(of: setup.phone, fresh: false).isLocked == false)
        await registry.closeSession(for: setup.phone)
    }

    @Test func whatCannotUnlockSaysSoAndSendsNothing() async throws {
        let setup = try await setup()
        let (unlock, _, registry) = await unlocker(setup)
        let code = try #require(Passcode("012345"))
        for refused in [
            await unlock.enterPasscode(try #require(Passcode(String(repeating: "0123", count: 33))), on: setup.phone, remembering: .no),
            await unlock.enterPasscode(try #require(Passcode("12ä4")), on: setup.phone, remembering: .no),
            // No Touch ID on this Mac: nothing is sent and then not saved.
            await unlock.enterPasscode(code, on: setup.phone, remembering: .touchID),
            await unlock.enterPasscode(code, on: DeviceID("other"), remembering: .no),
        ] {
            guard case .failed(let message) = refused else {
                Issue.record("\(refused)")
                continue
            }
            #expect(!message.contains("0123") && !message.contains("12ä4"))
        }
        #expect(await !unlock.unlockStatus(of: DeviceID("other"), fresh: true).canUnlock)
        let forgetful = PasscodeUnlock(registry: registry, store: nil)
        #expect(await forgetful.unlockStatus(of: setup.phone, fresh: true).saved == .unavailable)
        guard case .failed = await forgetful.enterPasscode(code, on: setup.phone, remembering: .withoutTouchID) else {
            Issue.record("A build that keeps no passcodes took one to keep.")
            return
        }
        #expect(setup.opener.attempts == 0)
        await registry.closeSession(for: setup.phone)
    }

    @Test func aPersonsTouchReachesTheDeviceWhileTheFingerIsDown() async throws {
        let setup = try await setup()
        let session = try await session(setup)
        let size = session.displayInfo.pointSize
        let middle = CGPoint(x: size.width / 2, y: size.height / 2)
        try await session.sendLiveTouches([TouchPoint(finger: 0, phase: .began, location: middle)])
        let channel = try #require(setup.opener.latest)
        #expect(channel.frames == [.frame(first: CGPoint(x: 0.5, y: 0.5), second: nil, event: 0, edge: 0)])
        #expect(session.currentTouchRoute == .hid)
        try await session.sendLiveTouches([TouchPoint(finger: 0, phase: .ended, location: middle)])
        #expect(channel.frames.count == 2)
        #expect(session.currentTouchRoute == nil)

        try await session.tap(at: middle)
        #expect(channel.frames.count == 4)
        #expect(await session.diagnostics().input == "Live · CoreDevice HID; No test runner: add a team for the UI tree")
        await session.invalidate()
        #expect(channel.isInvalidated)
    }

    @Test func buttonsAndTypingGoOverHIDWithoutTheDriver() async throws {
        let setup = try await setup()
        let session = try await session(setup)
        try await session.pressButton(.lock)
        try await session.pressButton(.appSwitcher)
        try await session.typeText("Hi")
        let channel = try #require(setup.opener.latest)
        let shift = UInt64(KeyModifiers.shift.keys[0].rawValue)
        #expect(channel.sent == [
            .button(page: 0x0C, usage: 0x30, down: true), .button(page: 0x0C, usage: 0x30, down: false),
            .button(page: 0x0C, usage: 0x40, down: true), .button(page: 0x0C, usage: 0x40, down: false),
            .button(page: 0x0C, usage: 0x40, down: true), .button(page: 0x0C, usage: 0x40, down: false),
            .key(usage: shift, down: true), .key(usage: 0x0B, down: true), .key(usage: 0x0B, down: false), .key(usage: shift, down: false),
            .key(usage: 0x0C, down: true), .key(usage: 0x0C, down: false),
        ])
        await #expect(throws: DeviceError.self) { try await session.typeText("é") }
        await session.invalidate()
    }

    @Test func aKeystrokeCanBeSentStraightToTheService() async throws {
        let setup = try await setup(team: "ABCDE12345")
        let session = try await session(setup)
        // The live key command goes to the service whatever the device lists.
        try await session.pressOverLiveInput(Keystroke(key: .escape, modifiers: .command))
        let channel = try #require(setup.opener.latest)
        let command = UInt64(HIDKey.leftCommand.rawValue)
        #expect(channel.sent == [
            .key(usage: command, down: true), .key(usage: 0x29, down: true), .key(usage: 0x29, down: false), .key(usage: command, down: false),
        ])
        await session.invalidate()
    }

    @Test func keysGoOverHIDAlsoWithTheDriver() async throws {
        let setup = try await setup(team: "ABCDE12345")
        let session = try await session(setup)
        #expect(session.driver != nil)
        let command = UInt64(HIDKey.leftCommand.rawValue)
        let shift = UInt64(HIDKey.leftShift.rawValue)
        // ⌘A from the window: the modifier is held down on its own, which XCUITest cannot do.
        try await session.sendKey(.leftCommand, phase: .down)
        try await session.sendKey(HIDKey(0x04), phase: .down)
        try await session.sendKey(HIDKey(0x04), phase: .up)
        try await session.sendKey(.leftCommand, phase: .up)
        try await session.press(Keystroke(key: .escape))
        try await session.typeText("Hi")
        let channel = try #require(setup.opener.latest)
        #expect(channel.sent == [
            .key(usage: command, down: true), .key(usage: 0x04, down: true), .key(usage: 0x04, down: false), .key(usage: command, down: false),
            .key(usage: 0x29, down: true), .key(usage: 0x29, down: false),
            .key(usage: shift, down: true), .key(usage: 0x0B, down: true), .key(usage: 0x0B, down: false), .key(usage: shift, down: false),
            .key(usage: 0x0C, down: true), .key(usage: 0x0C, down: false),
        ])
        await session.invalidate()
    }

    /// The driver cannot run in these tests: its project is missing, so reaching it fails with
    /// that, which shows the input went to it.
    private func expectDriverWasAsked(_ body: () async throws -> Void) async {
        do {
            try await body()
            Issue.record("the driver was not asked")
        } catch {
            #expect(error.localizedDescription.contains("driver project is missing"), "\(error.localizedDescription)")
        }
    }

    @Test func aKeyGoesToTheDriverWhenTheServiceFails() async throws {
        let setup = try await setup(team: "ABCDE12345")
        let session = try await session(setup)
        try await session.press(Keystroke(key: .escape))
        let channel = try #require(setup.opener.latest)
        channel.breakConnection()
        await expectDriverWasAsked { try await session.press(Keystroke(key: HIDKey(0x04), modifiers: .command)) }
        #expect(channel.sent == [.key(usage: 0x29, down: true), .key(usage: 0x29, down: false)])
        await session.invalidate()
    }

    @Test func keysGoToTheDriverWhenTheServiceDoesNotOpen() async throws {
        let setup = try await setup(team: "ABCDE12345", opener: FakeHIDOpener(fails: true))
        let session = try await session(setup)
        await expectDriverWasAsked { try await session.sendKey(HIDKey(0x04), phase: .down) }
        // A modifier alone waits for its key on the driver's route instead of failing.
        try await session.sendKey(.leftCommand, phase: .down)
        try await session.sendKey(.leftCommand, phase: .up)
        await expectDriverWasAsked { try await session.typeText("hi") }
        #expect(setup.opener.attempts == 1)
        await session.invalidate()
    }

    @Test func textOutsideTheUSLayoutGoesToTheDriver() async throws {
        let setup = try await setup(team: "ABCDE12345")
        let session = try await session(setup)
        await expectDriverWasAsked { try await session.typeText("café") }
        #expect(setup.opener.attempts == 0)
        await session.invalidate()
    }

    @Test func withoutTheDriverAFailedConnectionIsReported() async throws {
        let setup = try await setup(opener: FakeHIDOpener(fails: true))
        let session = try await session(setup)
        let touch = TouchPoint(finger: 0, phase: .began, location: CGPoint(x: 10, y: 10))
        await #expect(throws: DeviceError.self) { try await session.sendLiveTouches([touch]) }
        // Within the retry interval it says so without trying again.
        do {
            try await session.sendLiveTouches([touch])
            Issue.record("a touch went nowhere")
        } catch {
            #expect(error.localizedDescription.contains("unavailable for now"))
        }
        #expect(setup.opener.attempts == 1)
        #expect(await session.diagnostics().input?.hasPrefix("CoreDevice HID unavailable") == true)
        await session.invalidate()
    }

    @Test func withTheDriverAFailedConnectionFallsBackToIt() async throws {
        let setup = try await setup(team: "ABCDE12345", opener: FakeHIDOpener(fails: true))
        let session = try await session(setup)
        #expect(session.driver != nil)
        #expect(session.capabilities.contains(.uiTree))
        // The gesture starts on the driver's route (which plays it once it ends; it never ends
        // here, so nothing is built or started).
        try await session.sendLiveTouches([TouchPoint(finger: 0, phase: .began, location: CGPoint(x: 10, y: 10))])
        #expect(session.currentTouchRoute == .driver)
        #expect(setup.opener.attempts == 1)
        let input = await session.diagnostics().input ?? ""
        #expect(input.contains("CoreDevice HID unavailable") && input.contains("input driver"))
        await session.invalidate()
    }

    @Test func settingUpConnectsAndInstallsNothing() async throws {
        let setup = try await setup()
        let registry = DeviceRegistry(backends: [setup.backend])
        _ = await registry.refresh()
        let device = try #require(try await setup.backend.devices().first)
        let stages = Mutex<[DeviceControlStage]>([])
        let route = try await DeviceControlSetup.setUp(device, in: registry, progress: { stage in stages.withLock { $0.append(stage) } })
        #expect(route == .live(installsRunner: false))
        #expect(stages.withLock { $0 } == [.connecting])
        #expect(setup.opener.attempts == 1)
        #expect(await DeviceControlSetup.runnerState(of: device, in: registry) == .notSetUp)
        await registry.closeSession(for: device.id)
        #expect(await DeviceControlSetup.runnerState(of: device, in: registry) == nil)
    }

    @Test func withoutATeamTheRunnersToolsFailAtOnceNamingTheOptionalStep() async throws {
        let setup = try await setup()
        let session = try await session(setup)
        let reads: [@Sendable () async throws -> Void] = [
            { _ = try await session.uiTree() }, { _ = try await session.foregroundApp() }, { try await session.typeText("é") },
        ]
        for read in reads {
            do {
                try await read()
                Issue.record("read without the runner")
            } catch {
                #expect(error.localizedDescription.contains("run tether control on with a team"))
            }
        }
        #expect(setup.opener.attempts <= 1)
        #expect(await session.runnerState() == .notSetUp)
        #expect(await session.diagnostics().input?.contains("No test runner") == true)
        await session.invalidate()
    }

    @Test func withATeamSettingUpInstallsTheRunnerInTheBackground() async throws {
        let setup = try await setup(team: "ABCDE12345")
        let registry = DeviceRegistry(backends: [setup.backend])
        _ = await registry.refresh()
        let device = try #require(try await setup.backend.devices().first)
        let route = try await DeviceControlSetup.setUp(device, in: registry)
        #expect(route == .live(installsRunner: true))
        // The build fails here (no project); the failure is kept for the sheet and the Input row
        // while live input carries on.
        var state: DeviceControlRunnerState?
        for _ in 0..<200 {
            state = await DeviceControlSetup.runnerState(of: device, in: registry)
            if case .failed = state { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        guard case .failed(let message) = state else {
            Issue.record("expected the runner to fail, got \(String(describing: state))")
            return
        }
        #expect(message.contains("driver project is missing"))
        let session = try #require(await registry.openedSession(for: device.id) as? PhysicalDeviceSession)
        let input = await session.diagnostics().input ?? ""
        #expect(input.contains("CoreDevice HID") && input.contains("driver project is missing"))
        try await session.tap(at: CGPoint(x: 10, y: 10))
        await registry.closeSession(for: device.id)
    }

    @Test func settingUpWithoutTheServiceOrATeamFails() async throws {
        let setup = try await setup(opener: FakeHIDOpener(fails: true))
        let registry = DeviceRegistry(backends: [setup.backend])
        _ = await registry.refresh()
        let device = try #require(try await setup.backend.devices().first)
        do {
            try await DeviceControlSetup.setUp(device, in: registry)
            Issue.record("set up without a way to send input")
        } catch {
            #expect(error.localizedDescription.contains("did not answer"))
        }
        await registry.closeSession(for: device.id)
    }
}
