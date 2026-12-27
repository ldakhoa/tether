import Foundation
import Network
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
import TetherHost
import TetherRemoteHost
import TetherRemoteKit
@testable import Tether
@testable import TetherRemoteClient

@Suite(.timeLimit(.minutes(1)))
struct FleetUSBTests {
    private static func phone(_ id: DeviceID = "TEST-PHONE", platform: DevicePlatform = .iOS) -> DeviceDescriptor {
        DeviceDescriptor(
            id: id, name: "Private Name", kind: .physical, platform: platform, osVersion: "18.0",
            modelName: "Test Model", state: .booted, backendID: "fake", connection: .usb, serialNumber: "PRIVATE-SERIAL"
        )
    }

    private struct Fixture {
        let backend: FakeBackend
        let local: DeviceRegistry
        let usb: FleetUSBDevices
        let fleet: DeviceRegistry
        let sessions: DeviceSessions

        init(_ devices: [DeviceDescriptor]) async {
            backend = FakeBackend(devices: devices) { FakeSession(device: $0, pixelSize: CGSize(width: 360, height: 720), scale: 2) }
            local = DeviceRegistry(backends: [backend])
            await local.refresh()
            usb = FleetUSBDevices(registry: local)
            await local.observeLifecycle(usb)
            fleet = DeviceRegistry(backends: [usb])
            await fleet.start()
            await fleet.refresh()
            sessions = await DeviceSessions.serving(fleet, deviceScope: usb.scope)
            usb.bind(to: fleet, sessions: sessions)
        }

        func replace(_ devices: [DeviceDescriptor]) async {
            backend.setDevices(devices)
            await local.refresh()
        }

        func share() async throws -> DeviceID {
            let choice = try #require(usb.choices.first)
            try #require(usb.share(choice))
            let devices = await fleet.refresh()
            return try #require(devices.first?.id)
        }
    }

