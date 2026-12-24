import Foundation
import Network
import Synchronization
import Testing
import TetherCore
import TetherCoreFFI
import TetherCoreTesting
@testable import TetherHubLink
import TetherRemoteHost

/// A remote control server with browser endpoints on a free loopback port and no built page, as
/// a Mac joined to a fleet hub runs it.
private func makeServer(
    registry: DeviceRegistry = DeviceRegistry(backends: [FakeBackend()]), sessions: DeviceSessions? = nil
) async throws -> RemoteControlServer {
    await registry.start()
    _ = await registry.refresh()
    let server = try RemoteControlServer(
        registry: registry, store: MemorySecureStore(), hostName: "Studio Mac", advertises: false,
        browserPort: NWEndpoint.Port(rawValue: 0), webAPIOnly: true, deviceSessions: sessions
    )
    try await server.start()
    return server
}

/// Waits for `updates` to yield a value `matches` accepts, and returns it.
private func next<T: Sendable>(
    _ updates: AsyncStream<T>, within limit: Duration = .seconds(10), where matches: @escaping @Sendable (T) -> Bool
) async throws -> T {
    try await withThrowingTaskGroup(of: T?.self) { group in
        group.addTask {
            for await value in updates where matches(value) { return value }
            return nil
        }
        group.addTask {
            try await Task.sleep(for: limit)
            return nil
        }
        defer { group.cancelAll() }
        guard let value = try await group.next() ?? nil else { throw HubLinkTestFailure("nothing matched in time") }
        return value
    }
}

/// A loopback port that was free a moment ago and that nothing listens on now.
private func closedLoopbackPort() -> UInt16? {
    let socket = Darwin.socket(AF_INET, SOCK_STREAM, 0)
    guard socket >= 0 else { return nil }
    defer { close(socket) }
    var address = sockaddr_in()
    address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
    address.sin_family = sa_family_t(AF_INET)
    address.sin_addr.s_addr = inet_addr("127.0.0.1")
    var length = socklen_t(MemoryLayout<sockaddr_in>.size)
    let bound = withUnsafeMutablePointer(to: &address) { pointer in
        pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) { address in
            bind(socket, address, length) == 0 && getsockname(socket, address, &length) == 0
        }
    }
    return bound ? UInt16(bigEndian: address.sin_port) : nil
}

private struct HubLinkTestFailure: Error, CustomStringConvertible {
    let description: String
    init(_ description: String) { self.description = description }
}

/// The member the desk tests open codes for.
private let testMember = FleetMember(id: "m_1", name: "Test team")

/// Asks `host` for a pairing code as the hub does, for the member with `id` or for nobody.
private func askForPairing(_ host: LinkHost, member id: String?) async -> Result<String, any Error> {
    do {
        guard let id else { return .success(try await host.startPairing(requester: "Test hub", member: nil)) }
        return .success(try await host.startPairing(requester: "Test hub", member: .some(.init(id: id, name: "Test team"))))
    } catch {
        return .failure(error)
    }
}

/// Asks `host` for a pairing it refuses, and returns the reason `link` reported for it.
private func refusal(_ link: HubLink, _ host: LinkHost, member id: String?) async throws -> String {
    let events = link.events()
    if case .success(let code) = await askForPairing(host, member: id) { throw HubLinkTestFailure("opened \(code)") }
    let event = try await next(events) { _ in true }
    guard case .pairingRefused(_, let reason) = event else { throw HubLinkTestFailure("reported \(event)") }
    return reason
}

@Suite(.serialized) struct HubLinkTests {
    @Test func readsTheHubAddressAsTheLinkDoes() throws {
        #expect(try HubLink.origin(of: "https://fleet.example.com/") == "https://fleet.example.com")
        #expect(try HubLink.origin(of: "http://127.0.0.1:48640") == "http://127.0.0.1:48640")
        #expect(throws: HubLinkError.self) { try HubLink.origin(of: "http://fleet.example.com") }
        #expect(throws: HubLinkError.self) { try HubLink.origin(of: "fleet.example.com") }
    }

    @Test func readsTheMemoryLevelTheSystemReports() {
        #expect(HubLinkSystemReports.level(sysctl: 1) == "normal")
        #expect(HubLinkSystemReports.level(sysctl: 2) == "warning")
        #expect(HubLinkSystemReports.level(sysctl: 4) == "critical")
        #expect(HubLinkSystemReports.level(sysctl: 0) == "normal")
        #expect(["normal", "warning", "critical"].contains(HubLinkSystemReports.currentLevel()))
        #expect(HubLinkSystemReports.lowDiskGiB(free: 3 << 30) == 3)
        #expect(HubLinkSystemReports.lowDiskGiB(free: 5 << 30) == nil)
    }

    @Test func aRefusedAdbServerIsToldOnChangesOnly() async {
        let told = Mutex<[String]>([])
        let updates = AsyncStream<Bool> { continuation in
            for isRefused in [false, true, true, false, false, true] { continuation.yield(isRefused) }
            continuation.finish()
        }
        await HubLink.tellAdbServer(updates) { event in
            told.withLock { $0.append(event) }
            return true
        }
        #expect(told.withLock { $0 } == ["host_refused", "host_refusal_ended", "host_refused"])
    }

    @Test func runtimeInventoryUsesCompatibleImagesWithoutReportingPaths() async throws {
        #expect(hubRuntimes([]) == nil)
        var catalog = FakeBackend.sampleCatalogWithAndroid
        let server = try await makeServer(registry: DeviceRegistry(backends: [FakeBackend(catalog: catalog)]))
        defer { server.stop() }
        let entries = await PairingDesk(server: server).catalogs()
        let report = try #require(hubRuntimes(entries))
        #expect(report.available == ["iOS 27.0", "iOS 26.3", "Android 16 (API 36) · Google APIs"])
        #expect(report.missing.isEmpty)
        catalog.runtimes.removeAll { $0.platform == .android || $0.version == "26.3" }
        let partial = try #require(hubRuntimes([BackendCatalog(backendID: "test", displayName: "Test", catalog: catalog)]))
        #expect(partial.available == ["iOS 27.0"])
        #expect(partial.missing == ["Android", "iPadOS"])
    }

    @Test func followsTheBrowserEndpointsAndStopsCleanly() async throws {
        let server = try await makeServer()
        defer { server.stop() }
        // A hub address nothing listens on: the link dials, fails, says why and waits.
        let port = try #require(closedLoopbackPort())

        let link = try HubLink(server: server, hub: "http://127.0.0.1:\(port)", token: "thub_host_test")
        let statuses = link.statusUpdates()
        link.start()
        let dropped = try await next(statuses) { if case .disconnected = $0 { true } else { false } }
        guard case .disconnected(let reason, let retryIn) = dropped else { return }
        #expect(!reason.isEmpty)
        #expect(retryIn > .zero)

        await link.stop()
        #expect(link.status == .stopped)
        // Stopping the server afterwards changes nothing: a stopped link stays stopped.
        server.stop()
        try await Task.sleep(for: .milliseconds(100))
        #expect(link.status == .stopped)
    }

    @Test(.timeLimit(.minutes(1))) func aRetiringWorkersLinkOutlivesItsPage() async throws {
        let server = try await makeServer()
        defer { server.stop() }
        let port = try #require(closedLoopbackPort())
        let isDropped: @Sendable (HubLinkStatus) -> Bool = { if case .disconnected = $0 { true } else { false } }
        let retiring = try HubLink(server: server, hub: "http://127.0.0.1:\(port)", token: "thub_host_test")
        let other = try HubLink(server: server, hub: "http://127.0.0.1:\(port)", token: "thub_host_other")
        let (first, second) = (retiring.statusUpdates(), other.statusUpdates())
        retiring.start()
        other.start()
        _ = try await next(first, where: isDropped)
        _ = try await next(second, where: isDropped)

        retiring.outlivePage()
        server.stop()
        // Any other Mac leaves with its page.
        _ = try await next(other.statusUpdates()) { $0 == .waitingForPage }
        try await Task.sleep(for: .milliseconds(200))
        #expect(retiring.status != .waitingForPage)
        // The word about its device waits on the link, which still tries to reach the hub.
        retiring.report(event: "retired", device: "00000000-0000-0000-0000-00000000A001")
        #expect(await retiring.flushEvents(within: .zero) == false)
        await retiring.stop()
        #expect(retiring.status == .stopped)
        await other.stop()
    }

