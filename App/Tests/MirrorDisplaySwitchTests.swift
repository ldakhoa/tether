import AppKit
import SwiftUI
import Testing
import TetherCore
import TetherCoreTesting
@testable import Tether

/// A real iPhone's mirror changes displays when its cable goes in (screenshots to the live USB
/// stream) or comes out. The window shows whichever display the session reports now.
@MainActor
struct MirrorDisplaySwitchTests {
    @Test func slowMirrorRatesDoNotRoundDownToZero() {
        #expect(SessionCard.frameRateLabel(0.6) == 0.6.formatted(.number.precision(.fractionLength(1))) + " fps")
        #expect(SessionCard.frameRateLabel(0.04) == "<0.1 fps")
        #expect(SessionCard.frameRateLabel(0) == "0 fps")
        #expect(SessionCard.frameRateLabel(59.98) == "60 fps")
    }

    @Test func audioPlaysOnlyWhileTheMacShowsTheMirror() async throws {
        let device = DeviceDescriptor(
            id: "PHONE", name: "Test iPhone", kind: .physical, platform: .iOS, osVersion: "27.0",
            modelName: "iPhone", state: .booted, backendID: "fake", connection: .usb)
        let registry = DeviceRegistry(backends: [FakeBackend(devices: [device])])
        _ = await registry.refresh()
        let session = try #require(try await registry.session(for: device.id) as? FakeSession)
        let mirror = MirrorModel(device: device, registry: registry)
        mirror.connect()
        try await waitUntil { mirror.phase == .live }
        #expect(!session.previewsAudio)
        mirror.addViewer()
        mirror.addViewer()
        mirror.removeViewer()
        #expect(session.previewsAudio)
        mirror.removeViewer()
        #expect(!session.previewsAudio)
        mirror.addViewer()
        #expect(session.previewsAudio)
        mirror.stopMirroring()
        #expect(!session.previewsAudio)
        mirror.connect()
        try await waitUntil { mirror.phase == .live }
        #expect(session.previewsAudio)
        mirror.removeViewer()
    }

    @Test func aMirrorOverUSBFollowsItsSettingWhileItIsOpen() async throws {
        let device = DeviceDescriptor(
            id: "PHONE", name: "Test iPhone", kind: .physical, platform: .iOS, osVersion: "27.0",
            modelName: "iPhone", state: .booted, backendID: "fake", connection: .usb)
        let registry = DeviceRegistry(backends: [FakeBackend(devices: [device])])
        _ = await registry.refresh()
        let session = try #require(try await registry.session(for: device.id) as? FakeSession)
        @MainActor final class Setting { var value = USBMirrorPreference.sharpestPicture }
        let setting = Setting()
        let mirror = MirrorModel(device: device, registry: registry, usbMirror: { setting.value })
        mirror.connect()
        try await waitUntil { mirror.phase == .live }
        mirror.addViewer()
        #expect(session.previewsAudio && !session.prefersAudio)
        setting.value = .withSound
        #expect(!session.prefersAudio)
        mirror.applyUSBMirrorPreference()
        #expect(session.previewsAudio && session.prefersAudio)
        mirror.removeViewer()
        #expect(!session.previewsAudio && !session.prefersAudio)
        // Nobody looks: the setting must not make this Mac play the device's sound.
        mirror.applyUSBMirrorPreference()
        #expect(!session.previewsAudio && !session.prefersAudio)
        mirror.addViewer()
        #expect(session.previewsAudio && session.prefersAudio)
        setting.value = .sharpestPicture
        mirror.applyUSBMirrorPreference()
        #expect(session.previewsAudio && !session.prefersAudio)
        mirror.removeViewer()
    }

