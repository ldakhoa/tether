import Foundation
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
import TetherHost
import TetherHubLink
import TetherRemoteHost
@testable import Tether

private final class FakeFleetLink: FleetLink {
    let statuses = Broadcaster<HubLinkStatus>(delivery: .everyValue, replaysLatest: true, initial: .waitingForPage)
    let notices = Broadcaster<HubLinkEvent>(delivery: .everyValue, replaysLatest: false)
    let starts = Mutex(0)
    let stops = Mutex(0)
    /// What was called while Tether quit, in order.
    let quit = Mutex<[String]>([])
    let agents = Mutex(false)
    let extras = Mutex<HubLink.HoldExtras>([])

    func setAllowsAgents(_ allowed: Bool, extras: HubLink.HoldExtras) {
        agents.withLock { $0 = allowed }
        self.extras.withLock { $0 = extras }
    }

    func statusUpdates() -> AsyncStream<HubLinkStatus> { statuses.stream() }
    func events() -> AsyncStream<HubLinkEvent> { notices.stream() }

    func start() {
        starts.withLock { $0 += 1 }
        statuses.send(.connecting)
    }

    func stop() async {
        agents.withLock { $0 = false }
        stops.withLock { $0 += 1 }
        statuses.send(.stopped)
    }

    func leave() async {
        quit.withLock { $0.append("leave") }
        await stop()
    }

    func keepEvents() async { quit.withLock { $0.append("keep") } }
    func keepStops(of devices: [String]) async { quit.withLock { $0 += devices } }
}

private final class FakeFleetStore: RemoteSecureStore {
    let memory = MemorySecureStore()
    let locked = Mutex(false)
    let reads = Mutex(0)

    private func checkAccess() throws {
        if locked.withLock({ $0 }) { throw RemoteRefusal("Private store details") }
    }

    func data(for account: String) throws -> Data? {
        reads.withLock { $0 += 1 }
        try checkAccess()
        return try memory.data(for: account)
    }

    func set(_ data: Data, for account: String) throws {
        try checkAccess()
        try memory.set(data, for: account)
    }

    func remove(_ account: String) throws {
        try checkAccess()
        try memory.remove(account)
    }
}

@MainActor
struct FleetModelTests {
    private let token = "thub_host_" + String(repeating: "a", count: 43)
    private let address = "https://fleet.example.com"

    @MainActor
    private struct Fixture {
        let host = FleetHost()
        let direct = FakeRemoteControl()
        let shared: FakeRemoteControl
        let link = FakeFleetLink()
        let sessions = DeviceSessions { _ in }
        let fleet: FleetModel
        let remote: RemoteModel

        init(
            store: FakeFleetStore = FakeFleetStore(), defaults: UserDefaults? = nil, enabled: Bool = true,
            startError: String? = nil, usb: FleetUSBDevices? = nil,
            exchange: @escaping @Sendable (FleetJoinLink) async throws -> String = { _ in throw RemoteRefusal("No hub.") }
        ) {
            shared = FakeRemoteControl(startError: startError)
            let connection = FleetConnection(service: shared, link: link, sessions: sessions, usb: usb)
            let hosting = FleetHosting(host: host, exchange: exchange) { _ in connection }
            fleet = FleetModel(hosting: hosting, secrets: store, preferences: defaults)
            remote = RemoteModel(service: direct, store: defaults, enabled: enabled, fleet: fleet)
        }
    }

    private func eventually(_ condition: () -> Bool) async -> Bool {
        for _ in 0..<200 {
            if condition() { return true }
            try? await Task.sleep(for: .milliseconds(10))
        }
        return condition()
    }

    @Test func validatesOriginsAndOnlyAcceptsHostTokens() throws {
        let enrollment = try FleetEnrollment(address: " HTTPS://Fleet.Example.com:443/ ", token: "\n\(token)\n")
        #expect(enrollment.origin == address)
        #expect(!String(reflecting: enrollment).contains(token))
        #expect(try FleetEnrollment(address: "http://127.0.0.1:48640", token: token).origin == "http://127.0.0.1:48640")
        for invalid in ["http://fleet.example.com", "https://user@fleet.example.com", address + "/path", address + "?token=" + token, address + "#invite"] {
            #expect(throws: HubLinkError.self) { try FleetEnrollment(address: invalid, token: token) }
        }
        for invalid in ["", "invite", "thub_host_short", token + "a", String(token.dropLast()) + "+", token + "\nother"] {
            #expect(throws: RemoteRefusal.self) { try FleetEnrollment(address: address, token: invalid) }
        }
        #expect(SecretStorage.adHocBuild.fleetStore() is MemorySecureStore)
        #expect(SecretStorage.memory.fleetStore() is MemorySecureStore)
    }

    @Test func readsAJoinLinkAndTheCommandAroundIt() throws {
        let link = address + "/join-mac#a-secret_1"
        for text in [link, " \(link)\n", "'\(link)'", "tether join '\(link)'", "tether-fleet join \"\(link)\""] {
            #expect(try FleetJoinLink(text).origin == address)
        }
        #expect(!String(reflecting: try FleetJoinLink(link)).contains("a-secret_1"))
        for text in ["", token, address, address + "/join-mac", address + "/join-mac#", address + "/join#a-secret_1", link + "?x=1", link + " extra"] {
            #expect(throws: RemoteRefusal.self) { try FleetJoinLink(text) }
        }
        // The secret must not cross the network in the clear, nor go to an address with a user in it.
        for text in ["http://fleet.example.com/join-mac#a", "https://user@fleet.example.com/join-mac#a", address + "/x/join-mac#a"] {
            #expect(throws: HubLinkError.self) { try FleetJoinLink(text) }
        }
    }