    @Test(.timeLimit(.minutes(1))) func replacingTheLinkDuringAdmissionPreservesTheUnusedWorker() async throws {
        let fixture = Fixture()
        let probe = Shared<(@Sendable () -> Void)?>(nil)
        var admission = SessionAdmission()
        admission.workerReady = {
            let action = probe.withLock { value in
                defer { value = nil }
                return value
            }
            action?()
            return true
        }
        let sessions = DeviceSessions(fleetAgentsOnly: true, afterSingleUse: {}, admission: admission) { _ in }
        let server = try await makeServer(registry: fixture.registry, sessions: sessions)
        defer { server.stop() }
        let desk = PairingDesk(server: server)
        let device = try #require(await desk.devices().first { $0.kind == .simulator })
        let id = device.id.rawValue
        await sessions.update(devices: [SessionDevice(id: id, name: "Phone", isRunning: true, isReal: false)])
        let port = try #require(closedLoopbackPort())
        let link = try HubLink(
            server: server, hub: "http://127.0.0.1:\(port)", token: "thub_host_test", agents: fixture.fleetAgents
        )
        link.setAllowsAgents(true)
        let statuses = link.statusUpdates()
        link.start()
        _ = try await next(statuses) { if case .disconnected = $0 { true } else { false } }
        // The initial join is generation one. Each change replaces its Rust connector.
        func host(_ generation: Int) -> LinkHost {
            LinkHost(owner: link, generation: generation, desk: desk, sessions: sessions, registry: fixture.registry)
        }
        let original = host(1)
        probe.withLock { value in
            value = {
                link.setAllowsAgents(false)
                link.setAllowsAgents(true)
            }
        }
        #expect(await original.agentAccess(device: id, owner: "old", request: .claim) != .granted)
        #expect(probe.withLock { $0 == nil })
        #expect(await !sessions.workerClaimed)
        #expect(await !sessions.fleetInventory().retiring)
        #expect(await original.agentAccess(device: id, owner: "old", request: .claim) != .granted)
        let replacement = host(3)
        #expect(await replacement.agentAccess(device: id, owner: "new", request: .claim) == .granted)
        await original.releaseAgent(device: id, owner: "old")
        // Asking for what is already so changes nothing.
        link.setAllowsAgents(true)
        #expect(await replacement.agentAccess(device: id, owner: "new", request: .renew) == .granted)
        await replacement.releaseAgent(device: id, owner: "new")
        #expect(await sessions.fleetInventory().retiring)
        await link.stop()
        await sessions.endAll()
    }

