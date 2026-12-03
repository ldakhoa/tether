import Foundation
import Testing
import TetherRemoteHost
@testable import Tether

private func scratchDefaults() -> UserDefaults {
    let name = "RemoteModelTests-\(UUID().uuidString)"
    let defaults = UserDefaults(suiteName: name)!
    defaults.removePersistentDomain(forName: name)
    return defaults
}

/// Waits for the model's tasks to deliver, up to two seconds.
@MainActor
private func eventually(_ condition: () -> Bool) async -> Bool {
    for _ in 0..<200 {
        if condition() { return true }
        try? await Task.sleep(for: .milliseconds(10))
    }
    return condition()
}

@MainActor
struct RemoteModelTests {
    @Test func offByDefaultAndReadsNothingAtLaunch() async {
        let fake = FakeRemoteControl(loadError: "should not be read")
        let model = RemoteModel(service: fake, store: scratchDefaults())
        model.start()
        #expect(!model.isEnabled)
        #expect(model.statusText == "Off")
        #expect(model.health == .off)
        #expect(model.failure == nil)
    }

    @Test func theSwitchStartsAndStopsAtOnceAndIsRemembered() async {
        let defaults = scratchDefaults()
        let fake = FakeRemoteControl.demo()
        let model = RemoteModel(service: fake, store: defaults)
        model.setEnabled(true)
        #expect(await eventually { model.status.isRunning })
        #expect(model.statusText == "Listening on port \(FakeRemoteControl.demoPort) · Studio iPad connected")
        #expect(model.health == .ok)
        #expect(defaults.bool(forKey: Preferences.remoteControlEnabled))

        // The next launch turns it back on.
        let next = RemoteModel(service: FakeRemoteControl(), store: defaults)
        #expect(next.isEnabled)

        model.setEnabled(false)
        #expect(await eventually { model.status == .stopped })
        #expect(model.statusText == "Off")
        #expect(!defaults.bool(forKey: Preferences.remoteControlEnabled))
    }

    @Test func theDemoRemembersNothing() {
        let model = RemoteModel(service: FakeRemoteControl(), store: nil, enabled: true)
        #expect(model.isEnabled)
        model.setEnabled(false)
        #expect(!RemoteModel(service: FakeRemoteControl(), store: nil).isEnabled)
    }

    @Test func listsThePairedDevices() async {
        let model = RemoteModel(service: FakeRemoteControl.demo(), store: nil)
        model.load()
        #expect(model.clients.map(\.name) == ["Studio iPad", "Test iPhone"])
        #expect(model.connectedNames.isEmpty)
    }

    @Test func showsWhyItFailed() async {
        let model = RemoteModel(service: FakeRemoteControl(startError: "port in use"), store: nil)
        model.setEnabled(true)
        #expect(await eventually { model.health == .failed })
        #expect(model.statusText.contains("port in use"))

        let locked = RemoteModel(service: FakeRemoteControl(loadError: "Keychain locked"), store: nil)
        locked.load()
        #expect(locked.statusText == "Keychain locked")
        #expect(locked.health == .failed)
    }

    @Test func pairingShowsACodeAndClosesWhenADevicePairs() async {
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: nil)
        model.setEnabled(true)
        model.beginPairing()
        #expect(model.isPairing)
        #expect(await eventually {
            if case .open(let code, let uri, _, _) = model.pairing { return code == FakeRemoteControl.demoCode && uri.hasPrefix("tether-remote://pair?") }
            return false
        })

        fake.completePairing(name: "Bench iPad", id: "bench")
        #expect(await eventually { !model.isPairing })
        #expect(model.lastPaired?.name == "Bench iPad")
        #expect(model.clients.map(\.id) == ["bench"])
    }

    @Test func dismissingTheSheetWithdrawsTheCode() async {
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: nil)
        model.setEnabled(true)
        model.beginPairing()
        #expect(await eventually { if case .open = model.pairing { true } else { false } })
        model.endPairing()
        #expect(!model.isPairing)
        #expect(fake.pairingState == .closed)
        #expect(await eventually { model.pairing == .closed })
    }

    @Test func anExpiredCodeKeepsTheSheetForANewOne() async {
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: nil)
        model.setEnabled(true)
        model.beginPairing()
        #expect(await eventually { if case .open = model.pairing { true } else { false } })
        fake.expirePairing()
        #expect(await eventually { model.pairing == .expired })
        #expect(model.isPairing)
        model.beginPairing()
        #expect(await eventually { if case .open = model.pairing { true } else { false } })
    }

    @Test func cannotPairWhileOff() async {
        let model = RemoteModel(service: FakeRemoteControl(), store: nil)
        model.beginPairing()
        #expect(!model.isPairing)
    }

    @Test func turningOffClosesThePairingSheet() async {
        let model = RemoteModel(service: FakeRemoteControl(), store: nil)
        model.setEnabled(true)
        model.beginPairing()
        #expect(await eventually { if case .open = model.pairing { true } else { false } })
        model.setEnabled(false)
        #expect(await eventually { !model.isPairing && model.status == .stopped })
    }

    @Test func revokingForgetsTheDeviceAndDisconnectsIt() async throws {
        let model = RemoteModel(service: FakeRemoteControl.demo(), store: nil)
        model.setEnabled(true)
        #expect(await eventually { model.connectedNames == ["Studio iPad"] })
        let ipad = try #require(model.clients.first { $0.name == "Studio iPad" })
        model.revoke(ipad)
        #expect(await eventually { model.clients.map(\.name) == ["Test iPhone"] })
        #expect(await eventually { model.connectedNames.isEmpty })
        #expect(model.statusText.hasSuffix("no devices connected"))
    }

    @Test func theDemoEnvironmentUsesTheFake() {
        #expect(AppEnvironment.demo().remoteControl is FakeRemoteControl)
    }

    @Test func drawsAQRCode() throws {
        let image = try #require(QRCodeImage.make(for: "tether-remote://pair?v=1&host=a&code=123456&name=Mac"))
        #expect(image.width == image.height)
        #expect(image.width >= 21 * 8)
        #expect(PairingSheet.spaced("428913") == "428 913")
    }
}