    @Test func readsTheHubsAnswerToALink() throws {
        let joined = #"{"host": {"id": "mac", "name": "Test Mac"}, "token": "\#(token)"}"#
        #expect(try FleetJoinLink.token(status: 200, answer: Data(joined.utf8)) == token)
        for (status, answer, told) in [
            (200, "{}", "Update Tether"), (404, "", "host token"), (502, "<html>", "502"),
            (403, #"{"error": "This link\u001b does not work any more."}"#, "does not work any more"),
        ] {
            let refusal = #expect(throws: RemoteRefusal.self) {
                try FleetJoinLink.token(status: status, answer: Data(answer.utf8))
            }
            let said = refusal?.localizedDescription ?? ""
            #expect(said.contains(told))
            #expect(!said.contains("\u{1b}"))
        }
    }

    @Test func joinsWithALinkAndSharesOnlyWhatWasChosen() async throws {
        let store = FakeFleetStore()
        let used = Mutex<[String]>([])
        let token = token
        let fixture = Fixture(store: store) { link in
            used.withLock { $0.append(link.origin) }
            return token
        }
        let link = address + "/join-mac#a-secret_1"
        #expect(await !fixture.remote.joinFleet(link: "not a link", devices: nil))
        // A store that takes no token is found before the link is used up.
        store.locked.withLock { $0 = true }
        #expect(await !fixture.remote.joinFleet(link: link, devices: nil))
        #expect(fixture.fleet.failure?.contains("was not used") == true)
        #expect(used.withLock { $0 }.isEmpty)
        store.locked.withLock { $0 = false }

        #expect(await fixture.remote.joinFleet(link: link, devices: [.init("FAKE-IPHONE")]))
        #expect(used.withLock { $0 } == [address])
        #expect(await eventually { fixture.link.starts.withLock { $0 } == 1 })
        #expect(fixture.fleet.origin == address)
        #expect(fixture.fleet.devices == [.init("FAKE-IPHONE")])
        let saved = try #require(try store.memory.codable(FleetEnrollment.self, for: FleetModel.account)).validated()
        #expect(saved.offer == DeviceOffer(chosen: [.init("FAKE-IPHONE")]))
        #expect(await !fixture.remote.joinFleet(link: link, devices: nil), "It has joined already")
        #expect(used.withLock { $0 }.count == 1)
    }

    @Test func aChangedChoiceReconnectsAndLeavingForgetsIt() async throws {
        let store = FakeFleetStore()
        let fixture = Fixture(store: store)
        #expect(fixture.remote.joinFleet(address: address, token: token))
        #expect(fixture.fleet.devices == nil)
        #expect(await eventually { fixture.link.starts.withLock { $0 } == 1 })
        #expect(fixture.remote.setFleetDevices(nil))
        #expect(fixture.link.stops.withLock { $0 } == 0, "Nothing changed")
        store.locked.withLock { $0 = true }
        #expect(!fixture.remote.setFleetDevices([]))
        #expect(fixture.fleet.devices == nil)
        store.locked.withLock { $0 = false }
        #expect(fixture.remote.setFleetDevices([.init("FAKE-IPAD")]))
        #expect(await eventually { fixture.link.starts.withLock { $0 } == 2 })
        #expect(fixture.link.stops.withLock { $0 } == 1)
        #expect(fixture.fleet.isEnabled && !fixture.fleet.allowsAgents)
        // While fleet access is paused, a change is kept for the next time.
        fixture.remote.setFleetEnabled(false)
        #expect(fixture.remote.setFleetDevices([]))
        #expect(!fixture.fleet.isEnabled)
        #expect(fixture.fleet.devices == [])
        fixture.remote.leaveFleet()
        #expect(fixture.fleet.devices == nil)
    }