    /// Nothing listens at the hub's address, so every event waits for the next start.
    @Test(.timeLimit(.minutes(1))) func aMacThatQuitsKeepsWhatItsHubHasNotHeard() async throws {
        let state = FileManager.default.temporaryDirectory.appending(path: "HubLinkTests-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: state) }
        let phone = "00000000-0000-0000-0000-00000000A001", tablet = "00000000-0000-0000-0000-00000000A002"
        let server = try await makeServer(sessions: DeviceSessions { _ in })
        defer { server.stop() }
        let port = try #require(closedLoopbackPort())
        let link = try HubLink(
            server: server, hub: "http://127.0.0.1:\(port)", token: "thub_host_test",
            memory: .init(state: state, settings: ["tags": "secret-word"])
        )
        let statuses = link.statusUpdates()
        link.start()
        _ = try await next(statuses) { if case .disconnected = $0 { true } else { false } }
        link.report(event: "tier", device: phone, reason: "slim")
        await link.leave()
        #expect(link.status == .stopped)

        // What was left when the link closed is on disk before the devices are shut down.
        let folder = state.appending(path: "Fleet/Events")
        let file = folder.appending(path: "events.json")
        func kept() throws -> [[String]] {
            let stored = try #require(JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any])
            return try #require(stored["events"] as? [[String: Any]]).map {
                [$0["event"] as? String ?? "", $0["device"] as? String ?? "", $0["reason"] as? String ?? ""]
            }
        }
        #expect(try kept() == [["tier", phone, "slim"]])

        link.report(event: "stopped", device: phone, reason: "hold")
        await link.keepEvents()
        // The phone's stop is told already.
        await link.keepStops(of: [phone, tablet])
        #expect(try kept() == [
            ["tier", phone, "slim"], ["stopped", phone, "hold"], ["stopped", tablet, "person"],
        ])
        func mode(_ url: URL) throws -> Int? {
            try FileManager.default.attributesOfItem(atPath: url.path)[.posixPermissions] as? Int
        }
        #expect(try mode(file) == 0o600)
        #expect(try mode(folder) == 0o700)
        for name in try FileManager.default.contentsOfDirectory(atPath: folder.path) {
            let text = try String(decoding: Data(contentsOf: folder.appending(path: name)), as: UTF8.self)
            #expect(!text.contains("secret-word"))
        }
    }

    @Test func changingWhatAHoldMayUseJoinsAgain() async throws {
        let fixture = Fixture()
        fixture.backend.setDevices([FakeBackend.sampleDevices()[0]])
        await fixture.registry.refresh()
        let sessions = await DeviceSessions.serving(fixture.registry)
        let server = try await makeServer(sessions: sessions)
        defer { server.stop() }
        let port = try #require(closedLoopbackPort())
        let link = try HubLink(
            server: server, hub: "http://127.0.0.1:\(port)", token: "thub_host_test", agents: fixture.fleetAgents
        )
        link.setAllowsAgents(true)
        let statuses = link.statusUpdates()
        link.start()
        _ = try await next(statuses) { if case .disconnected = $0 { true } else { false } }
        func granted(_ generation: Int, owner: String) async -> Bool {
            let desk = PairingDesk(server: server)
            let host = LinkHost(owner: link, generation: generation, desk: desk, sessions: sessions, registry: fixture.registry)
            defer { withExtendedLifetime(host) {} }
            guard await host.agentAccess(device: "FAKE-IPHONE", owner: owner, request: .claim) == .granted else { return false }
            await host.releaseAgent(device: "FAKE-IPHONE", owner: owner)
            return true
        }
        #expect(await granted(1, owner: "first"))
        link.setAllowsAgents(true, extras: .ports)
        #expect(await !granted(1, owner: "second"))
        #expect(await granted(2, owner: "third"))
        link.setAllowsAgents(true, extras: .ports)
        #expect(await granted(2, owner: "fourth"))
        // Nothing is offered to agents that are kept out.
        link.setAllowsAgents(false, extras: [.files, .ports])
        #expect(await !granted(3, owner: "fifth"))
        await link.stop()
        await sessions.endAll()
    }

    @Test func thePortsOfADeviceAreAskedOfTheMac() async {
        let bridge = DevicePortsBridge(KnownPorts())
        #expect(await bridge.simulatorOwns(device: "phone", socket: .init(ipv6: true, localPort: 8081, remotePort: 50000)))
        #expect(await !bridge.simulatorOwns(device: "phone", socket: .init(ipv6: false, localPort: 8081, remotePort: 50000)))
        #expect(await !bridge.simulatorOwns(device: "phone", socket: .init(ipv6: true, localPort: 8081, remotePort: nil)))
        #expect(await !bridge.simulatorOwns(device: "other", socket: .init(ipv6: true, localPort: 8081, remotePort: 50000)))
        #expect(bridge.reservesPort(port: 5037) && !bridge.reservesPort(port: 8081))
        #expect(await bridge.adbPort(device: "emulator") == 5555)
        #expect(await bridge.adbPort(device: "other") == nil)
        #expect(await bridge.adbSign(device: "emulator", token: Data([1, 2])) == Data([2, 1]))
        #expect(await bridge.adbSign(device: "other", token: Data([1, 2])) == nil)
    }

    @Test func theScreenOfADeviceIsShownAndTouchedAsAsked() async throws {
        let fixture = Fixture()
        await fixture.registry.refresh()
        // The remote server lists devices of its own. The bridge acts on those the tools use.
        let server = try await makeServer()
        defer { server.stop() }
        let bridge = DeviceScreensBridge(server: server, registry: fixture.registry)
        let sink = KnownSink()
        let feed = bridge.openScreen(device: "FAKE-IPHONE", jpegFps: nil, sink: sink)
        #expect(await eventually(.seconds(30)) { !sink.keyframes.isEmpty })
        let format = try #require(sink.formats.first)
        #expect(format.pointWidth == 402 && format.pointHeight == 874 && format.scale == 3)
        #expect(format.orientation == "portrait")
        #expect(sink.keyframes.first == true && sink.ends.isEmpty)

        let phone = try await fixture.phone()
        func touch(_ finger: UInt8, _ phase: FfiTouchPhase, x: Double, y: Double) async -> Bool {
            let point = FfiTouch(finger: finger, phase: phase, location: FfiPoint(x: x, y: y))
            return await bridge.sendTouches(device: "FAKE-IPHONE", touches: [point])
        }
        #expect(await touch(0, .began, x: 100, y: 200))
        #expect(await touch(0, .moved, x: 110, y: 200))
        #expect(await touch(0, .cancelled, x: 110, y: 200))
        let touches = phone.events.filter { event in
            if case .touch = event { true } else { false }
        }
        #expect(touches == [
            .touch(.began, CGPoint(x: 100, y: 200)), .touch(.moved, CGPoint(x: 110, y: 200)), .touch(.cancelled, CGPoint(x: 110, y: 200)),
        ])
        // A device that refuses, and one that is not there, say so.
        phone.refuseInput(.timedOut("Test"))
        #expect(await !touch(0, .began, x: 100, y: 200))
        #expect(await !bridge.sendTouches(device: "NOBODY", touches: []))

        feed.stop()
        let gone = KnownSink()
        let other = bridge.openScreen(device: "NOBODY", jpegFps: 5, sink: gone)
        #expect(await eventually { gone.ends == [.notBooted] })
        other.stop()
        await fixture.registry.closeSession(for: "FAKE-IPHONE")
    }

    @Test func aSaveBeginsOnceItIsRecordedAndNotWhileTheClipboardIsShared() async throws {
        let sessions = DeviceSessions(afterSingleUse: {}) { _ in }
        await sessions.update(devices: [SessionDevice(id: "phone", name: "Phone", isRunning: true, isReal: false)])
        try #require(await sessions.claimAgent("phone", owner: "worker") == .granted)
        let shares = Mutex(true)
        let saving = FleetSave(
            names: ["shop"], state: URL(filePath: "/Users/someone/state"), generation: "generation",
            sharesPasteboard: { shares.withLock { $0 } }
        )
        let bridge = DeviceSaverBridge(saving, sessions: sessions)
        let save = KnownSave()
        #expect(await bridge.beginSave(device: "phone", owner: "worker", save: save) == .pasteboardShared)
        shares.withLock { $0 = false }
        #expect(await bridge.beginSave(device: "phone", owner: "other", save: save) == .notRunning)
        save.accepts = false
        #expect(await bridge.beginSave(device: "phone", owner: "worker", save: save) == .notRecorded)
        #expect(!saving.hasBegun && !saving.ready())
        save.accepts = true
        #expect(await bridge.beginSave(device: "phone", owner: "worker", save: save) == .began)
        #expect(saving.hasBegun && saving.ready())
        saving.fail(.notQuiet)
        #expect(save.steps == ["accept", "accept", "ready", "fail"])
        await sessions.endAll()
    }

    @Test func aHeldDeviceGoesBackThroughTheSessionsWhenItsHoldEnds() async throws {
        let fixture = Fixture()
        fixture.backend.setDevices([FakeBackend.sampleDevices()[0]])
        await fixture.registry.refresh()
        let id = "FAKE-IPHONE"
        let sessions = await DeviceSessions.serving(fixture.registry)
        let server = try await makeServer(sessions: sessions)
        defer { server.stop() }
        let link = try HubLink(server: server, hub: "https://fleet.example.com", token: "thub_host_test", agents: fixture.fleetAgents)
        let host = LinkHost(
            owner: link, generation: 0, desk: PairingDesk(server: server), sessions: sessions, registry: fixture.registry)
        link.setAllowsAgents(true)
        let restore = KnownRestore()
        #expect(await !host.restoreAfterHold(device: id, owner: "worker", restore: restore))
        try #require(await host.agentAccess(device: id, owner: "worker", request: .claim) == .granted)
        #expect(await host.restoreAfterHold(device: id, owner: "worker", restore: restore))
        #expect(restore.runs == 0)
        await host.releaseAgent(device: id, owner: "worker")
        // The first try fails, so the device stays out of reach.
        #expect(await eventually { restore.runs == 1 })
        #expect(await host.agentAccess(device: id, owner: "next", request: .claim) != .granted)
        #expect(await !host.deviceSettled(device: id))
        await sessions.retryFailedCleanups(of: id)
        #expect(await sessions.finishedCleanup(of: id))
        #expect(restore.runs == 2)

        // The same for what an earlier run left.
        let leftover = KnownRestore()
        await host.restoreLeftover(device: id, restore: leftover)
        #expect(await host.agentAccess(device: id, owner: "next", request: .claim) != .granted)
        #expect(await eventually { leftover.runs == 1 })
        await sessions.retryFailedCleanups(of: id)
        #expect(await sessions.finishedCleanup(of: id))
        #expect(await host.agentAccess(device: id, owner: "next", request: .claim) == .granted)
        await link.stop()
        await sessions.endAll()
    }

    @Test func localProofRequiresTheCurrentLinkAndNamedHold() async throws {
        let fixture = Fixture()
        let id = "FAKE-IPHONE"
        var device = FakeBackend.sampleDevices()[0]
        fixture.backend.setDevices([device])
        await fixture.registry.refresh()
        // The sessions' and the browser's registries stay booted while the agent registry changes.
        let steady = DeviceRegistry(backends: [FakeBackend(devices: [device])])
        await steady.refresh()
        let sessions = await DeviceSessions.serving(steady)
        let server = try await makeServer(sessions: sessions)
        defer { server.stop() }
        let link = try HubLink(server: server, hub: "https://fleet.example.com", token: "thub_host_test", agents: fixture.fleetAgents)
        let desk = PairingDesk(server: server)
        let host = LinkHost(owner: link, generation: 0, desk: desk, sessions: sessions, registry: fixture.registry)
        let old = LinkHost(owner: link, generation: -1, desk: desk, sessions: sessions, registry: fixture.registry)
        link.setAllowsAgents(true)
        #expect(await host.agentAccess(device: id, owner: "worker", request: .verifyBooted) != .granted)
        #expect(await sessions.state(of: id) == nil)
        try #require(await host.agentAccess(device: id, owner: "worker", request: .claim) == .granted)
        #expect(await host.agentAccess(device: id, owner: "other", request: .verifyBooted) != .granted)
        #expect(await old.agentAccess(device: id, owner: "worker", request: .verifyBooted) != .granted)
        let cancelled = await Task {
            withUnsafeCurrentTask { $0?.cancel() }
            return await host.agentAccess(device: id, owner: "worker", request: .verifyBooted) == .granted
        }.value
        #expect(!cancelled)
        link.setAllowsAgents(false)
        #expect(await host.agentAccess(device: id, owner: "worker", request: .verifyBooted) != .granted)
        link.setAllowsAgents(true)
        for state in DeviceState.allCases {
            device.state = state
            fixture.backend.setDevices([device])
            await fixture.registry.refresh()
            let booted = await host.agentAccess(device: id, owner: "worker", request: .verifyBooted)
            let shutDown = await host.agentAccess(device: id, owner: "worker", request: .verifyShutdown)
            #expect((booted == .granted) == (state == .booted))
            #expect((shutDown == .granted) == (state == .shutdown))
        }
        device.state = .booted
        fixture.backend.setDevices([device])
        await fixture.registry.refresh()
        try #require(await host.agentAccess(device: id, owner: "worker", request: .verifyBooted) == .granted)
        await host.releaseAgent(device: id, owner: "worker")
        #expect(await host.agentAccess(device: id, owner: "worker", request: .verifyBooted) != .granted)
        #expect(await sessions.state(of: id) == nil)
        #expect(fixture.backend.bootOptions.isEmpty)
        await link.stop()
        await sessions.endAll()
    }

    @Test func localProofRejectsConflictsAndCanonicalAliases() async throws {
        let other = FakeBackend(id: "other", devices: [])
        let fixture = Fixture(registryBackends: { [$0, other] })
        let id = "CAF\u{C9}"
        let alias = "CAFE\u{301}"
        var device = DeviceDescriptor(id: DeviceID(id), name: "Phone", kind: .emulator, platform: .android,
                                      osVersion: "15", modelName: "Phone", state: .shutdown, backendID: fixture.backend.id)
        fixture.backend.setDevices([device])
        await fixture.registry.refresh()
        // Keep the hold and session inventory unchanged to exercise the
        // agent registry check independently of session update delivery.
        let sessions = DeviceSessions { _ in Issue.record("Unexpected shutdown") }
        await sessions.update(devices: [SessionDevice(device)])
        let server = try await makeServer(sessions: sessions)
        defer { server.stop() }
        let link = try HubLink(server: server, hub: "https://fleet.example.com", token: "thub_host_test", agents: fixture.fleetAgents)
        let host = LinkHost(owner: link, generation: 0, desk: PairingDesk(server: server), sessions: sessions, registry: fixture.registry)
        link.setAllowsAgents(true)
        try #require(await sessions.claimAgent(id, owner: "worker") == .granted)
        try #require(await host.agentAccess(device: id, owner: "worker", request: .verifyShutdown) == .granted)
        #expect(await host.agentAccess(device: alias, owner: "worker", request: .verifyShutdown) != .granted)
        other.setDevices([DeviceDescriptor(id: DeviceID(id.lowercased()), name: "Other", kind: .simulator, platform: .iOS,
                                           osVersion: "26.3", modelName: "Other", state: .shutdown, backendID: other.id)])
        await fixture.registry.refresh()
        #expect(await host.agentAccess(device: id, owner: "worker", request: .verifyShutdown) != .granted)
        other.setDevices([])
        device.kind = .physical
        fixture.backend.setDevices([device])
        await fixture.registry.refresh()
        #expect(await host.agentAccess(device: id, owner: "worker", request: .verifyShutdown) != .granted)
        #expect(await sessions.renewAgent(id, owner: "worker") == nil)
        await link.stop()
        await sessions.endAll()
    }

    @Test func dedicatedBootChecksTheNamedLeaseAndMacCapacity() async throws {
        let fixture = Fixture()
        let sessions = DeviceSessions(fleetAgentsOnly: true) { _ in }
        let server = try await makeServer(registry: fixture.registry, sessions: sessions)
        defer { server.stop() }
        let desk = PairingDesk(server: server)
        let id = try #require(await desk.devices().first { $0.kind == .simulator }).id.rawValue
        await sessions.update(devices: [SessionDevice(id: id, name: "Phone", isRunning: false, isReal: false)])
        let link = try HubLink(server: server, hub: "https://fleet.example.com", token: "thub_host_test", agents: fixture.fleetAgents)
        let host = LinkHost(owner: link, generation: 0, desk: desk, sessions: sessions, registry: fixture.registry)
        let old = LinkHost(owner: link, generation: -1, desk: desk, sessions: sessions, registry: fixture.registry)
        func allowed(_ source: LinkHost, _ owner: String) async -> Bool {
            if case .go = await source.beginAgentStart(device: id, owner: owner) { return true }
            return false
        }
        link.setAllowsAgents(true)
        #expect(await !allowed(host, "worker"))
        #expect(await host.agentAccess(device: id, owner: "worker", request: .claim) == .granted)
        #expect(await !allowed(host, ""))
        #expect(await !allowed(host, "other"))
        #expect(await !allowed(old, "worker"))
        link.setAllowsAgents(false)
        #expect(await !allowed(host, "worker"))
        link.setAllowsAgents(true)
        await sessions.setFleetAgentDevices(0)
        #expect(await !allowed(host, "worker"))
        await sessions.setFleetAgentDevices(1)
        #expect(await allowed(host, "worker"))
        #expect(await !allowed(host, "worker"))
        await host.endAgentStart(device: id, owner: "worker")
        await host.releaseAgent(device: id, owner: "worker")
        #expect(await !allowed(host, "worker"))
        await link.stop()
        await sessions.endAll()
    }

    /// The hub reads the Mac's limits with the devices, and a start past one names it.
    @Test func theHubReadsHowMuchRunsAndWhichLimitStopsAStart() async throws {
        let fixture = Fixture()
        var limits = CapacitySettings()
        limits.simulators = 1
        limits.emulators = 3
        limits.weights = .init(ios: 4, slim: 2, android: 6)
        let registry = DeviceRegistry(backends: [fixture.backend], limits: limits)
        var admission = SessionAdmission(agentDevices: 2)
        admission.places = SessionPlaces(registry.capacity)
        admission.startTimeout = 600
        let sessions = DeviceSessions(fleetAgentsOnly: true, admission: admission) { _ in }
        let server = try await makeServer(registry: registry, sessions: sessions)
        defer { server.stop() }
        let desk = PairingDesk(server: server)
        // The phone runs already, nobody's session, and takes the only place.
        let id = "FAKE-IPAD"
        await sessions.update(devices: [SessionDevice(id: id, name: "Phone", isRunning: false, isReal: false)])
        let link = try HubLink(server: server, hub: "https://fleet.example.com", token: "thub_host_test", agents: fixture.fleetAgents)
        link.setAllowsAgents(true)
        let host = LinkHost(owner: link, generation: 0, desk: desk, sessions: sessions, registry: registry)

        let report = try #require(await host.capacity())
        #expect(report.ios.limit == 1)
        #expect(report.ios.running == 1)
        #expect(!report.ios.overLimit)
        #expect(report.ios.next == "ios_limit")
        #expect(report.android.limit == 3)
        #expect(report.android.next == nil)
        #expect(report.agents == .init(held: 0, limit: 8))
        #expect((report.weightIos, report.weightSlim, report.weightAndroid) == (4, 2, 6))
        #expect(report.startSeconds == 660)

        #expect(await host.agentAccess(device: id, owner: "worker", request: .claim) == .granted)
        #expect(await host.agentAccess(device: id, owner: "worker", request: .beginFlowStart) == .limit(reason: "ios_limit"))
        try await registry.shutdown("FAKE-IPHONE")
        #expect(await host.agentAccess(device: id, owner: "worker", request: .beginFlowStart) == .granted)
        await host.endAgentStart(device: id, owner: "worker")
        await link.stop()
        await sessions.endAll()
    }

    /// On a Mac reserved for agents, an agent's start of a running simulator is a restart (as
    /// `restart_with_build` asks for), and the check before a question gives the same answer as
    /// the turn would, without taking one.
    @Test func aMacReservedForAgentsRestartsARunningSimulator() async throws {
        let fixture = Fixture()
        let sessions = DeviceSessions(fleetAgentsOnly: true) { _ in }
        let server = try await makeServer(registry: fixture.registry, sessions: sessions)
        defer { server.stop() }
        let desk = PairingDesk(server: server)
        let id = try #require(await desk.devices().first { $0.kind == .simulator }).id.rawValue
        await sessions.update(devices: [SessionDevice(id: id, name: "Phone", isRunning: true, isReal: false)])
        let link = try HubLink(server: server, hub: "https://fleet.example.com", token: "thub_host_test", agents: fixture.fleetAgents)
        let host = LinkHost(owner: link, generation: 0, desk: desk, sessions: sessions, registry: fixture.registry)
        link.setAllowsAgents(true)
        await sessions.setFleetAgentDevices(1)
        #expect(await host.agentAccess(device: id, owner: "worker", request: .claim) == .granted)
        #expect(await host.agentStartRefusal(device: id, owner: "other", restart: true) != nil)
        #expect(await host.agentStartRefusal(device: id, owner: "worker", restart: false) != nil)
        #expect(await host.agentStartRefusal(device: id, owner: "worker", restart: true) == nil)
        guard case .go = await host.beginAgentStart(device: id, owner: "worker") else {
            Issue.record("A running simulator is restarted on a Mac reserved for agents.")
            return
        }
        await host.endAgentStart(device: id, owner: "worker")
        await host.releaseAgent(device: id, owner: "worker")
        await link.stop()
        await sessions.endAll()
    }

    @Test func membershipChecksCannotCrossAReconnectWithTheSameHostIdentity() async throws {
        let server = try await makeServer()
        defer { server.stop() }
        let link = try HubLink(server: server, hub: "https://fleet.example.com", token: "thub_host_test")
        let host = LinkHost(owner: link, generation: 0, desk: PairingDesk(server: server), sessions: nil, registry: nil)
        let before = link.membershipCheck(generation: 0)
        host.statusChanged(status: .connected(hostId: "mac", hostName: "Demo"))
        let first = link.membershipCheck(generation: 0)
        #expect(!before())
        #expect(first())
        host.statusChanged(status: .connecting)
        let gap = link.membershipCheck(generation: 0)
        #expect(!first())
        #expect(!gap())
        host.statusChanged(status: .connected(hostId: "mac", hostName: "Demo"))
        let second = link.membershipCheck(generation: 0)
        #expect(!first())
        #expect(!gap())
        #expect(second())
        await link.stop()
        #expect(!second())
    }

    @Test(arguments: ["missing", "disconnected", "replaced", "cancelled"])
    func endingAHoldRequiresTheCurrentLinkAndSession(change: String) async throws {
        let sessions = DeviceSessions { _ in Issue.record("Stopped a previously running device") }
        let server = try await makeServer(sessions: sessions)
        defer { server.stop() }
        let link = try HubLink(server: server, hub: "https://fleet.example.com", token: "thub_host_test")
        let desk = PairingDesk(server: server)
        // Drive the connector callbacks without dialing a real hub.
        let current = LinkHost(owner: link, generation: 0, desk: desk, sessions: sessions, registry: nil)
        let old = LinkHost(owner: link, generation: -1, desk: desk, sessions: sessions, registry: nil)
        current.statusChanged(status: .connected(hostId: "mac", hostName: "Demo"))
        await current.members(ids: ["qa"], administrators: [], confirm: false)
        let id = try #require(await desk.devices().first { $0.kind == .simulator }).id.rawValue
        await sessions.update(devices: [SessionDevice(id: id, name: "Phone", isRunning: true, isReal: false)])
        let tab = UUID()
        await sessions.connect(tab, person: .member(id: "qa", name: "Ana"), listener: SessionListener())
        await sessions.show(tab, devices: [id])
        let held = try #require(await sessions.state(of: id))
        let target = held.sessionID.uuidString
        if change == "disconnected" { current.statusChanged(status: .connecting) }
        let request = change == "replaced" ? old : current
        let refused = await Task {
            if change == "cancelled" { withUnsafeCurrentTask { $0?.cancel() } }
            return await request.endSession(memberId: "qa", deviceId: id,
                                            sessionId: change == "missing" ? nil : target, administrator: false)
        }.value
        #expect(refused != nil)
        #expect(await sessions.state(of: id) == held)
        if change == "disconnected" {
            current.statusChanged(status: .connected(hostId: "mac", hostName: "Demo"))
            await current.members(ids: ["qa"], administrators: [], confirm: false)
        }
        #expect(await current.endSession(memberId: "qa", deviceId: id, sessionId: target, administrator: false) == nil)
        #expect(await sessions.state(of: id) == nil)
        await link.stop()
        await sessions.endAll()
    }

    @Test func aTokenTheLinkCannotSendFailsWithoutRetrying() async throws {
        let server = try await makeServer()
        defer { server.stop() }
        let link = try HubLink(server: server, hub: "https://fleet.example.com", token: "two words")
        let statuses = link.statusUpdates()
        link.start()
        let failed = try await next(statuses) { if case .failed = $0 { true } else { false } }
        #expect(failed == .failed("The host token is empty or not a single line of text."))
        await link.stop()
    }

    @Test func givesOneMemberACodeAndTellsASecondToTryAgainWhileItIsFresh() async throws {
        let server = try await makeServer()
        defer { server.stop() }
        let desk = PairingDesk(server: server, fresh: .seconds(30), patience: .milliseconds(300), poll: .milliseconds(20))

        let first = try await desk.open(member: testMember)
        #expect(first.count == 6)
        let opening = server.pairingOpening
        // The Mac is told only that a member is pairing, never their code.
        #expect(server.pairingState == .openForMember)
        // The first member has not used it yet: the second is not given a code that replaces it.
        await #expect(throws: HubLinkError(message: PairingDesk.busy)) { try await desk.open(member: testMember) }
        #expect(server.pairingOpening == opening)
        #expect(opening.openedAt != nil)

        // Once the first code is used (pairing closes), the next member gets a new one.
        server.cancelPairing()
        let second = try await desk.open(member: testMember)
        #expect(second != first)
    }

    @Test func aMemberWhoAsksWhileTheNextCodeIsHeldForTheMacIsToldToTryAgainAtOnce() async throws {
        let server = try await makeServer()
        defer { server.stop() }
        // The desk takes every code for given up on, so it never waits for one.
        let desk = PairingDesk(server: server, fresh: .zero, patience: .seconds(5), poll: .milliseconds(20))
        _ = try server.beginPairing(member: FleetMember(id: "m_2", name: "Other team"))
        // An agent at the Mac is refused while that member's code is fresh: the next code is the
        // Mac's.
        #expect(throws: RemoteServerError.memberIsPairing) { try server.beginPairing(when: .noMemberIsPairing) }
        let found = server.pairingOpening
        let asked = ContinuousClock.now
        await #expect(throws: HubLinkError(message: PairingDesk.heldForTheMac)) { try await desk.open(member: testMember) }
        // At once, not after the member's patience: the hub's request does not hold up its next
        // one to this Mac.
        #expect(ContinuousClock.now - asked < .seconds(2))
        #expect(server.pairingOpening == found)
    }

    @Test func aSecondMemberWaitsForTheFirstCodeToBeUsed() async throws {
        let server = try await makeServer()
        defer { server.stop() }
        let desk = PairingDesk(server: server, fresh: .seconds(30), patience: .seconds(5), poll: .milliseconds(20))
        let first = try await desk.open(member: testMember)
        let using = Task {
            try await Task.sleep(for: .milliseconds(200))
            server.cancelPairing()
        }
        let second = try await desk.open(member: testMember)
        try await using.value
        #expect(second != first)
        #expect(server.pairingState == .openForMember)
        #expect(server.pairingOpening.openedAt != nil)
    }

    @Test func membersWhoAskTogetherAreEachAnsweredWithinTheirOwnPatience() async throws {
        let server = try await makeServer()
        defer { server.stop() }
        let patience = Duration.seconds(2)
        let desk = PairingDesk(server: server, fresh: .seconds(30), patience: patience, poll: .milliseconds(20))
        _ = try await desk.open(member: testMember)
        let opening = server.pairingOpening

        // Two more ask while the first code is fresh. Each waits its own two seconds from when it
        // asked; the one behind does not start waiting only when the one ahead has given up.
        @Sendable func ask() async -> Result<String, any Error> {
            do { return .success(try await desk.open(member: testMember)) } catch { return .failure(error) }
        }
        let started = ContinuousClock.now
        async let second = ask()
        async let third = ask()
        let answers = await [second, third]
        let waited = ContinuousClock.now - started

        for answer in answers {
            #expect(throws: HubLinkError(message: PairingDesk.busy)) { try answer.get() }
        }
        #expect(waited >= patience)
        #expect(waited < patience * 2 - .milliseconds(500), "the second request in line waited \(waited)")
        // Neither replaced the code the first member holds.
        #expect(server.pairingOpening == opening)
    }

    @Test func aCodeNobodyUsedIsReplacedOnceItIsNoLongerFresh() async throws {
        let server = try await makeServer()
        defer { server.stop() }
        let desk = PairingDesk(server: server, fresh: .milliseconds(200), patience: .seconds(5), poll: .milliseconds(20))
        // A code the person at the Mac opened counts as well.
        let local = try server.beginPairing()
        guard case .open(let localCode, _, _, _) = local else {
            Issue.record("no code opened: \(local)")
            return
        }
        let started = ContinuousClock.now
        let code = try await desk.open(member: testMember)
        #expect(code != localCode)
        #expect(ContinuousClock.now - started >= .milliseconds(150))
    }

    @Test func tellsTheHubWhoHoldsEachDeviceWithoutNamingPeopleAtTheMac() async throws {
        let clock = ManualSessionClock()
        let sessions = DeviceSessions(grace: 300, clock: clock) { _ in }
        await sessions.update(devices: [
            SessionDevice(id: "A001", name: "Test iPhone", isRunning: true, isReal: false),
            SessionDevice(id: "A002", name: "Test iPad", isRunning: true, isReal: false),
            SessionDevice(id: "A003", name: "Test Pixel", isRunning: true, isReal: false),
        ])
        let member = UUID()
        let local = UUID()
        await sessions.connect(member, person: .member(id: "m_1", name: "Test team"), listener: SessionListener())
        await sessions.connect(local, person: .pairing(clientID: "client-1", name: "Someone"), listener: SessionListener())
        #expect(await sessions.open(member, "A001", for: .control) == nil)
        #expect(await sessions.open(local, "A002", for: .control) == nil)
        #expect(await sessions.agentCall("A003") == nil)
        // The member goes away: their session waits for the grace period.
        await sessions.disconnect(member)

        let reports = Dictionary(
            uniqueKeysWithValues: await sessions.states().map { ($0.deviceID, HubSessionReport($0)) }
        )
        let started = Int64(clock.now.timeIntervalSince1970)
        #expect(reports["A001"]?.holder == .member(id: "m_1", name: "Test team"))
        #expect(reports["A001"]?.waitingUntil == started + 300)
        #expect(reports["A002"]?.holder == .local)
        #expect(reports["A002"]?.waitingUntil == nil)
        #expect(reports["A003"]?.holder == .agent)
        #expect(reports["A003"]?.since == started)
    }

    @Test func readsTheMemberAHubNamesWithAPrintableName() {
        #expect(
            HubSessionReport.member(id: "m_1", name: "Test\u{1B}[2J team") == FleetMember(id: "m_1", name: "Test[2J team")
        )
        // A hub from before sessions names nobody, and an empty id names nobody either.
        #expect(HubSessionReport.member(id: nil, name: nil) == nil)
        #expect(HubSessionReport.member(id: "", name: "Test team") == nil)
    }

    @Test(.timeLimit(.minutes(1)), arguments: [nil, ""] as [String?])
    func refusesAHubPairingThatNamesNoMember(id: String?) async throws {
        let sessions = DeviceSessions { _ in }
        let server = try await makeServer(sessions: sessions)
        defer { server.stop() }
        let link = try HubLink(server: server, hub: "https://fleet.example.com", token: "thub_host_test")
        let host = LinkHost(owner: link, generation: 0, desk: PairingDesk(server: server), sessions: sessions, registry: nil)
        host.statusChanged(status: .connected(hostId: "mac", hostName: "Demo"))
        await host.members(ids: ["m_1"], administrators: [], confirm: false)

        // Such a pairing would be someone at the Mac: it is refused before any code opens.
        #expect(try await refusal(link, host, member: id) == LinkHost.unnamedMember)
        #expect(server.pairingState == .closed)

        // A member of the roster still gets a code, and the pairing made with it is theirs.
        let code = try await askForPairing(host, member: "m_1").get()
        #expect(code.count == 6)
        #expect(server.pairingState == .openForMember)
        #expect(server.pairingOpening.isForMember)
        // Leaving the hub closes the code nobody used.
        await link.stop()
        #expect(server.pairingState == .closed)
        await sessions.endAll()
    }

    @Test(.timeLimit(.minutes(1))) func opensACodeOnlyForAMemberOfTheRosterTheCurrentLinkSent() async throws {
        let sessions = DeviceSessions { _ in }
        let server = try await makeServer(sessions: sessions)
        defer { server.stop() }
        let link = try HubLink(server: server, hub: "https://fleet.example.com", token: "thub_host_test")
        let host = LinkHost(owner: link, generation: 0, desk: PairingDesk(server: server), sessions: sessions, registry: nil)
        host.statusChanged(status: .connected(hostId: "mac", hostName: "Demo"))

        // No roster has come yet.
        #expect(try await refusal(link, host, member: "m_1") == LinkHost.notAMember)
        await host.members(ids: ["m_1"], administrators: [], confirm: false)
        // Someone the roster does not list.
        #expect(try await refusal(link, host, member: "m_2") == LinkHost.notAMember)
        // The link reconnected: the roster the last connection sent no longer counts.
        host.statusChanged(status: .connecting)
        host.statusChanged(status: .connected(hostId: "mac", hostName: "Demo"))
        #expect(try await refusal(link, host, member: "m_1") == LinkHost.notAMember)
        #expect(server.pairingState == .closed)

        await host.members(ids: ["m_1"], administrators: [], confirm: false)
        let code = try await askForPairing(host, member: "m_1").get()
        #expect(code.count == 6)
        #expect(server.pairingState == .openForMember)
        await link.stop()
        await sessions.endAll()
    }

    @Test(.timeLimit(.minutes(1))) func aMacWithoutSessionsRefusesAHubPairing() async throws {
        let server = try await makeServer()
        defer { server.stop() }
        let link = try HubLink(server: server, hub: "https://fleet.example.com", token: "thub_host_test")
        let host = LinkHost(owner: link, generation: 0, desk: PairingDesk(server: server), sessions: nil, registry: nil)
        host.statusChanged(status: .connected(hostId: "mac", hostName: "Demo"))
        #expect(try await refusal(link, host, member: "m_1") == LinkHost.noSessions)
        #expect(server.pairingState == .closed)
        await link.stop()
    }

    @Test(.timeLimit(.minutes(1)), arguments: ["stopped", "reconnected"])
    func aRequestWaitingWhenTheLinkChangesOpensNoCode(change: String) async throws {
        let sessions = DeviceSessions { _ in }
        let server = try await makeServer(sessions: sessions)
        defer { server.stop() }
        let desk = PairingDesk(server: server, fresh: .seconds(30), patience: .seconds(10), poll: .milliseconds(20))
        let link = try HubLink(server: server, hub: "https://fleet.example.com", token: "thub_host_test")
        let host = LinkHost(owner: link, generation: 0, desk: desk, sessions: sessions, registry: nil)
        host.statusChanged(status: .connected(hostId: "mac", hostName: "Demo"))
        await host.members(ids: ["m_1", "m_2"], administrators: [], confirm: false)
        _ = try await askForPairing(host, member: "m_1").get()

        // The second member waits for the first code to be used. Meanwhile the Mac leaves the hub,
        // which closes the first code, or the link drops and comes back before it is used.
        let waiting = Task { await askForPairing(host, member: "m_2") }
        try await Task.sleep(for: .milliseconds(200))
        if change == "stopped" {
            await link.stop()
        } else {
            host.statusChanged(status: .connecting)
            host.statusChanged(status: .connected(hostId: "mac", hostName: "Demo"))
            server.cancelPairing()
        }
        let answer = await waiting.value
        #expect(throws: (any Error).self) { try answer.get() }
        if case .failure(let error) = answer {
            // The generated error describes itself as Swift source, with its quotes escaped.
            let description = error.localizedDescription.replacingOccurrences(of: "\\'", with: "'")
            #expect(description.contains(PairingDesk.linkChanged))
        }
        #expect(server.pairingState == .closed)
        if change != "stopped" { await link.stop() }
        await sessions.endAll()
    }

    @Test(.timeLimit(.minutes(1))) func aRequestWaitingWhenTheRosterDropsItsMemberOpensNoCode() async throws {
        let sessions = DeviceSessions { _ in }
        let server = try await makeServer(sessions: sessions)
        defer { server.stop() }
        let desk = PairingDesk(server: server, fresh: .seconds(30), patience: .seconds(10), poll: .milliseconds(20))
        let link = try HubLink(server: server, hub: "https://fleet.example.com", token: "thub_host_test")
        let host = LinkHost(owner: link, generation: 0, desk: desk, sessions: sessions, registry: nil)
        host.statusChanged(status: .connected(hostId: "mac", hostName: "Demo"))
        await host.members(ids: ["m_1", "m_2"], administrators: [], confirm: false)
        _ = try await askForPairing(host, member: "m_1").get()
        let first = server.pairingOpening

        // m_2 waits behind m_1's fresh code. Meanwhile the hub sends a roster without m_2, over
        // the same connection, which leaves m_1's code open; then m_1 uses it.
        let waiting = Task { await askForPairing(host, member: "m_2") }
        try await Task.sleep(for: .milliseconds(200))
        await host.members(ids: ["m_1"], administrators: [], confirm: false)
        guard server.pairingOpening == first, first.openedAt != nil else {
            Issue.record("m_1's code was closed: \(server.pairingOpening)")
            return
        }
        server.cancelPairing()
        let answer = await waiting.value
        #expect(throws: (any Error).self) { try answer.get() }
        if case .failure(let error) = answer {
            let description = error.localizedDescription.replacingOccurrences(of: "\\'", with: "'")
            #expect(description.contains(PairingDesk.linkChanged))
        }
        #expect(server.pairingState == .closed)
        await link.stop()
        await sessions.endAll()
    }

    @Test(.timeLimit(.minutes(1))) func aRequestFromAnEarlierLinkOpensNoCodeWhileTheNewLinkListsItsMember() async throws {
        let sessions = DeviceSessions { _ in }
        let server = try await makeServer(sessions: sessions)
        defer { server.stop() }
        let desk = PairingDesk(server: server, fresh: .seconds(30), patience: .seconds(10), poll: .milliseconds(20))
        let link = try HubLink(server: server, hub: "https://fleet.example.com", token: "thub_host_test")
        let host = LinkHost(owner: link, generation: 0, desk: desk, sessions: sessions, registry: nil)
        // The connector the link had before it was replaced, still answering a request it took.
        let earlier = LinkHost(owner: link, generation: -1, desk: desk, sessions: sessions, registry: nil)
        host.statusChanged(status: .connected(hostId: "mac", hostName: "Demo"))
        await host.members(ids: ["m_1", "m_2"], administrators: [], confirm: false)
        _ = try await askForPairing(host, member: "m_1").get()

        // The current link lists m_2, but the request came over the earlier one: it waits behind
        // m_1's fresh code, and when that is used it opens nothing.
        let waiting = Task { await askForPairing(earlier, member: "m_2") }
        try await Task.sleep(for: .milliseconds(200))
        server.cancelPairing()
        let answer = await waiting.value
        #expect(throws: (any Error).self) { try answer.get() }
        if case .failure(let error) = answer {
            let description = error.localizedDescription.replacingOccurrences(of: "\\'", with: "'")
            #expect(description.contains(PairingDesk.linkChanged))
        }
        #expect(server.pairingState == .closed)
        await link.stop()
        await sessions.endAll()
    }

    @Test func aCodeOpenedAtTheMacWhileTheDeskChecksTheMemberIsNotReplaced() async throws {
        let server = try await makeServer()
        defer { server.stop() }
        let desk = PairingDesk(server: server, fresh: .seconds(30), patience: .milliseconds(400), poll: .milliseconds(20))
        let local = Shared<String?>(nil)
        // The person at the Mac opens a code while the desk asks whether the member is current.
        await #expect(throws: HubLinkError(message: PairingDesk.busy)) {
            try await desk.open(member: testMember) {
                if local.withLock({ $0 }) == nil, case .open(let code, _, _, _) = try? server.beginPairing() {
                    local.withLock { $0 = code }
                }
                return true
            }
        }
        let opened = try #require(local.withLock { $0 })
        guard case .open(let stillOpen, _, _, _) = server.pairingState else {
            Issue.record("the Mac's code was closed: \(server.pairingState)")
            return
        }
        #expect(stillOpen == opened)
        #expect(!server.pairingOpening.isForMember)
    }

    @Test func aRequestSentBackToWaitingAsksAgainBeforeItOpens() async throws {
        let server = try await makeServer()
        defer { server.stop() }
        let desk = PairingDesk(server: server, fresh: .seconds(30), patience: .seconds(5), poll: .milliseconds(20))
        let asked = Shared(0)
        let code = try await desk.open(member: testMember) {
            let first = asked.withLock { asked in
                asked += 1
                return asked == 1
            }
            if first {
                // The person at the Mac opens a code, and closes it again a moment later.
                _ = try? server.beginPairing()
                Task {
                    try? await Task.sleep(for: .milliseconds(200))
                    server.cancelPairing()
                }
            }
            return true
        }
        #expect(asked.withLock { $0 } == 2)
        #expect(code.count == 6)
        #expect(server.pairingState == .openForMember)
        #expect(server.pairingOpening.openedAt != nil)
    }

    @Test func aMemberToldToTryAgainWhileTheDeskAskedGetsNoCode() async throws {
        let server = try await makeServer()
        defer { server.stop() }
        let desk = PairingDesk(server: server, fresh: .seconds(30), patience: .milliseconds(200), poll: .milliseconds(20))
        let before = server.pairingOpening
        // Nothing is open, so the desk asks at once; the answer comes after the member's patience.
        await #expect(throws: HubLinkError(message: PairingDesk.busy)) {
            try await desk.open(member: testMember) {
                try? await Task.sleep(for: .milliseconds(400))
                return true
            }
        }
        #expect(server.pairingState == .closed)
        #expect(server.pairingOpening == before)
    }

    @Test(.timeLimit(.minutes(1))) func aRosterThatLeavesAMemberOutClosesTheirCodeButALostConnectionDoesNot() async throws {
        let sessions = DeviceSessions { _ in }
        let server = try await makeServer(sessions: sessions)
        defer { server.stop() }
        let link = try HubLink(server: server, hub: "https://fleet.example.com", token: "thub_host_test")
        let host = LinkHost(owner: link, generation: 0, desk: PairingDesk(server: server), sessions: sessions, registry: nil)
        func codeIsOpen() -> Bool { server.pairingState == .openForMember }
        host.statusChanged(status: .connected(hostId: "mac", hostName: "Demo"))
        await host.members(ids: ["m_1"], administrators: [], confirm: false)
        _ = try await askForPairing(host, member: "m_1").get()

        // The connection drops and comes back with the same roster: nobody is forgotten.
        host.statusChanged(status: .connecting)
        #expect(codeIsOpen())
        host.statusChanged(status: .connected(hostId: "mac", hostName: "Demo"))
        await host.members(ids: ["m_1"], administrators: [], confirm: false)
        #expect(codeIsOpen())
        // The member left the fleet: the code opened for them closes.
        await host.members(ids: ["m_2"], administrators: [], confirm: false)
        #expect(server.pairingState == .closed)
        await link.stop()
        await sessions.endAll()
    }

    @Test(.timeLimit(.minutes(1))) func readsThisMacsLoadWithinAFewSeconds() async throws {
        let load = MacLoad()
        for _ in 0..<150 {
            if let reading = load.latest() {
                #expect((0...100).contains(reading.memoryPercent) && reading.memoryPercent > 0)
                #expect((0...100).contains(reading.cpuPercent))
                return
            }
            try await Task.sleep(for: .milliseconds(100))
        }
        Issue.record("No reading of this Mac's load in 15 seconds")
    }

    @Test func reportsOnlyAdvertisedVirtualFeaturesWithoutOpeningTheDevice() throws {
        var row = FakeBackend.sampleDevices()[1]
        let before = try JSONEncoder().encode(row)
        #expect(try JSONDecoder().decode(DeviceDescriptor.self, from: before).inventoryCapabilities == nil)
        #expect(hubDevice(row, session: nil, start: nil).capabilities == 0)
        let supported: DeviceCapabilities = [.uiTree, .logs, .location]
        row.inventoryCapabilities = supported
        #expect(try JSONDecoder().decode(DeviceDescriptor.self, from: JSONEncoder().encode(row)) == row)
        for phase in [DeviceState.shutdown, .booting, .booted, .shuttingDown] {
            row.state = phase
            #expect(hubDevice(row, session: nil, start: nil).capabilities == supported.rawValue)
        }
        row.kind = .physical
        #expect(hubDevice(row, session: nil, start: nil).capabilities == 0)
    }

    @Test func tellsTheHubWhatWasReadOfADeviceAndNothingElse() throws {
        var row = FakeBackend.sampleDevices()[1]
        row.facts = nil
        // A snapshot from before the facts still reads.
        let before = try JSONEncoder().encode(row)
        #expect(try JSONDecoder().decode(DeviceDescriptor.self, from: before).facts == nil)
        #expect(hubDevice(row, session: nil, start: nil).facts == FfiDeviceFacts())
        row.facts = DeviceFacts(
            deviceType: "pixel_9", maker: "Google", form: .foldable, architectures: ["arm64-v8a"], renderer: "Test renderer")
        let sent = hubDevice(row, session: nil, start: nil).facts
        #expect(sent.deviceType == "pixel_9" && sent.maker == "Google" && sent.form == "foldable")
        #expect(sent.architectures == ["arm64-v8a"] && sent.renderer == "Test renderer" && !sent.metal)
    }

    @Test func offersOnlyDevicesWithAPublicImageAndWhatAllOfThemCanDo() {
        func blueprint(_ runtime: String, _ platform: DevicePlatform, _ capabilities: DeviceCapabilities) -> DeviceBlueprint {
            DeviceBlueprint(
                templateID: "type", runtimeID: runtime, platform: platform, modelName: "Test phone", osVersion: "26.3.1",
                facts: DeviceFacts(deviceType: "type", form: .phone), capabilities: capabilities)
        }
        let runtime = "com.apple.CoreSimulator.SimRuntime.iOS-26-3"
        let found = DeviceMakerBridge.installed([
            blueprint(runtime, .iOS, [.apps, .uiTree]),
            blueprint("system-images/android-35/google_apis/arm64-v8a/", .android, [.apps, .logs]),
            blueprint("system-images/android-35/private/arm64-v8a/", .android, []),
        ])
        #expect(found.offers.map(\.image) == [runtime, "android-35.google_apis.arm64-v8a"])
        #expect(found.offers.map(\.runtime).first == runtime)
        #expect(found.offers.map(\.platform) == ["iOS", "android"])
        #expect(DeviceCapabilities(rawValue: found.capabilities) == .apps)
        // A Mac with both says what each kind can do, so nobody is told less than the device has.
        #expect(DeviceCapabilities(rawValue: found.simulators ?? 0) == [.apps, .uiTree])
        #expect(DeviceCapabilities(rawValue: found.emulators ?? 0) == [.apps, .logs])
        let phones = DeviceMakerBridge.installed([blueprint(runtime, .iOS, [.apps])])
        #expect(phones.simulators != nil && phones.emulators == nil)
        #expect(DeviceMakerBridge.installed([]).capabilities == 0)

        // A model that waits for a system is no offer, and does not change what the offers can do.
        var model = blueprint("", .iOS, [.logs])
        model.osVersion = ""
        model.systems = .init(oldest: "26.0.0")
        let both = DeviceMakerBridge.installed([blueprint(runtime, .iOS, [.apps, .uiTree]), model])
        #expect(both.offers.count == 1)
        #expect(both.models.map(\.minOs) == ["26.0.0"])
        #expect(both.models.map(\.name) == ["Test phone"])
        #expect(DeviceCapabilities(rawValue: both.capabilities) == [.apps, .uiTree])
        #expect(DeviceCapabilities(rawValue: DeviceMakerBridge.installed([model]).capabilities) == .logs)
    }

    @Test func reportsOnlyPublicCatalogImagesOnDisposableGuests() {
        var device = DeviceDescriptor(
            id: DeviceID(rawValue: "test"), name: "Phone", kind: .emulator, platform: .android,
            osVersion: "15", modelName: "Test", state: .shutdown, backendID: "fake"
        )
        func report(_ runtime: String?, singleUse: Bool = true) -> String? {
            device.runtimeID = runtime
            return hubDevice(device, session: nil, start: nil, singleUse: singleUse).workerImage
        }
        let image = "system-images/android-35/google_apis/arm64-v8a/"
        #expect(report(nil) == nil)
        #expect(report(image, singleUse: false) == nil)
        #expect(report(image) == "android-35.google_apis.arm64-v8a")
        for invalid in ["/local/" + image, image + "extra", "system-images/android-35/private/x86_64/",
                        "system-images/android-test/default/x86_64/", "system-images/android-35/default/custom/"] {
            #expect(report(invalid) == nil)
        }
        device.kind = .physical
        #expect(report(image) == nil)
        device.kind = .simulator
        device.platform = .iOS
        let runtime = "com.apple.CoreSimulator.SimRuntime.iOS-27-0"
        #expect(report(image) == nil)
        #expect(report(runtime, singleUse: false) == nil)
        #expect(report(runtime) == runtime)
        #expect(report(runtime + "-1") == runtime + "-1")
        #expect(report(runtime + "-private") == nil)
        #expect(report(runtime + "-") == nil)
    }

    @Test func tellsTheHubEachDevicesModelAndWhyItIsUnavailable() {
        func device(_ state: DeviceState, model: String, reason: String?) -> DeviceDescriptor {
            DeviceDescriptor(
                id: DeviceID(rawValue: "00000000-0000-0000-0000-00000000A001"), name: "Test iPhone",
                kind: .simulator, platform: .iOS, osVersion: "26.0", modelName: model, state: state,
                backendID: "fake", unavailabilityReason: reason
            )
        }
        let off = hubDevice(device(.unavailable, model: "iPhone 17 Pro", reason: "Unlock the device to use it."), session: nil, start: nil)
        #expect(off.model == "iPhone 17 Pro")
        #expect(off.unavailableReason == "Unlock the device to use it.")
        #expect(off.osVersion == "26.0")
        // A reason left over from before is not sent for a device that is usable now, nor an empty one.
        #expect(hubDevice(device(.booted, model: "", reason: "Old reason"), session: nil, start: nil).unavailableReason == nil)
        #expect(hubDevice(device(.unavailable, model: "", reason: " "), session: nil, start: nil).unavailableReason == nil)
        #expect(hubDevice(device(.booted, model: "", reason: nil), session: nil, start: nil).model == nil)
        var running = device(.booted, model: "", reason: nil)
        #expect(hubDevice(running, session: nil, start: nil).serviceTier == nil)
        running.isSlim = true
        #expect(hubDevice(running, session: nil, start: nil).serviceTier == "reduced")
        running.serviceTier = SimulatorServiceTier(.slim, keep: [.contacts])
        #expect(hubDevice(running, session: nil, start: nil).serviceTier == "slim")
        let cleaning = hubDevice(running, session: nil, start: nil, cleanup: "Shutting down")
        #expect(cleaning.state == "unavailable")
        #expect(cleaning.unavailableReason == "Shutting down")
        #expect(cleaning.serviceTier == nil)
        running.state = .shutdown
        #expect(hubDevice(running, session: nil, start: nil).serviceTier == nil)
    }

    @Test func rescanReadsTheBackendsEvenWithoutDeviceUpdates() async throws {
        let backend = FakeBackend()
        let registry = DeviceRegistry(backends: [backend])
        let server = try RemoteControlServer(
            registry: registry, store: MemorySecureStore(), hostName: "Studio Mac", advertises: false,
            browserPort: NWEndpoint.Port(rawValue: 0), webAPIOnly: true
        )
        defer { server.stop() }
        let desk = PairingDesk(server: server)
        #expect(await desk.devices().isEmpty)
        await desk.rescan()
        #expect(await desk.devices().count > 1)
        backend.setDevices([])
        #expect(await desk.devices().count > 1)
        await desk.rescan()
        #expect(await desk.devices().isEmpty)
        #expect(backend.bootOptions.isEmpty)
    }

    @Test func reportsTheServersDevicesInItsOrder() async throws {
        let registry = DeviceRegistry(backends: [FakeBackend()])
        let server = try await makeServer(registry: registry)
        defer { server.stop() }
        server.setDeviceOrder { $0.reversed() }
        let desk = PairingDesk(server: server)
        let devices = await desk.devices()
        #expect(devices.count > 1)
        #expect(devices.map(\.id) == (await registry.devices()).map(\.id).reversed())
    }

    @Test func aMacsTagsGoWithTheKindTheyWereGivenFor() async throws {
        var statement = MacStatement()
        statement.tags = ["ci", "shelf"]
        statement.simulatorTags = ["ios", "ci"]
        statement.emulatorTags = ["droid"]
        #expect(statement.tags(of: .simulator) == ["ci", "ios", "shelf"])
        #expect(statement.tags(of: .emulator) == ["ci", "droid", "shelf"])
        #expect(statement.tags(of: .physical) == ["ci", "shelf"])

        let fixture = Fixture()
        let server = try await makeServer(registry: fixture.registry)
        defer { server.stop() }
        let link = try HubLink(server: server, hub: "https://fleet.example.com", token: "thub_host_test", statement: statement)
        let host = LinkHost(
            owner: link, generation: 0, desk: PairingDesk(server: server), sessions: nil, registry: fixture.registry, statement: statement)
        let devices = await host.devices()
        #expect(devices.count == 3)
        for device in devices {
            #expect(device.tags == (device.id == "FAKE-PHONE" ? ["ci", "shelf"] : ["ci", "ios", "shelf"]))
        }
        let plain = LinkHost(owner: link, generation: 0, desk: PairingDesk(server: server), sessions: nil, registry: fixture.registry)
        #expect(await plain.devices().allSatisfy(\.tags.isEmpty))
        await link.stop()
    }

    @Test func tagsAreShortLowercaseNames() {
        for tag in ["a", "0", "ios-26.3_x", String(repeating: "a", count: 32)] { #expect(MacStatement.isTag(tag), "\(tag)") }
        for tag in ["", "none", "A", "-a", ".a", "a b", "a,b", "é", String(repeating: "a", count: 33)] {
            #expect(!MacStatement.isTag(tag), "\(tag)")
        }
    }

    /// The hub ends the hold of a device that is not listed, so one that stopped by itself stays
    /// listed until its agent has read that it did, in the words the core knows.
    @Test(.timeLimit(.minutes(1)))
    func aHeldDeviceThatStoppedAnswersInTheWordsOfTheCore() async throws {
        let fixture = Fixture()
        await fixture.registry.refresh()
        let sessions = await DeviceSessions.serving(fixture.registry)
        let server = try await makeServer(registry: fixture.registry, sessions: sessions)
        defer { server.stop() }
        let link = try HubLink(server: server, hub: "https://fleet.example.com", token: "thub_host_test", agents: fixture.fleetAgents)
        link.setAllowsAgents(true)
        let host = LinkHost(
            owner: link, generation: 0, desk: PairingDesk(server: server), sessions: sessions, registry: fixture.registry)
        let id = "FAKE-IPHONE"
        try #require(await host.agentAccess(device: id, owner: "worker", request: .claim) == .granted)
        #expect(await host.devices().contains { $0.id == id && $0.state == "booted" })

        fixture.backend.setDevices(FakeBackend.sampleDevices().filter { $0.id.rawValue != id })
        await fixture.registry.refresh()
        let deadline = ContinuousClock.now + .seconds(20)
        while await sessions.stoppedDevices().isEmpty, ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(20))
        }
        #expect(await host.devices().contains { $0.id == id && $0.state == "unavailable" && $0.session != nil })
        let stopped = SessionWording.deviceStopped
        #expect(await host.agentAccess(device: id, owner: "worker", request: .renew) == .refused(message: stopped))
        #expect(await host.agentAccess(device: id, owner: "worker", request: .claim) == .refused(message: stopped))
        #expect(await host.agentAccess(device: id, owner: "worker", request: .beginFlowStart) == .refused(message: stopped))
        #expect(await host.agentStartRefusal(device: id, owner: "worker", restart: false) == stopped)

        await host.releaseAgent(device: id, owner: "worker")
        #expect(await !host.devices().contains { $0.id == id })
        await link.stop()
        await sessions.endAll()
    }

    /// The hub hears only of what the Mac offers.
    @Test func aHiddenDeviceIsNotReportedToTheHub() async throws {
        let registry = DeviceRegistry(backends: [FakeBackend()], offer: DeviceOffer(devices: ["Fake iPad"]))
        let server = try await makeServer(registry: registry)
        defer { server.stop() }
        let link = try HubLink(server: server, hub: "https://fleet.example.com", token: "thub_host_test")
        let host = LinkHost(owner: link, generation: 0, desk: PairingDesk(server: server), sessions: nil, registry: registry)
        #expect(await host.devices().map(\.id) == ["FAKE-IPAD"])
        await link.stop()
    }
}