    /// An agent on the same device must look again: see `PersonInput`.
    @Test func typingFromTheSheetCountsAsThePersonsInput() async throws {
        let device = DeviceDescriptor(
            id: "TEST-SHEET-TYPING", name: "Test iPhone", kind: .simulator, platform: .iOS, osVersion: "27.0",
            modelName: "iPhone", state: .booted, backendID: "fake")
        let registry = DeviceRegistry(backends: [FakeBackend(devices: [device])])
        _ = await registry.refresh()
        let mirror = MirrorModel(device: device, registry: registry)
        mirror.addViewer()
        defer { mirror.removeViewer() }
        try await waitUntil { mirror.phase == .live }
        let counted = PersonInput.shared.count(for: device.id)
        #expect(await mirror.typeText("test") == nil)
        #expect(PersonInput.shared.count(for: device.id) == counted + 1)
    }

    @Test func wakingAllowsTouchOnlyAfterAFreshLockScreenAndResumesOnUnlock() async throws {
        let device = DeviceDescriptor(
            id: "PHONE", name: "Test iPhone", kind: .physical, platform: .iOS, osVersion: "27.0",
            modelName: "iPhone", state: .booted, backendID: "fake", connection: .usb)
        let registry = DeviceRegistry(backends: [FakeBackend(devices: [device])])
        _ = await registry.refresh()
        let session = try #require(try await registry.session(for: device.id) as? FakeSession)
        let mirror = MirrorModel(device: device, registry: registry)
        mirror.addViewer()
        mirror.addViewer()
        defer { mirror.removeViewer() }
        try await waitUntil { mirror.phase == .live }
        mirror.removeViewer()
        let point = CGPoint(x: 24, y: 92)
        mirror.send(.touch(.began, point))
        try await waitUntil { session.events.contains(.touch(.began, point)) }
        session.screenStates.send(.asleep(locked: true))
        try await waitUntil { mirror.canWake }
        #expect(mirror.hidesScreen)
        #expect(!mirror.canType)
        #expect(mirror.canCaptureScreen)
        #expect(DeviceCanvasItemOverlay.hasContent(device: device, mirror: mirror))
        mirror.send(.touch(.cancelled, point))
        mirror.send(.touch(.began, point))
        mirror.send(.touch(.ended, point))
        mirror.send(.key(HIDKey(4), .down))
        mirror.send(.text("test"))
        #expect(await mirror.typeText("test") != nil)
        mirror.wake()
        try await waitUntil { session.events.contains(.button(.home)) }
        #expect(session.events == [.touch(.began, point), .touch(.cancelled, point), .button(.home)])
        session.screenStates.send(.locked)
        try await waitUntil { mirror.screenState == .locked }
        #expect(!mirror.canWake)
        mirror.wake()
        mirror.send(.touches([TouchPoint(phase: .began, location: point)]))
        #expect(mirror.hidesScreen)
        session.fakeDisplay.render(touch: nil)
        try await waitUntil { mirror.lockPicture == .live }
        #expect(!mirror.hidesScreen)
        #expect(!mirror.canType)
        #expect(mirror.unlockSession == nil)
        mirror.send(.text("test"))
        mirror.send(.key(HIDKey(4), .down))
        #expect(await mirror.typeText("test") != nil)
        mirror.send(.touch(.began, point))
        mirror.send(.touch(.ended, point))
        try await waitUntil { session.events.last == .touch(.ended, point) }
        #expect(session.events.count == 5)
        session.screenStates.send(.available)
        try await waitUntil { mirror.screenState == .available }
        #expect(mirror.lockPicture == nil)
        #expect(!DeviceCanvasItemOverlay.hasContent(device: device, mirror: mirror))
        #expect(mirror.canType)
        #expect(mirror.display === session.fakeDisplay)
        mirror.send(.key(HIDKey(4), .down))
        try await waitUntil { session.events.last == .key(HIDKey(4), .down) }
        #expect(session.events.count == 6)
        mirror.stopMirroring()
        session.screenStates.send(.locked)
        #expect(mirror.screenState == .available)
        #expect(!mirror.canWake)
    }