    @Test func anEnrollmentFromBeforeTheChoiceSharesEverything() throws {
        let old = try JSONDecoder().decode(FleetEnrollment.self, from: Data(#"{"origin": "\#(address)", "token": "\#(token)"}"#.utf8))
        #expect(try old.validated().devices == nil)
        #expect(old.offer.includes(FakeBackend.sampleDevices()[0]))
    }

    @Test func theListTellsTwinsApartAndLeavesRealDevicesOut() {
        let devices = FakeBackend.sampleDevices()
        let phone = devices[0]
        let twin = DeviceDescriptor(
            id: "TWIN-0002", name: phone.name, kind: .simulator, platform: phone.platform, osVersion: phone.osVersion,
            modelName: phone.modelName, state: .shutdown, backendID: phone.backendID)
        let rows = FleetDevicePicker.Row.rows(devices)
        #expect(rows.map(\.id) == devices.filter { $0.kind != .physical }.map(\.id.rawValue))
        #expect(!rows.contains { $0.detail.contains("…") })
        #expect(FleetDevicePicker.Row.rows(devices + [twin]).filter { $0.name == phone.name }.allSatisfy { $0.detail.contains("…") })
        let emulator = DeviceDescriptor(
            id: "Test_Emulator", name: "Test Emulator", kind: .emulator, platform: .android, osVersion: "16",
            modelName: "Test Emulator", state: .shutdown, backendID: phone.backendID)
        #expect(FleetDevicePicker.Row.rows([emulator]).map(\.detail) == ["Android 16"])
        #expect(FleetDeviceChoice(nil).devices == nil)
        #expect(FleetDeviceChoice([]).devices == [])
        #expect(FleetDevicePicker.Row.rows([emulator])[0].choice == nil, "Nothing tells it from a later one")

        // A chosen device that was deleted counts no more.
        let choice = FleetDeviceChoice([.init(phone.id), .init("DELETED")])
        #expect(choice.summary(of: devices) == "1 simulator or emulator")
        #expect(choice.summary(of: []) == "No simulators or emulators")
    }

    @Test func requiresPersistentRemoteConsentAndNeverStartsOnAgentRequest() async throws {
        let store = FakeFleetStore()
        let fixture = Fixture(store: store, enabled: false)
        fixture.remote.start()
        #expect(store.reads.withLock { $0 } == 0)
        #expect(!fixture.remote.joinFleet(address: address, token: token))
        _ = try await fixture.remote.startBrowserAccessForThisRun()
        #expect(fixture.remote.isOnForThisRun)
        #expect(!fixture.remote.joinFleet(address: address, token: token))
        #expect(fixture.link.starts.withLock { $0 } == 0)
        #expect(try store.memory.data(for: FleetModel.account) == nil)
    }

    @Test func fleetAgentAccessRequiresConsentAndEndsOnPause() async {
        let fixture = Fixture()
        fixture.remote.setAllowsFleetAgents(true)
        #expect(!fixture.fleet.allowsAgents)
        #expect(fixture.remote.joinFleet(address: address, token: token))
        #expect(await eventually { fixture.shared.status.isRunning })
        #expect(!fixture.link.agents.withLock { $0 })
        fixture.remote.setAllowsFleetAgents(true)
        #expect(fixture.link.agents.withLock { $0 })
        fixture.remote.setAllowsBrowserTools(false)
        #expect(!fixture.link.agents.withLock { $0 })
        fixture.remote.setAllowsFleetAgents(true)
        #expect(!fixture.fleet.allowsAgents)
        fixture.remote.setAllowsBrowserTools(true)
        #expect(!fixture.link.agents.withLock { $0 })
        fixture.remote.setAllowsFleetAgents(true)
        fixture.remote.setFleetEnabled(false)
        #expect(!fixture.fleet.allowsAgents)
        #expect(await eventually { fixture.direct.status.isRunning })
        fixture.remote.setFleetEnabled(true)
        #expect(await eventually { fixture.shared.status.isRunning })
        #expect(!fixture.link.agents.withLock { $0 })
        fixture.remote.leaveFleet()
        #expect(await eventually { fixture.direct.status.isRunning })
    }

    @Test func whatAHeldDeviceOffersIsAllowedOneByOneAndEndsWithAgentAccess() async {
        let fixture = Fixture()
        let fleet = fixture.fleet
        func offered() -> HubLink.HoldExtras { fixture.link.extras.withLock { $0 } }
        #expect(fixture.remote.joinFleet(address: address, token: token))
        #expect(await eventually { fixture.shared.status.isRunning })
        fleet.setHoldExtra(.ports, allowed: true)
        #expect(offered() == [])
        fixture.remote.setAllowsFleetAgents(true)
        #expect(offered() == [])
        fleet.setHoldExtra(.ports, allowed: true)
        #expect(offered() == .ports)
        fleet.setHoldExtra(.files, allowed: true)
        #expect(offered() == [.files, .ports])
        fleet.setHoldExtra(.screen, allowed: true)
        #expect(offered() == [.files, .ports, .screen])
        fleet.setHoldExtra(.ports, allowed: false)
        #expect(offered() == [.files, .screen])
        fixture.remote.setAllowsFleetAgents(false)
        #expect(offered() == [])
        fixture.remote.setAllowsFleetAgents(true)
        #expect(offered() == [])
        fleet.setHoldExtra(.files, allowed: true)
        fixture.remote.setFleetEnabled(false)
        #expect(fleet.holdExtras == [])
        #expect(await eventually { fixture.direct.status.isRunning })
    }

    @Test func offlinePermissionIsSeparateFromCaptureAndDoesNotSurviveAPause() async {
        let fixture = Fixture()
        let remote = fixture.remote
        remote.setAllowsSimulatorNetwork(true)
        #expect(!remote.allowsSimulatorNetwork && !fixture.direct.allowsSimulatorNetwork)
        #expect(remote.joinFleet(address: address, token: token))
        #expect(await eventually { fixture.shared.status.isRunning })
        #expect(!fixture.shared.allowsSimulatorNetwork)
        remote.setAllowsBrowserNetworkCapture(false)
        remote.setAllowsSimulatorNetwork(true)
        #expect(fixture.shared.allowsSimulatorNetwork && !fixture.direct.allowsSimulatorNetwork)
        #expect(!remote.allowsBrowserNetworkCapture)
        remote.setAllowsBrowserTools(false)
        #expect(!fixture.shared.allowsSimulatorNetwork)
        remote.setAllowsSimulatorNetwork(true)
        remote.setAllowsBrowserTools(true)
        #expect(!remote.allowsSimulatorNetwork)
        remote.setAllowsSimulatorNetwork(true)
        remote.setFleetEnabled(false)
        #expect(!fixture.shared.allowsSimulatorNetwork && !remote.allowsSimulatorNetwork)
        #expect(await eventually { fixture.direct.status.isRunning })
        remote.setFleetEnabled(true)
        #expect(await eventually { fixture.shared.status.isRunning })
        #expect(!fixture.shared.allowsSimulatorNetwork)
        remote.setAllowsSimulatorNetwork(true)
        remote.leaveFleet()
        #expect(!fixture.shared.allowsSimulatorNetwork && !remote.allowsSimulatorNetwork)
        #expect(await eventually { fixture.direct.status.isRunning })
    }

    @Test func usesRemotePolicyAndShowsSafeLinkAndPairingStatus() async {
        let fixture = Fixture()
        fixture.remote.setAllowsBrowserTools(false)
        fixture.remote.setAllowsBrowserNetworkCapture(false)
        fixture.remote.start()
        #expect(await eventually { fixture.direct.status.isRunning })
        #expect(fixture.remote.joinFleet(address: address, token: token))
        #expect(await eventually { fixture.fleet.status == "Connecting…" })
        #expect(fixture.direct.status == .stopped)
        #expect(fixture.shared.status.isRunning)
        #expect(!fixture.shared.allowsBrowserNetwork)
        #expect(!fixture.shared.allowsTailscale)
        #expect(!fixture.shared.allowsBrowserTools)
        #expect(!fixture.shared.allowsBrowserNetworkCapture)
        #expect(!fixture.shared.allowsDeviceSound)
        fixture.link.statuses.send(.connected(hostID: "mac", hostName: "Studio Mac"))
        #expect(await eventually { fixture.fleet.status == "Connected as Studio Mac" })
        fixture.link.notices.send(.pairingStarted(requester: "Test Member"))
        #expect(await eventually { fixture.fleet.pairingNotice?.contains("Test Member") == true })
        fixture.link.statuses.send(.refused(reason: "Denied \(token)", retryIn: .seconds(120)))
        #expect(await eventually { fixture.fleet.status.contains("120 seconds") })
        #expect(!fixture.fleet.status.contains(token))
        fixture.remote.setFleetEnabled(false)
        #expect(await eventually { fixture.direct.status.isRunning })
        #expect(fixture.link.stops.withLock { $0 } == 1)
        #expect(fixture.fleet.origin == address)
        #expect(fixture.fleet.pairingNotice == nil)
        #expect(fixture.shared.status == .stopped)
        #expect(!fixture.direct.allowsBrowserTools)
        fixture.link.statuses.send(.connected(hostID: "late", hostName: "Late"))
        await Task.yield()
        #expect(fixture.fleet.status == "Off")
        fixture.remote.setFleetEnabled(true)
        #expect(await eventually { fixture.link.starts.withLock { $0 } == 2 })
        fixture.remote.leaveFleet()
        #expect(await eventually { fixture.direct.status.isRunning })
        #expect(fixture.fleet.origin == nil)
    }

    @Test func aFailedHostNeverStartsTheLinkOrHoldsDevices() async {
        let fixture = Fixture(startError: "port in use")
        #expect(fixture.remote.joinFleet(address: address, token: token))
        #expect(await eventually { fixture.fleet.health == .failed })
        #expect(fixture.remote.failure?.contains("port in use") == true)
        #expect(fixture.link.starts.withLock { $0 } == 0)
        #expect(fixture.link.stops.withLock { $0 } == 1)
        #expect(fixture.direct.status == .stopped)
        #expect(await fixture.host.agentCall(deviceID: "phone") == nil)
        #expect(await fixture.sessions.states().isEmpty)
        fixture.remote.setFleetEnabled(false)
        #expect(await eventually { fixture.direct.status.isRunning })
    }

    @Test func missingOrLockedCredentialsNeverConnectOnLaunch() async throws {
        let suite = "FleetTests-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.set(true, forKey: Preferences.remoteFleetEnabled)
        let store = FakeFleetStore()
        store.locked.withLock { $0 = true }
        let locked = Fixture(store: store, defaults: defaults)
        locked.remote.start()
        #expect(await eventually { locked.fleet.needsRemoval })
        #expect(locked.fleet.failure?.contains("Keychain") == true)
        #expect(locked.link.starts.withLock { $0 } == 0)
        #expect(!locked.direct.status.isRunning)
        store.locked.withLock { $0 = false }
        let missing = Fixture(store: store, defaults: defaults)
        missing.remote.start()
        #expect(await eventually { missing.fleet.failure?.contains("missing") == true })
        #expect(!missing.fleet.isEnabled)
        #expect(missing.link.starts.withLock { $0 } == 0)
        #expect(missing.remote.joinFleet(address: address, token: token))
        #expect(await eventually { missing.shared.status.isRunning })
        missing.remote.leaveFleet()
        #expect(await eventually { missing.direct.status.isRunning })
    }

    @Test func leavingImmediatelyDoesNotStartAQueuedJoin() async throws {
        let store = FakeFleetStore()
        let fixture = Fixture(store: store)
        #expect(fixture.remote.joinFleet(address: address, token: token))
        fixture.remote.leaveFleet()
        #expect(await eventually { fixture.direct.status.isRunning })
        #expect(fixture.link.starts.withLock { $0 } == 0)
        #expect(fixture.fleet.failure == nil)
        #expect(try store.memory.data(for: FleetModel.account) == nil)
    }

    @Test func restoresFromSecureStorageButNotAfterLeaving() async throws {
        let suite = "FleetTests-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = FakeFleetStore()
        let first = Fixture(store: store, defaults: defaults)
        #expect(first.remote.joinFleet(address: address, token: token))
        #expect(await eventually { first.shared.status.isRunning })
        #expect(defaults.persistentDomain(forName: suite)?.keys.sorted() == [Preferences.remoteFleetEnabled])
        #expect(defaults.bool(forKey: Preferences.remoteFleetEnabled))
        #expect(try store.memory.data(for: FleetModel.account) != nil)
        await first.host.stop(quitting: true)
        let next = Fixture(store: store, defaults: defaults)
        next.remote.start()
        #expect(await eventually { next.shared.status.isRunning })
        #expect(next.fleet.origin == address)
        next.remote.setEnabled(false)
        #expect(await eventually { next.shared.status == .stopped })
        #expect(!next.fleet.isEnabled)
        #expect(!defaults.bool(forKey: Preferences.remoteFleetEnabled))
        next.remote.leaveFleet()
        #expect(next.fleet.origin == nil)
        #expect(try store.memory.data(for: FleetModel.account) == nil)
        let last = Fixture(store: store, defaults: defaults)
        last.remote.start()
        #expect(!last.fleet.isEnabled)
    }

    @Test func storeErrorsNeverConnectOrPreventDisconnect() async throws {
        let store = FakeFleetStore()
        let fixture = Fixture(store: store)
        store.locked.withLock { $0 = true }
        #expect(!fixture.remote.joinFleet(address: address, token: token))
        #expect(fixture.fleet.failure?.contains("Keychain") == true)
        #expect(!fixture.fleet.isEnabled)
        #expect(fixture.link.starts.withLock { $0 } == 0)
        store.locked.withLock { $0 = false }
        #expect(fixture.remote.joinFleet(address: address, token: token))
        #expect(await eventually { fixture.shared.status.isRunning })
        store.locked.withLock { $0 = true }
        fixture.remote.leaveFleet()
        #expect(await eventually { fixture.direct.status.isRunning })
        #expect(!fixture.fleet.isEnabled)
        #expect(fixture.fleet.needsRemoval)
        #expect(fixture.fleet.failure?.contains("could not be removed") == true)
        store.locked.withLock { $0 = false }
        fixture.remote.leaveFleet()
        #expect(fixture.fleet.failure == nil)
        #expect(try store.memory.data(for: FleetModel.account) == nil)
    }

    @Test func activeAgentsHonorMemberHoldsAndAdmission() async throws {
        let fixture = Fixture()
        let sessions = fixture.sessions
        let member = UUID()
        await sessions.update(devices: [SessionDevice(id: "phone", name: "Test Phone", isRunning: true, isReal: false)])
        await sessions.connect(member, person: .member(id: "test", name: "Test Member"), listener: SessionListener())
        await sessions.show(member, devices: ["phone"])
        #expect(await fixture.host.agentCall(deviceID: "phone") == nil)
        #expect(fixture.remote.joinFleet(address: address, token: token))
        #expect(await eventually { fixture.shared.status.isRunning })
        #expect(await fixture.host.agentCall(deviceID: "phone") != nil)
        await sessions.endSessions(ofMembersNotIn: [])
        #expect(await fixture.host.agentCall(deviceID: "phone") == nil)
        #expect(await fixture.host.release(deviceID: "phone"))
        await sessions.update(devices: [SessionDevice(id: "off", name: "Test Tablet", isRunning: false, isReal: false)])
        await sessions.setFleetAgentDevices(0)
        #expect(await fixture.host.agentCall(deviceID: "off") == nil)
        guard case .refused = await fixture.host.beginStart(deviceID: "off") else {
            Issue.record("The fleet’s agent cap must apply to starts")
            return
        }
        await fixture.host.stop(quitting: true)
        #expect(await sessions.states().isEmpty)
    }

    @Test func fleetToolsRefuseRealDevicesNamesAndUnknownIDs() async throws {
        let registry = DeviceRegistry(backends: [FakeBackend()])
        await registry.refresh()
        try await AgentToolRunner.checkFleetDevice("FAKE-IPHONE", in: registry)
        for id in ["FAKE-PHONE", "Fake Phone", "Fake iPhone", "fake-iphone", "unknown", ""] {
            await #expect(throws: RemoteToolRefusal.self) { try await AgentToolRunner.checkFleetDevice(id, in: registry) }
        }
    }

    @Test func usbConsentRequiresALiveFleetAndNeverSurvivesReconnectOrPause() async throws {
        var phone = FakeBackend.sampleDevices()[2]
        phone.state = .booted
        phone.unavailabilityReason = nil
        phone.connection = .usb
        let registry = DeviceRegistry(backends: [FakeBackend(devices: [phone])])
        await registry.refresh()
        let usb = FleetUSBDevices(registry: registry)
        await registry.observeLifecycle(usb)
        let fixture = Fixture(usb: usb)
        let fleet = fixture.fleet
        let first = try #require(usb.choices.first)
        #expect(!fleet.shareUSB(first))
        #expect(fixture.remote.joinFleet(address: address, token: token))
        #expect(await eventually { fleet.usbDevices == [first] })
        #expect(!fleet.shareUSB(first))
        fixture.link.statuses.send(.connected(hostID: "mac", hostName: "Test Mac"))
        #expect(await eventually { fleet.health == .ok })
        fixture.remote.setAllowsFleetAgents(true)
        #expect(fleet.allowsAgents)
        #expect(!fleet.shareUSB(try #require(fleet.usbDevices.first)))
        fixture.remote.setAllowsFleetAgents(false)
        #expect(!fleet.shareUSB(first))
        #expect(fleet.shareUSB(try #require(fleet.usbDevices.first)))
        #expect(fleet.sharesUSB)
        fixture.remote.setAllowsFleetAgents(true)
        #expect(!fleet.allowsAgents)
        let shared = try #require(fleet.usbDevices.first)
        fleet.stopSharingUSB(shared)
        #expect(!fleet.sharesUSB)
        let pending = try #require(fleet.usbDevices.first)
        #expect(fleet.shareUSB(pending))
        fixture.link.statuses.send(.disconnected(reason: "Offline", retryIn: .seconds(2)))
        #expect(await eventually { fleet.health == .failed && !fleet.sharesUSB })
        #expect(await usb.devices().isEmpty)
        fixture.link.statuses.send(.connected(hostID: "mac", hostName: "Test Mac"))
        #expect(await eventually { fleet.health == .ok })
        #expect(!fleet.shareUSB(pending))
        #expect(fleet.shareUSB(try #require(fleet.usbDevices.first)))
        fixture.remote.setFleetEnabled(false)
        #expect(!fleet.sharesUSB)
        #expect(await usb.devices().isEmpty)
        #expect(await eventually { fixture.direct.status.isRunning })
        fixture.remote.setFleetEnabled(true)
        #expect(await eventually { fixture.shared.status.isRunning })
        fixture.link.statuses.send(.connected(hostID: "mac", hostName: "Test Mac"))
        #expect(await eventually { fleet.health == .ok && fleet.usbDevices.count == 1 })
        #expect(!fleet.sharesUSB)
        #expect(fleet.shareUSB(try #require(fleet.usbDevices.first)))
        fixture.remote.leaveFleet()
        #expect(await usb.devices().isEmpty)
        #expect(await eventually { fixture.direct.status.isRunning })
    }

    @Test func localCallsOnlyPublishSharedIDsAndHonorPhysicalDeviceHolds() async throws {
        var devices = FakeBackend.sampleDevices()
        devices[2].state = .booted
        devices[2].unavailabilityReason = nil
        devices[2].connection = .usb
        let registry = DeviceRegistry(backends: [FakeBackend(devices: devices)])
        await registry.refresh()
        let usb = FleetUSBDevices(registry: registry)
        await registry.observeLifecycle(usb)
        let fixture = Fixture(usb: usb)
        #expect(fixture.remote.joinFleet(address: address, token: token))
        #expect(await eventually { fixture.shared.status.isRunning })
        let local = devices[2].id.rawValue
        #expect(await fixture.host.agentCall(deviceID: local) == nil)
        #expect(await fixture.host.agentCall(deviceID: "unknown") == nil)
        #expect(await fixture.sessions.states().isEmpty)
        #expect(usb.share(try #require(usb.choices.first)))
        let alias = try #require(usb.remoteID(for: local))
        #expect(await fixture.host.agentCall(deviceID: local) == nil)
        #expect(await fixture.sessions.states().map(\.deviceID) == [alias])
        #expect(await fixture.host.release(deviceID: local))
        let member = UUID()
        await fixture.sessions.connect(member, person: .member(id: "test", name: "Member"), listener: SessionListener())
        await fixture.sessions.show(member, devices: [alias])
        #expect(await fixture.host.agentCall(deviceID: local) != nil)
        await fixture.host.stop(quitting: true)
        #expect(await usb.devices().isEmpty)
        #expect(await fixture.sessions.states().isEmpty)
    }

    @Test(.timeLimit(.minutes(1)))
    func stoppingFleetAccessKeepsTheOriginalManagerUntilAgentWorkFinishes() async throws {
        let host = FleetHost()
        let original = DeviceSessions { _ in }
        let link = FakeFleetLink()
        try await host.activate(FleetConnection(service: FakeRemoteControl(), link: link, sessions: original))
        guard case .allowed(let reserve) = await host.claimWork(deviceID: "phone") else {
            Issue.record("The agents should hold the phone")
            return
        }
        let finish = try #require(await reserve())
        let stopped = Mutex(false)
        let retiring = Task { await host.stop() }
        try #require(await eventually { link.stops.withLock { $0 } == 1 })
        for _ in 0..<200 where await original.state(of: "phone") != nil {
            try await Task.sleep(for: .milliseconds(10))
        }
        try #require(await original.state(of: "phone") == nil)
        #expect(await reserve.renew() != nil)
        #expect(await reserve() == nil)
        let early = FleetConnection(service: FakeRemoteControl(), link: FakeFleetLink(), sessions: DeviceSessions { _ in })
        await #expect(throws: CancellationError.self) { try await host.activate(early) }
        #expect(!(await finish(.started(kind: "network") { stopped.withLock { $0 = true } })))
        await retiring.value
        #expect(stopped.withLock { $0 })
        let next = DeviceSessions { _ in }
        try await host.activate(FleetConnection(service: FakeRemoteControl(), link: FakeFleetLink(), sessions: next))
        #expect(await host.agentCall(deviceID: "phone") == nil)
        #expect(await reserve.renew() != nil)
        #expect(await reserve() == nil)
        #expect(await host.release(deviceID: "phone"))
        await host.stop()
    }

    @Test(.timeLimit(.minutes(1)))
    func quittingKeepsWhatTheFleetCannotHearAnyMore() async throws {
        let host = FleetHost()
        let (link, sessions) = (FakeFleetLink(), DeviceSessions { _ in })
        try await host.activate(FleetConnection(service: FakeRemoteControl(), link: link, sessions: sessions))
        await host.stop(quitting: true)
        await host.stoppedAtQuit(["phone"])
        #expect(link.quit.withLock { $0 } == ["leave", "keep", "phone"])
        #expect(link.stops.withLock { $0 } == 1)

        // A simulator the fleet did not have is not named to it.
        let registry = DeviceRegistry(backends: [FakeBackend(devices: FakeBackend.sampleDevices())])
        await registry.refresh()
        let usb = FleetUSBDevices(registry: registry, offer: DeviceOffer(chosen: [.init("FAKE-IPHONE")]))
        await registry.observeLifecycle(usb)
        let (chosen, some) = (FleetHost(), FakeFleetLink())
        try await chosen.activate(
            FleetConnection(service: FakeRemoteControl(), link: some, sessions: DeviceSessions { _ in }, usb: usb))
        await chosen.stop(quitting: true)
        await chosen.stoppedAtQuit(["FAKE-IPAD", "FAKE-IPHONE"])
        #expect(some.quit.withLock { $0 } == ["leave", "keep", "FAKE-IPHONE"])

        // Turning fleet access off is no quit: the link is told nothing more.
        let (other, next) = (FleetHost(), FakeFleetLink())
        try await other.activate(FleetConnection(service: FakeRemoteControl(), link: next, sessions: DeviceSessions { _ in }))
        await other.stop()
        await other.stoppedAtQuit(["phone"])
        #expect(next.quit.withLock { $0.isEmpty })
    }

    @Test(.timeLimit(.minutes(1)))
    func aReplacementUSBGrantWaitsForWorkOnTheOriginalAlias() async throws {
        var phone = FakeBackend.sampleDevices()[2]
        phone.state = .booted
        phone.unavailabilityReason = nil
        phone.connection = .usb
        let registry = DeviceRegistry(backends: [FakeBackend(devices: [phone])])
        await registry.refresh()
        let usb = FleetUSBDevices(registry: registry)
        await registry.observeLifecycle(usb)
        let host = FleetHost()
        let sessions = DeviceSessions(deviceScope: usb.scope) { _ in }
        usb.bind(to: registry, sessions: sessions)
        try await host.activate(FleetConnection(service: FakeRemoteControl(), link: FakeFleetLink(), sessions: sessions, usb: usb))
        let local = phone.id.rawValue
        guard case .allowed(let unshared) = await host.claimWork(deviceID: local) else {
            Issue.record("A local device outside the fleet should remain available")
            return
        }
        #expect(await unshared.renew() == nil)
        #expect(await sessions.states().isEmpty)
        let localFinish = try #require(await unshared())
        #expect(await localFinish(.started(kind: "buffer") { Issue.record("The phone was not shared") }))
        try #require(usb.share(try #require(usb.choices.first)))
        let alias = try #require(usb.remoteID(for: local))
        #expect(await unshared.renew() != nil)
        #expect(await unshared() == nil)
        guard case .allowed(let reserve) = await host.claimWork(deviceID: local) else {
            Issue.record("The agents should hold the shared alias")
            return
        }
        #expect(await reserve.renew() == nil)
        let finish = try #require(await reserve())
        usb.unshare(try #require(usb.choices.first))
        #expect(await reserve.renew() != nil)
        try #require(usb.share(try #require(usb.choices.first)))
        let replacement = try #require(usb.remoteID(for: local))
        #expect(replacement != alias)
        #expect(await reserve() == nil)
        #expect(await host.agentCall(deviceID: local) != nil)
        for _ in 0..<200 where await sessions.state(of: alias) != nil {
            try await Task.sleep(for: .milliseconds(10))
        }
        try #require(await sessions.state(of: alias) == nil)
        let stopped = Mutex(false)
        #expect(!(await finish(.started(kind: "buffer") { stopped.withLock { $0 = true } })))
        try #require(await eventually { !usb.isCleaning(local) })
        #expect(stopped.withLock { $0 })
        #expect(await host.agentCall(deviceID: local) == nil)
        #expect(await sessions.states().map(\.deviceID) == [replacement])
        #expect(await reserve.renew() != nil)
        #expect(await reserve() == nil)
        await host.stop()
    }

    /// A cleanup that failed on one device holds back that device and no other, before and after
    /// fleet access is turned on again, and the device comes back once a retry succeeds.
    @Test(.timeLimit(.minutes(1)))
    func aFailedCleanupHoldsBackOnlyItsOwnDevice() async throws {
        struct Refused: Error {}
        let host = FleetHost()
        let clock = ManualSessionClock()
        let original = DeviceSessions(clock: clock) { _ in }
        try await host.activate(FleetConnection(service: FakeRemoteControl(), link: FakeFleetLink(), sessions: original))
        guard case .allowed(let reserve) = await host.claimWork(deviceID: "phone") else {
            Issue.record("The agents should hold the phone")
            return
        }
        // The capture's cleanup fails its first two tries: when fleet access stops, and when it
        // is turned on again.
        let tries = Mutex(0)
        let finish = try #require(await reserve())
        #expect(await finish(.started(kind: "network") {
            let attempt = tries.withLock { $0 += 1; return $0 }
            if attempt <= 2 { throw Refused() }
        }))
        await host.stop()
        #expect(tries.withLock { $0 } == 1)
        #expect(await original.devicesWithUnfinishedCleanup == ["phone"])

        // With fleet access off, local calls on the phone are refused; other devices are free.
        guard case .allowed(let offPhone) = await host.claimWork(deviceID: "phone") else {
            Issue.record("A local call is admitted first and checked when it runs")
            return
        }
        #expect(await offPhone.renew() != nil)
        #expect(await offPhone() == nil)
        guard case .allowed(let offTablet) = await host.claimWork(deviceID: "tablet") else {
            Issue.record("Another device should be free")
            return
        }
        #expect(await offTablet.renew() == nil)
        let tabletFinish = try #require(await offTablet())
        #expect(await tabletFinish(.unchanged))

        // Turning fleet access on again works, and holds back only the phone.
        let next = DeviceSessions { _ in }
        try await host.activate(FleetConnection(service: FakeRemoteControl(), link: FakeFleetLink(), sessions: next))
        #expect(await next.fleetInventory().unavailable["phone"]?.contains("could not finish cleaning up") == true)
        #expect(await host.agentCall(deviceID: "phone") != nil)
        #expect(await host.agentCall(deviceID: "tablet") == nil)
        #expect(await host.release(deviceID: "tablet"))
        for _ in 0..<200 where tries.withLock({ $0 }) < 2 {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(tries.withLock { $0 } == 2, "Turning fleet access on again tries the cleanup again")

        // The next try succeeds, and the phone is free on the new connection.
        for _ in 0..<200 where await next.fleetInventory().unavailable["phone"] != nil {
            clock.advance(by: DeviceSessions.retryCeiling)
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(tries.withLock { $0 } == 3)
        #expect(await !original.hasUnfinishedCleanup)
        #expect(await next.fleetInventory().unavailable.isEmpty)
        #expect(await host.agentCall(deviceID: "phone") == nil)
        #expect(await host.release(deviceID: "phone"))
        await host.stop()
    }

    /// A USB device whose alias failed its cleanup stays unavailable until a retry succeeds, and
    /// is available again then, without restarting fleet access.
    @Test(.timeLimit(.minutes(1)))
    func aUSBDeviceIsAvailableAgainOnceAFailedCleanupSucceeds() async throws {
        struct Refused: Error {}
        var phone = FakeBackend.sampleDevices()[2]
        phone.state = .booted
        phone.unavailabilityReason = nil
        phone.connection = .usb
        let registry = DeviceRegistry(backends: [FakeBackend(devices: [phone])])
        await registry.refresh()
        let usb = FleetUSBDevices(registry: registry)
        await registry.observeLifecycle(usb)
        let host = FleetHost()
        let sessions = DeviceSessions(deviceScope: usb.scope) { _ in }
        usb.bind(to: registry, sessions: sessions)
        try await host.activate(FleetConnection(service: FakeRemoteControl(), link: FakeFleetLink(), sessions: sessions, usb: usb))
        let local = phone.id.rawValue
        try #require(usb.share(try #require(usb.choices.first)))
        guard case .allowed(let reserve) = await host.claimWork(deviceID: local) else {
            Issue.record("The agents should hold the shared alias")
            return
        }
        let tries = Mutex(0)
        let finish = try #require(await reserve())
        #expect(await finish(.started(kind: "network") {
            if tries.withLock({ $0 += 1; return $0 }) == 1 { throw Refused() }
        }))
        let alias = try #require(usb.remoteID(for: local))
        usb.unshare(try #require(usb.choices.first))
        for _ in 0..<200 where await sessions.fleetInventory().unavailable[alias]?.contains("could not finish") != true {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(tries.withLock { $0 } == 1)
        #expect(usb.isCleaning(local))
        try #require(usb.share(try #require(usb.choices.first)))
        #expect(await host.agentCall(deviceID: local) != nil)

        await sessions.retryFailedCleanups()
        #expect(await eventually { !usb.isCleaning(local) })
        #expect(tries.withLock { $0 } == 2)
        #expect(await host.agentCall(deviceID: local) == nil)
        await host.stop()
    }
}