private final class KnownSave: FfiDeviceSave, @unchecked Sendable {
    private let state = Mutex((accepts: true, steps: [String]()))
    var steps: [String] { state.withLock { $0.steps } }
    var accepts: Bool {
        get { state.withLock { $0.accepts } }
        set { state.withLock { $0.accepts = newValue } }
    }

    init() { super.init(noHandle: NoHandle()) }
    required init(unsafeFromHandle handle: UInt64) { super.init(unsafeFromHandle: handle) }

    override func accept() -> Bool {
        state.withLock { $0.steps.append("accept"); return $0.accepts }
    }
    override func ready() -> Bool {
        state.withLock { $0.steps.append("ready") }
        return true
    }
    override func fail(why: FfiSaveFailure) -> Bool {
        state.withLock { $0.steps.append("fail") }
        return true
    }
}

/// Fails once and then says the device is back.
private final class KnownRestore: FfiHoldRestore, @unchecked Sendable {
    private let count = Mutex(0)
    var runs: Int { count.withLock { $0 } }

    init() { super.init(noHandle: NoHandle()) }
    required init(unsafeFromHandle handle: UInt64) { super.init(unsafeFromHandle: handle) }

    override func run() async -> Bool {
        count.withLock { $0 += 1; return $0 > 1 }
    }