    @Test func aHiddenMirrorClearsTheOldPictureAndWaitsForANewFrame() async throws {
        let display = FakeDisplay(pixelSize: CGSize(width: 120, height: 240), scale: 1)
        let view = MirrorNSView(frame: CGRect(x: 0, y: 0, width: 180, height: 360))
        defer { view.stop() }
        view.show(display)
        view.layoutSubtreeIfNeeded()
        func hasPicture(_ layer: CALayer) -> Bool {
            if layer.contents != nil { return true }
            return layer.sublayers?.contains(where: hasPicture) == true
        }
        let root = try #require(view.layer)
        try await waitUntil { hasPicture(root) }
        view.configure(.init(hidesScreen: true))
        #expect(!hasPicture(root))
        display.render(touch: nil)
        try await Task.sleep(for: .milliseconds(30))
        #expect(!hasPicture(root))
        view.configure(.init())
        #expect(!hasPicture(root))
        display.render(touch: nil)
        try await waitUntil { hasPicture(root) }
        view.configure(.init(hidesScreen: true))
        let fallback = FakeDisplay(pixelSize: display.info.pixelSize, scale: 1)
        let still = try #require(fallback.latestFrame?.surface)
        view.configure(.init(lockPicture: .still(still)))
        #expect(hasPicture(root))
        view.configure(.init(hidesScreen: true))
        #expect(!hasPicture(root))
        view.configure(.init(lockPicture: .live))
        #expect(hasPicture(root))
    }

    @Test func theMirrorFollowsADisplaySwitchOnADeviceThatDoesNotFold() async throws {
        let device = DeviceDescriptor(
            id: "00000000-0000-0000-0000-00000000A001", name: "Test iPhone", kind: .physical, platform: .iOS, osVersion: "27.0",
            modelName: "iPhone", state: .booted, backendID: "test", connection: .wifi)
        let registry = DeviceRegistry(backends: [FakeBackend(id: "test", devices: [device])])
        _ = await registry.refresh()
        let session = try #require(try await registry.session(for: device.id) as? FakeSession)
        session.makeDisplaySwitchable()
        let mirror = MirrorModel(device: device, registry: registry)
        mirror.connect()
        try await waitUntil { mirror.phase == .live }
        #expect(mirror.display === session.fakeDisplay)

        let live = FakeDisplay(pixelSize: CGSize(width: 804, height: 1748), scale: 2)
        session.switchDisplay(to: live)
        try await waitUntil { mirror.display === live }
        #expect(mirror.capabilities == session.capabilities)
        #expect(mirror.phase == .live)
    }

    /// The mirror of a device on USB or Wi-Fi starts with screenshots and goes over to the device's
    /// own stream in the same display. The inspector must not keep the first answer.
    @Test func theInspectorFollowsTheSourceOfARealDevicesPicture() async throws {
        let device = DeviceDescriptor(
            id: "00000000-0000-0000-0000-00000000A001", name: "Test iPhone", kind: .physical, platform: .iOS, osVersion: "27.0",
            modelName: "iPhone", state: .booted, backendID: "test", connection: .usb)
        let registry = DeviceRegistry(backends: [FakeBackend(id: "test", devices: [device])])
        _ = await registry.refresh()
        let session = try #require(try await registry.session(for: device.id) as? FakeSession)
        session.setMirrorSource("Screenshots · USB")
        let mirror = MirrorModel(device: device, registry: registry)
        mirror.connect()
        try await waitUntil { mirror.phase == .live }

        let hosting = NSHostingView(rootView: SessionCard(mirror: mirror))
        hosting.frame = NSRect(x: 0, y: 0, width: 320, height: 400)
        let window = NSWindow(contentRect: hosting.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = hosting
        defer { window.contentView = nil }
        hosting.layoutSubtreeIfNeeded()
        try await waitUntil { session.mirrorSourceReads.contains("Screenshots · USB") }
        session.setMirrorSource("HEVC · 60 fps · USB")
        try await waitUntil { session.mirrorSourceReads.last == "HEVC · 60 fps · USB" }
    }

    private func waitUntil(_ condition: () -> Bool) async throws {
        for _ in 0..<300 where !condition() {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(condition())
    }
}