    /// A simulator that was not chosen is as private as a real device, and sharing a real device
    /// does not depend on the list.
    @Test func onlyChosenSimulatorsAreShared() async throws {
        let backend = FakeBackend(devices: FakeBackend.sampleDevices() + [Self.phone()]) {
            FakeSession(device: $0, pixelSize: CGSize(width: 360, height: 720), scale: 2)
        }
        let local = DeviceRegistry(backends: [backend])
        await local.refresh()
        let offer = DeviceOffer(devices: ["FAKE-IPHONE"], leavesRealDevicesOut: true)
        let usb = FleetUSBDevices(registry: local, offer: offer)
        await local.observeLifecycle(usb)
        #expect(usb.scope("FAKE-IPHONE") == .full)
        #expect(usb.scope("FAKE-IPAD") == .unavailable)
        #expect(usb.remoteID(for: "FAKE-IPAD") == nil)

        try #require(usb.share(try #require(usb.choices.first)))
        let fleet = DeviceRegistry(backends: [backend, usb], offer: offer)
        await fleet.refresh()
        let alias = try #require(usb.remoteID(for: "TEST-PHONE"))
        let listed = await fleet.devices().map(\.id.rawValue)
        #expect(listed.contains("FAKE-IPHONE") && listed.contains(alias))
        #expect(!listed.contains("FAKE-IPAD"))
        await #expect(throws: (any Error).self) { try await fleet.boot("FAKE-IPAD") }
        await #expect(throws: (any Error).self) {
            _ = try await fleet.cloneSimulator("FAKE-IPHONE", name: "Another")
        }
    }

    @Test func onlyUnambiguousReadyUSBHardwareIsOffered() async throws {
        var wireless = Self.phone("WIRELESS")
        wireless.connection = .wifi
        var unknown = Self.phone("UNKNOWN")
        unknown.connection = nil
        var untrusted = Self.phone("UNTRUSTED")
        untrusted.state = .unavailable
        var unpaired = Self.phone("UNPAIRED")
        unpaired.unavailabilityReason = DeviceDescriptor.notPairedReason
        let phone = Self.phone()
        let ignored = [wireless, unknown, untrusted, unpaired, Self.phone("WATCH", platform: .watchOS), Self.phone(" ")]
        let fixture = await Fixture(FakeBackend.sampleDevices() + ignored + [phone])
        #expect(fixture.usb.choices.map(\.device) == [phone])
        #expect(await fixture.usb.devices().isEmpty)
        #expect(fixture.usb.scope("FAKE-IPHONE") == .full)
        #expect(fixture.usb.scope(phone.id.rawValue) == .unavailable)
        let pending = try #require(fixture.usb.choices.first)
        await fixture.replace([phone, Self.phone("test-phone")])
        #expect(fixture.usb.choices.isEmpty)
        await fixture.replace([phone])
        #expect(!fixture.usb.share(pending))
        let alias = try await fixture.share()
        await fixture.replace([phone, Self.phone(" TEST-PHONE ")])
        #expect(fixture.usb.scope(alias.rawValue) == .unavailable)
        #expect(await fixture.usb.devices().isEmpty)
    }

    @Test(arguments: [DevicePlatform.iOS, .iPadOS, .android])
    func liveInputAndScreenOnlyWhileShared(_ platform: DevicePlatform) async throws {
        let phone = Self.phone(platform: platform)
        let fixture = await Fixture([phone])
        let alias = try await fixture.share()
        let shared = try #require(fixture.usb.choices.first)
        #expect(alias != phone.id)
        #expect(!fixture.usb.share(shared))
        let session = try await fixture.fleet.session(for: alias)
        #expect(session.device.id == alias)
        #expect(session.device.serialNumber == nil)
        #expect(session.device.name == phone.modelName)
        #expect(session.device.kind == .physical && session.device.platform == platform)
        #expect(session.capabilities == [.display, .keyboard, .touch, .multiTouch, .hardwareButtons, .rotation])
        #expect(session.makeSoundCapture() == nil)
        await #expect(throws: DeviceError.self) { try await session.installedApps() }
        await #expect(throws: DeviceError.self) { try await session.uiTree() }
        await #expect(throws: DeviceError.self) { try await session.addMedia([]) }
        await #expect(throws: DeviceError.self) { try await session.clipboardText() }
        await #expect(throws: RemoteToolRefusal.self) { try await AgentToolRunner.checkFleetDevice(alias.rawValue, in: fixture.local) }
        await #expect(throws: RemoteToolRefusal.self) { try await AgentToolRunner.checkFleetDevice(phone.id.rawValue, in: fixture.local) }
        await #expect(throws: DeviceError.self) { try await fixture.fleet.session(for: phone.id) }
        let local = try #require(fixture.backend.fakeSession(for: phone.id))
        let display = try #require(session.display)
        #expect(session.display === display)
        #expect(try await session.screenshot().pixelSize == display.info.pixelSize)
        let center = CGPoint(x: 90, y: 180)
        try await session.sendLiveTouches([TouchPoint(phase: .began, location: center)])
        try await session.sendLiveTouches([TouchPoint(phase: .ended, location: center)])
        try await session.pressButton(.home)
        try await session.press(Keystroke(key: .returnKey))
        try await session.typeText("test")
        #expect(local.events.contains(.touch(.began, center)))
        #expect(local.events.contains(.button(.home)))
        #expect(local.events.contains(.key(.returnKey, .down)))
        local.refuseInput(.operationFailed("Error on PRIVATE-SERIAL"))
        do {
            try await session.pressButton(.home)
            Issue.record("Input should be refused")
        } catch {
            #expect(!error.localizedDescription.contains("PRIVATE-SERIAL"))
        }
        local.refuseInput(nil)
        let before = local.events
        var frames = display.frames().makeAsyncIterator()
        #expect(await frames.next() != nil)
        fixture.usb.unshare(shared)
        #expect(session.display == nil && display.latestFrame == nil)
        local.shownDisplay.render(touch: center)
        #expect(await frames.next() == nil)
        await #expect(throws: RemoteRefusal.self) { try await session.screenshot() }
        await #expect(throws: RemoteRefusal.self) { try await session.typeText("no") }
        await #expect(throws: RemoteRefusal.self) { try await session.pressButton(.home) }
        await #expect(throws: RemoteRefusal.self) { try await session.sendLiveTouches([TouchPoint(phase: .began, location: center)]) }
        #expect(local.events == before)
        #expect(!local.isInvalidated)
        #expect(try await fixture.local.session(for: phone.id) === local)
        let next = try await fixture.share()
        #expect(next != alias)
        await #expect(throws: RemoteRefusal.self) { try await fixture.usb.openSession(for: alias) }
        await #expect(throws: RemoteRefusal.self) { try await session.screenshot() }
        #expect(try await fixture.fleet.session(for: next).display != nil)
        fixture.usb.reset()
    }

    @Test func removalAndTransportChangesInvalidateOnlyTheAffectedGrant() async throws {
        let phone = Self.phone()
        var other = Self.phone("ANDROID", platform: .android)
        other.modelName = other.id.rawValue
        let fixture = await Fixture([phone, other])
        let first = try await fixture.share()
        let current = try await fixture.fleet.session(for: first)
        let second = try #require(fixture.usb.choices.last)
        #expect(fixture.usb.share(second))
        let android = try #require(await fixture.usb.devices().last)
        #expect(android.name == "USB Device")
        var wireless = phone
        wireless.connection = .wifi
        await fixture.replace([wireless, other])
        await fixture.replace([phone, other])
        #expect(await fixture.usb.devices() == [android])
        #expect(current.display == nil)
        #expect(fixture.usb.scope(first.rawValue) == .unavailable)
        #expect(fixture.usb.scope(android.id.rawValue) == .screenAndInput)
        let renewed = try await fixture.share()
        #expect(renewed != first)
        await fixture.local.closeSession(for: phone.id)
        #expect(await fixture.usb.devices() == [android])
        await fixture.replace([])
        await fixture.replace([phone, other])
        #expect(await fixture.usb.devices().isEmpty)
        #expect(!fixture.usb.share(second))
    }

    private final class DelayedDevice: DeviceBackend, DeviceSession {
        let id = "fake"
        let displayName = "Test USB device"
        let device = FleetUSBTests.phone()
        let capabilities: DeviceCapabilities = [.display]
        let started = AsyncStream<Void>.makeStream()
        let resume = AsyncStream<Void>.makeStream()

        func devices() async throws -> [DeviceDescriptor] { [device] }
        func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { AsyncStream { $0.finish() } }

        private func wait() async {
            started.continuation.yield(())
            for await _ in resume.stream { break }
        }

        func openSession(for id: DeviceID) async throws -> any DeviceSession {
            await wait()
            return self
        }

        func screenshot() async throws -> Screenshot {
            await wait()
            return try await FakeSession(device: device, pixelSize: CGSize(width: 360, height: 720)).screenshot()
        }
    }

    @Test(arguments: [true, false])
    func aLateOpenOrScreenshotDoesNotSurviveReplacement(revokeWhileOpening: Bool) async throws {
        let backend = DelayedDevice()
        let local = DeviceRegistry(backends: [backend])
        await local.refresh()
        let usb = FleetUSBDevices(registry: local)
        await local.observeLifecycle(usb)
        #expect(usb.share(try #require(usb.choices.first)))
        let first = try #require(await usb.devices().first?.id)
        var events = backend.started.stream.makeAsyncIterator()
        let operation = Task {
            let session = try await usb.openSession(for: first)
            if !revokeWhileOpening { _ = try await session.screenshot() }
        }
        _ = await events.next()
        if !revokeWhileOpening {
            backend.resume.continuation.yield(())
            _ = await events.next()
        }
        usb.reset()
        #expect(usb.share(try #require(usb.choices.first)))
        backend.resume.continuation.finish()
        await #expect(throws: RemoteRefusal.self) { try await operation.value }
        let replacement = try #require(await usb.devices().first?.id)
        #expect(replacement != first)
        #expect(try await usb.openSession(for: replacement).device.id == replacement)
        usb.reset()
    }

    @Test func cachedLocalSessionCannotCrossDeviceIdentities() async throws {
        let original = Self.phone()
        let fixture = await Fixture([original])
        _ = try await fixture.local.session(for: original.id)
        let alias = try await fixture.share()
        var replacement = original
        replacement.serialNumber = "SECOND-SERIAL"
        await fixture.replace([replacement])
        #expect(fixture.usb.scope(alias.rawValue) == .unavailable)
        let next = try await fixture.share()
        await #expect(throws: RemoteRefusal.self) { try await fixture.usb.openSession(for: next) }
        await fixture.local.closeSession(for: original.id)
        #expect(await fixture.usb.devices().isEmpty)
        let reopened = try await fixture.share()
        #expect(try await fixture.usb.openSession(for: reopened).display != nil)
        fixture.usb.reset()
    }

    @Test func staleOrInventedIDsCannotHoldTheDevice() async throws {
        let phone = Self.phone()
        let fixture = await Fixture([phone])
        let alias = try await fixture.share().rawValue
        let member = UUID()
        let sessions = fixture.sessions
        await sessions.connect(member, person: .member(id: "member", name: "Test Member"), listener: SessionListener())
        // The registry delivers its snapshot to DeviceSessions asynchronously.
        // Send one show only once the alias is actually registered there.
        for _ in 0..<100 where await sessions.deviceName(alias) != phone.modelName {
            try await Task.sleep(for: .milliseconds(10))
        }
        try #require(await sessions.deviceName(alias) == phone.modelName)
        await sessions.show(member, devices: [phone.id.rawValue, "unknown", alias])
        #expect(await sessions.states().map(\.deviceID) == [alias])
        fixture.usb.reset()
        for _ in 0..<100 where await sessions.state(of: alias) != nil { try await Task.sleep(for: .milliseconds(10)) }
        #expect(await sessions.states().isEmpty)
        for invalid in [phone.id.rawValue, "unknown", alias] {
            #expect(await sessions.open(member, invalid, for: .control) == .notHeld)
            #expect(await sessions.takeOver(member, invalid) == .notHeld)
            #expect(await sessions.agentCall(invalid) == .notHeld)
        }
        #expect(await sessions.states().isEmpty)
    }

    @Test @MainActor func recentOrderDoesNotSaveTemporaryIDs() async throws {
        let fixture = await Fixture([Self.phone()])
        let alias = try await fixture.share()
        let sidebar = DeviceListModel(registry: fixture.local, store: nil)
        let virtual = FakeBackend.sampleDevices()[0]
        let list = await fixture.usb.devices() + [virtual]
        #expect(Set(sidebar.inRecentOrder(list).map(\.id)) == [virtual.id, alias])
        #expect(Set(sidebar.lastUsed.keys) == [virtual.id])
        fixture.usb.reset()
    }

    @Test @MainActor func pairedBrowserLosesTheStreamAndCannotReuseTheAlias() async throws {
        let phone = Self.phone()
        let fixture = await Fixture([phone])
        let server = try RemoteControlServer(
            registry: fixture.fleet, store: MemorySecureStore(), hostName: "Test Mac", port: .any, advertises: false,
            browserPort: .any, deviceSessions: fixture.sessions
        )
        try await server.start()
        defer { server.stop() }
        let link = try server.beginBrowserPairing().url
        let port = try #require(link.port.flatMap { UInt16(exactly: $0) })
        let credentials = try ClientCredentials(store: MemorySecureStore(), deviceName: "Test Browser")
        let browser = try await RemoteSession.open(
            endpoint: .hostPort(host: "127.0.0.1", port: try #require(NWEndpoint.Port(rawValue: port))),
            connection: try RemoteClientConnection.pair(config: credentials.config, code: String(try #require(link.fragment).dropFirst(5))),
            credentials: credentials, timeout: .seconds(10), channel: RemoteBrowserLiveServerTests.webSocketChannel(port: port)
        )
        defer { browser.close() }
        var updates = browser.deviceUpdates().makeAsyncIterator()
        #expect(await updates.next()?.isEmpty == true)
        let alias = try await fixture.share().rawValue
        var listed = await updates.next() ?? []
        while listed.isEmpty, let next = await updates.next() { listed = next }
        #expect(listed.map(\.id) == [alias])
        #expect(listed.first?.canBoot == false)
        let restricted = RemoteSessionError.failed(RemoteError(
            code: .unsupported, message: "The Mac does not allow this action on this device."
        ))
        await #expect(throws: restricted) { try await browser.boot(alias) }
        await #expect(throws: restricted) { try await browser.shutdown(alias) }
        await #expect(throws: restricted) { try await browser.callTool("flow_step", on: alias) }
        await #expect(throws: restricted) { try await browser.callTool("list_apps", on: alias) }
        let appUpload = try await browser.core.request { @Sendable requestID in
            .appUploadChunk(requestId: requestID, deviceId: alias, fileName: "Test.ipa", offset: 0, totalBytes: 32, data: Data([80]))
        }
        let mediaUpload = try await browser.core.request { @Sendable requestID in
            .mediaUploadChunk(requestId: requestID, deviceId: alias, fileExtension: "png", offset: 0, totalBytes: 32, data: Data([137]))
        }
        for reply in [appUpload, mediaUpload] {
            guard case .failed(let error) = reply else {
                Issue.record("A screen-only grant must reject uploads before accepting the first chunk.")
                continue
            }
            #expect(RemoteSessionError.failed(error) == restricted)
        }
        #expect(await fixture.sessions.states().isEmpty)
        await #expect(throws: (any Error).self) { try await browser.screenshot(of: phone.id.rawValue) }
        let stream = try await browser.startStream(deviceID: alias, maxFPS: 30)
        var events = stream.events.makeAsyncIterator()
        var decoded = false
        while let event = await events.next() {
            if case .frame(let frame) = event {
                let image = try #require(try VideoDecoder().decode(frame))
                #expect(image.width == 360 && image.height == 720)
                stream.didDisplay(frame)
                decoded = true
                break
            }
        }
        #expect(decoded)
        browser.press(.home, on: alias)
        #expect(try await !browser.screenshot(of: alias).png.isEmpty)
        let local = try #require(fixture.backend.fakeSession(for: phone.id))
        #expect(local.events.contains(.button(.home)))
        await fixture.replace([])
        var ended = false
        while let event = await events.next() {
            if case .ended = event { ended = true; break }
        }
        #expect(ended)
        var after = await updates.next()
        while after?.isEmpty == false { after = await updates.next() }
        #expect(after?.isEmpty == true)
        await fixture.replace([phone])
        let next = try await fixture.share().rawValue
        #expect(next != alias)
        await #expect(throws: (any Error).self) { try await browser.screenshot(of: alias) }
        #expect(try await !browser.screenshot(of: next).png.isEmpty)
        // An unplug retires the underlying registration. Reconnecting the same
        // hardware must never let the old browser session control its replacement.
        let replacement = try #require(fixture.backend.fakeSession(for: phone.id))
        #expect(local.isInvalidated)
        #expect(replacement !== local)
        #expect(!replacement.isInvalidated)
        #expect(replacement.events.isEmpty)
        fixture.usb.reset()
    }
}