    override func kind() -> String { "holdChanges" }
}

/// Keeps how the screen it was opened for ended and what it looks like.
private final class KnownSink: FfiScreenSink, @unchecked Sendable {
    private struct Seen { var formats: [FfiScreenFormat] = []; var keyframes: [Bool] = []; var ends: [FfiScreenEnd] = [] }
    private let seen = Mutex(Seen())
    var formats: [FfiScreenFormat] { seen.withLock { $0.formats } }
    var keyframes: [Bool] { seen.withLock { $0.keyframes } }
    var ends: [FfiScreenEnd] { seen.withLock { $0.ends } }

    init() { super.init(noHandle: NoHandle()) }
    required init(unsafeFromHandle handle: UInt64) { super.init(unsafeFromHandle: handle) }

    override func format(format: FfiScreenFormat) { seen.withLock { $0.formats.append(format) } }
    override func orientation(orientation: String) {}
    override func picture(keyframe: Bool, micros: UInt64, data: Data) { seen.withLock { $0.keyframes.append(keyframe) } }
    override func end(reason: FfiScreenEnd) { seen.withLock { $0.ends.append(reason) } }
    override func queuedBytes() -> UInt64 { 0 }
}

private struct KnownPorts: DevicePorts {
    func simulator(_ id: String, owns localPort: UInt16, to remotePort: UInt16?, ipv6: Bool) async -> Bool {
        id == "phone" && localPort == 8081 && remotePort == 50000 && ipv6
    }
    func reserves(_ port: UInt16) -> Bool { port == 5037 }
    func adbPort(of id: String) async -> UInt16? { id == "emulator" ? 5555 : nil }
    func adbSign(_ token: Data, for id: String) async -> Data? { id == "emulator" ? Data(token.reversed()) : nil }
}
