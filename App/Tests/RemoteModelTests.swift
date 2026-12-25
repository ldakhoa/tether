import Foundation
import Testing
import TetherCore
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

/// The addresses a model asked to open, in place of the default browser.
private final class OpenedURLs: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: [URL] = []
    var urls: [URL] { lock.withLock { stored } }
    func add(_ url: URL) { lock.withLock { stored.append(url) } }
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

    @Test func pairingLifetimeAppliesToNewCodesAndPersists() async throws {
        let defaults = scratchDefaults()
        let model = RemoteModel(service: FakeRemoteControl.demo(), store: defaults)
        #expect(model.pairingMinutes == 60)
        let first = try await model.startBrowserPairing()
        #expect(abs(first.expiresAt.timeIntervalSinceNow - 3600) < 5)
        model.setPairingMinutes(15)
        let existing = try await model.startBrowserPairing()
        #expect(existing.expiresAt == first.expiresAt)

        let next = RemoteModel(service: FakeRemoteControl.demo(), store: defaults)
        #expect(next.pairingMinutes == 15)
        let second = try await next.startBrowserPairing()
        #expect(abs(second.expiresAt.timeIntervalSinceNow - 900) < 5)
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

    @Test func browserAccessFollowsTheServer() async {
        let model = RemoteModel(service: FakeRemoteControl(), store: nil)
        model.load()
        #expect(model.browser == .off)
        model.setEnabled(true)
        #expect(await eventually { model.browser.isRunning })
        #expect(model.browserText == "localhost:\(Tether.identity.remoteBrowserPort)")
        model.setEnabled(false)
        #expect(await eventually { model.browser == .off })
    }

    @Test func openInBrowserHandsOverThePairingURLWithoutTheSheet() async throws {
        let opened = OpenedURLs()
        let model = RemoteModel(service: FakeRemoteControl(), store: nil, openURL: { opened.add($0) })
        model.setEnabled(true)
        #expect(await eventually { model.browser.isRunning })
        model.openInBrowser()
        let url = try #require(opened.urls.first)
        #expect(opened.urls.count == 1)
        #expect(url.absoluteString == "http://localhost:\(Tether.identity.remoteBrowserPort)/#pair=\(FakeRemoteControl.demoCode)")
        #expect(!model.isPairing)
        #expect(await eventually { if case .open = model.pairing { true } else { false } })
        #expect(model.browserFailure == nil)
    }

    @Test func aBrowserFailureShowsItsMessageAndDisablesOpening() async {
        let opened = OpenedURLs()
        let model = RemoteModel(service: FakeRemoteControl(browserError: "port 48632 is in use"), store: nil, openURL: { opened.add($0) })
        model.setEnabled(true)
        #expect(await eventually { model.status.isRunning && model.browser == .failed("port 48632 is in use") })
        #expect(model.browserText == "Not available: port 48632 is in use")
        #expect(!model.browser.isRunning)
        model.openInBrowser()
        #expect(opened.urls.isEmpty)
        #expect(model.health == .ok)
    }

    @Test func nothingOpensWhileRemoteControlIsOff() {
        let opened = OpenedURLs()
        let model = RemoteModel(service: FakeRemoteControl(), store: nil, openURL: { opened.add($0) })
        model.load()
        model.openInBrowser()
        #expect(opened.urls.isEmpty)
        #expect(model.browserText == "Off")
    }

    @Test func extraBrowserAddressesAreAppliedAtOnceAndRemembered() async {
        let defaults = scratchDefaults()
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: defaults)
        #expect(model.browserAllowedHostsText.isEmpty)
        #expect(fake.browserAllowedHosts.isEmpty)

        model.setEnabled(true)
        #expect(await eventually { model.browser.isRunning })
        model.setBrowserAllowedHosts(text: "mac-name.example.ts.net, proxy.example.com:8443 not_a_name")
        #expect(fake.browserAllowedHosts == ["mac-name.example.ts.net", "proxy.example.com:8443", "not_a_name"])
        #expect(model.browserAllowedHosts.names.map(\.description) == ["mac-name.example.ts.net", "proxy.example.com:8443"])
        #expect(model.browserAllowedHosts.invalid == ["not_a_name"])
        #expect(defaults.string(forKey: Preferences.remoteBrowserAllowedHosts) == "mac-name.example.ts.net, proxy.example.com:8443 not_a_name")

        // The next launch gives them to the server before it starts.
        let nextService = FakeRemoteControl()
        let next = RemoteModel(service: nextService, store: defaults)
        #expect(next.browserAllowedHostsText == "mac-name.example.ts.net, proxy.example.com:8443 not_a_name")
        #expect(nextService.browserAllowedHosts == ["mac-name.example.ts.net", "proxy.example.com:8443", "not_a_name"])
        #expect(next.browserAllowedHosts.invalid == ["not_a_name"])

        model.setBrowserAllowedHosts(text: "")
        #expect(fake.browserAllowedHosts.isEmpty)
        #expect(model.browserAllowedHosts == BrowserHostList())
        #expect(defaults.object(forKey: Preferences.remoteBrowserAllowedHosts) == nil)
    }

    @Test func theDemoAndTestsRememberNoAddresses() {
        let model = RemoteModel(service: FakeRemoteControl(), store: nil)
        model.setBrowserAllowedHosts(text: "mac-name.example.ts.net")
        #expect(model.browserAllowedHosts.names.map(\.description) == ["mac-name.example.ts.net"])
        #expect(RemoteModel(service: FakeRemoteControl(), store: nil).browserAllowedHostsText.isEmpty)
    }

    @Test func networkAccessIsOffByDefaultThenServesTheAddressAndFingerprint() async {
        let defaults = scratchDefaults()
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: defaults)
        model.load()
        #expect(!model.allowsBrowserNetwork)
        #expect(!fake.allowsBrowserNetwork)
        #expect(model.browserNetworkText == "Other devices on this network open the page over HTTPS")
        #expect(model.browserNetworkFingerprint == nil)

        model.setAllowsBrowserNetwork(true)
        #expect(fake.allowsBrowserNetwork)
        #expect(defaults.bool(forKey: Preferences.remoteBrowserNetworkEnabled))
        #expect(model.browserNetworkText == "Starts when remote control is on")

        model.setEnabled(true)
        #expect(await eventually { model.browserNetwork.isRunning })
        let port = Tether.identity.remoteBrowserSecurePort
        #expect(model.browserNetworkText == "https://demo-mac.local:\(port)/")
        #expect(model.browserNetworkOtherAddresses == ["https://192.0.2.4:\(port)/"])
        #expect(model.browserNetworkFingerprint == FakeRemoteControl.networkAccess.certificateFingerprint)
        // "Open in Browser" still opens the page on this Mac.
        #expect(model.browserText == "localhost:\(Tether.identity.remoteBrowserPort)")

        // The next launch gives the choice to the server before it starts.
        let nextService = FakeRemoteControl()
        let next = RemoteModel(service: nextService, store: defaults)
        #expect(next.allowsBrowserNetwork)
        #expect(nextService.allowsBrowserNetwork)

        model.setAllowsBrowserNetwork(false)
        #expect(!fake.allowsBrowserNetwork)
        #expect(defaults.object(forKey: Preferences.remoteBrowserNetworkEnabled) == nil)
        #expect(await eventually { model.browserNetwork == .off })
        #expect(model.browserNetworkFingerprint == nil)
        #expect(model.browser.isRunning)
    }

    @Test func deviceSoundIsOffByDefaultAndTurningItOnIsRemembered() {
        let defaults = scratchDefaults()
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: defaults)
        #expect(!model.allowsDeviceSound)
        #expect(!fake.allowsDeviceSound)

        model.setAllowsDeviceSound(true)
        #expect(fake.allowsDeviceSound)
        #expect(defaults.object(forKey: Preferences.remoteDeviceSoundEnabled) as? Bool == true)

        // The next launch gives the choice to the server before it starts.
        let nextService = FakeRemoteControl()
        let next = RemoteModel(service: nextService, store: defaults)
        #expect(next.allowsDeviceSound)
        #expect(nextService.allowsDeviceSound)

        model.setAllowsDeviceSound(false)
        #expect(!fake.allowsDeviceSound)
        #expect(defaults.object(forKey: Preferences.remoteDeviceSoundEnabled) == nil)
    }

    @Test func browserMicrophoneIsOptInAndIndependentOfListening() {
        let defaults = scratchDefaults()
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: defaults)
        #expect(!fake.allowsBrowserMicrophone)
        model.setAllowsDeviceSound(true)
        #expect(!fake.allowsBrowserMicrophone)
        model.setAllowsBrowserMicrophone(true)
        #expect(fake.allowsBrowserMicrophone)
        let next = FakeRemoteControl()
        let restored = RemoteModel(service: next, store: defaults)
        #expect(restored.allowsBrowserMicrophone && next.allowsBrowserMicrophone)
        restored.setAllowsBrowserMicrophone(false)
        #expect(!next.allowsBrowserMicrophone && next.allowsDeviceSound)
        #expect(defaults.object(forKey: Preferences.remoteBrowserMicrophone) == nil)
    }

    @Test func savedPasscodesAreKeptFromBrowsersUntilAllowed() {
        let defaults = scratchDefaults()
        let model = RemoteModel(service: FakeRemoteControl(), store: defaults)
        #expect(!model.allowsBrowserSavedPasscodes && !Preferences.allowsBrowserSavedPasscodes(in: defaults))
        model.setAllowsBrowserSavedPasscodes(true)
        #expect(Preferences.allowsBrowserSavedPasscodes(in: defaults))
        let restored = RemoteModel(service: FakeRemoteControl(), store: defaults)
        #expect(restored.allowsBrowserSavedPasscodes)
        restored.setAllowsBrowserSavedPasscodes(false)
        #expect(defaults.object(forKey: Preferences.remoteBrowserSavedPasscodes) == nil)
    }

    @Test func browserToolsAreOnByDefaultAndTurningThemOffIsRemembered() {
        let defaults = scratchDefaults()
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: defaults)
        #expect(model.allowsBrowserTools)
        #expect(fake.allowsBrowserTools)
        #expect(defaults.object(forKey: Preferences.remoteBrowserToolsEnabled) == nil)

        model.setAllowsBrowserTools(false)
        #expect(!fake.allowsBrowserTools)
        #expect(defaults.object(forKey: Preferences.remoteBrowserToolsEnabled) as? Bool == false)

        // The next launch gives the choice to the server before it starts.
        let nextService = FakeRemoteControl()
        let next = RemoteModel(service: nextService, store: defaults)
        #expect(!next.allowsBrowserTools)
        #expect(!nextService.allowsBrowserTools)

        model.setAllowsBrowserTools(true)
        #expect(fake.allowsBrowserTools)
        #expect(defaults.object(forKey: Preferences.remoteBrowserToolsEnabled) == nil)
    }

    @Test func browserNetworkCaptureIsOnByDefaultAndTurningItOffIsRemembered() {
        let defaults = scratchDefaults()
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: defaults)
        #expect(model.allowsBrowserNetworkCapture)
        #expect(fake.allowsBrowserNetworkCapture)

        model.setAllowsBrowserNetworkCapture(false)
        #expect(!fake.allowsBrowserNetworkCapture)
        #expect(defaults.object(forKey: Preferences.remoteBrowserNetworkCaptureEnabled) as? Bool == false)

        // The next launch gives the choice to the server before it starts.
        let nextService = FakeRemoteControl()
        let next = RemoteModel(service: nextService, store: defaults)
        #expect(!next.allowsBrowserNetworkCapture)
        #expect(!nextService.allowsBrowserNetworkCapture)

        model.setAllowsBrowserNetworkCapture(true)
        #expect(fake.allowsBrowserNetworkCapture)
        #expect(defaults.object(forKey: Preferences.remoteBrowserNetworkCaptureEnabled) == nil)
    }

    @Test func aNetworkFailureShowsItsMessageAndLeavesTheBrowserPage() async {
        let model = RemoteModel(service: FakeRemoteControl(networkError: "port 48634 is in use"), store: nil)
        model.setAllowsBrowserNetwork(true)
        model.setEnabled(true)
        #expect(await eventually { model.browserNetwork == .failed("port 48634 is in use") })
        #expect(model.browserNetworkText == "Not available: port 48634 is in use")
        #expect(model.browserNetworkFingerprint == nil)
        #expect(model.browser.isRunning)

        let noBrowser = RemoteModel(service: FakeRemoteControl(browserError: "port 48632 is in use"), store: nil)
        noBrowser.setAllowsBrowserNetwork(true)
        noBrowser.setEnabled(true)
        #expect(await eventually { noBrowser.browser == .failed("port 48632 is in use") })
        #expect(noBrowser.browserNetwork == .off)
        #expect(noBrowser.browserNetworkText == "Not available: the browser page is not running")
    }

    @Test func networkAccessFollowsTheServer() async {
        let model = RemoteModel(service: FakeRemoteControl(), store: nil)
        model.setAllowsBrowserNetwork(true)
        model.setEnabled(true)
        #expect(await eventually { model.browserNetwork.isRunning })
        model.setEnabled(false)
        #expect(await eventually { model.browserNetwork == .off })
        // The demo remembers nothing.
        #expect(!RemoteModel(service: FakeRemoteControl(), store: nil).allowsBrowserNetwork)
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

/// Browser pairing started by `tether remote browser`, an agent's `start_browser_pairing` or
/// `tether headless --remote-browser`: on until Tether quits, never saved.
@MainActor
struct RemoteForThisRunTests {
    @Test func pairingTurnsRemoteOnForTheRunAndSavesNothing() async throws {
        let defaults = scratchDefaults()
        let fake = FakeRemoteControl.demo()
        let model = RemoteModel(service: fake, store: defaults)
        let pairing = try await model.startBrowserPairing(network: true, extraHosts: ["Mac.example.ts.net"])

        #expect(pairing.code == FakeRemoteControl.demoCode)
        #expect(pairing.attemptsLeft == 5)
        #expect(pairing.expiresAt > Date())
        #expect(pairing.link.absoluteString == "\(FakeRemoteControl.browserPage.absoluteString)#pair=\(FakeRemoteControl.demoCode)")
        #expect(pairing.access.page == FakeRemoteControl.browserPage)
        #expect(pairing.access.port == Tether.identity.remoteBrowserPort)
        #expect(pairing.access.sshForward == "ssh -L \(Tether.identity.remoteBrowserPort):localhost:\(Tether.identity.remoteBrowserPort) <this Mac>")
        #expect(pairing.access.networkPages == FakeRemoteControl.networkAccess.pageURLs)
        #expect(pairing.networkLinks.map(\.absoluteString) == FakeRemoteControl.networkAccess.pageURLs.map { "\($0.absoluteString)#pair=\(FakeRemoteControl.demoCode)" })
        #expect(pairing.access.certificateFingerprint == FakeRemoteControl.networkAccess.certificateFingerprint)
        #expect(pairing.access.networkProblem == nil)
        #expect(pairing.access.allowedHosts == ["mac.example.ts.net"])
        #expect(pairing.access.isOnForThisRun)

        // On, serving the page on the network with the extra name, and none of it saved.
        #expect(model.isEnabled)
        #expect(model.isOnForThisRun)
        #expect(model.servesBrowserNetwork)
        #expect(!model.allowsBrowserNetwork)
        #expect(fake.allowsBrowserNetwork)
        #expect(fake.browserAllowedHosts == ["mac.example.ts.net"])
        #expect(model.browserAllowedHostsText.isEmpty)
        #expect(defaults.object(forKey: Preferences.remoteControlEnabled) == nil)
        #expect(defaults.object(forKey: Preferences.remoteBrowserNetworkEnabled) == nil)
        #expect(defaults.object(forKey: Preferences.remoteBrowserAllowedHosts) == nil)
        let forThisRun = try #require(model.forThisRunText)
        #expect(forThisRun.hasPrefix("On until Tether quits, for browser pairing from an agent or the tether command: remote control, the page on this network"))
        #expect(forThisRun.hasSuffix("and mac.example.ts.net."))
        // No sheet: the code is for a browser elsewhere.
        #expect(!model.isPairing)

        // The next launch is back to the person's settings.
        let next = RemoteModel(service: FakeRemoteControl(), store: defaults)
        #expect(!next.isEnabled)
        #expect(!next.allowsBrowserNetwork)
    }

    @Test func whenThePersonHadItOnNothingIsForTheRun() async throws {
        let model = RemoteModel(service: FakeRemoteControl(), store: nil)
        model.setEnabled(true)
        #expect(await eventually { model.browser.isRunning })
        let pairing = try await model.startBrowserPairing()
        #expect(!pairing.access.isOnForThisRun)
        #expect(pairing.access.networkPages.isEmpty)
        #expect(pairing.access.certificateFingerprint == nil)
        #expect(model.forThisRunText == nil)
    }

    @Test func aSecondCallReturnsTheOpenCodeInsteadOfReplacingIt() async throws {
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: nil)
        let first = try await model.startBrowserPairing()
        let again = try await model.startBrowserPairing()
        #expect(fake.pairingsOpened == 1)
        #expect(again.code == first.code)
        #expect(again.expiresAt == first.expiresAt)
        #expect(again.link == first.link)

        // Once it has run out, a new one opens.
        fake.expirePairing()
        #expect(await eventually { model.pairing == .expired })
        let third = try await model.startBrowserPairing()
        #expect(fake.pairingsOpened == 2)
        #expect(third.code != first.code)
        #expect(third.code == fake.lastCodeOpened)
    }

    @Test func thePairingSheetsCodeIsNeverReplaced() async {
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: nil)
        model.setEnabled(true)
        #expect(await eventually { model.browser.isRunning })
        model.load()
        model.beginPairing()
        #expect(await eventually { if case .open = model.pairing { true } else { false } })
        await #expect(throws: RemoteRefusal("The pairing sheet in Settings \u{25B8} Remote is open for the iPhone app, so no browser code was opened; ask again once it is closed.")) {
            try await model.startBrowserPairing(network: true, extraHosts: ["mac.example.ts.net"])
        }
        #expect(fake.pairingsOpened == 1)
        #expect(model.isPairing)
        // Refused before anything was turned on.
        #expect(!model.browserNetworkForThisRun)
        #expect(model.browserHostsForThisRun.isEmpty)
        #expect(!fake.allowsBrowserNetwork)
    }

    @Test func anotherOpenCodeIsRefusedAndLeftAsItIs() async {
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: nil, openURL: { _ in })
        model.setEnabled(true)
        #expect(await eventually { model.browser.isRunning })
        // Open in Browser in Settings opens a code without the sheet.
        model.openInBrowser()
        #expect(fake.pairingsOpened == 1)
        await #expect(throws: RemoteRefusal("Another pairing code is open on this Mac, from Settings \u{25B8} Remote, and was left as it is; ask again once it is used, cancelled or expired.")) {
            try await model.startBrowserPairing()
        }
        #expect(fake.pairingsOpened == 1)
        if case .open = fake.pairingState {} else { Issue.record("the open code was closed") }
    }

    @Test func aTakenPortIsTheErrorAndRemoteGoesBackOff() async {
        let fake = FakeRemoteControl(browserError: "Address already in use")
        let model = RemoteModel(service: fake, store: nil)
        await #expect(throws: RemoteRefusal("The browser page could not start on port \(Tether.identity.remoteBrowserPort): Address already in use")) {
            try await model.startBrowserPairing()
        }
        #expect(!model.isEnabled)
        #expect(!model.isOnForThisRun)
        #expect(await eventually { fake.status == .stopped })
    }

    @Test func aServerThatCannotStartIsTheError() async {
        let model = RemoteModel(service: FakeRemoteControl(startError: "port in use"), store: nil)
        do {
            _ = try await model.startBrowserAccessForThisRun()
            Issue.record("expected a refusal")
        } catch {
            #expect(error.localizedDescription.hasPrefix("Remote control could not start:"))
        }
        #expect(!model.isEnabled)
    }

    @Test func aBadHostIsRefusedBeforeAnythingStarts() async {
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: nil)
        do {
            _ = try await model.startBrowserPairing(extraHosts: ["not_a_name"])
            Issue.record("expected a refusal")
        } catch {
            #expect(error.localizedDescription.contains("is not a host name"))
        }
        #expect(!model.isEnabled)
        #expect(fake.status == .stopped)
        #expect(fake.browserAllowedHosts.isEmpty)
    }

    @Test func aNetworkFailureIsAProblemBesideThePageThatWorks() async throws {
        let model = RemoteModel(service: FakeRemoteControl(networkError: "the certificate could not be made"), store: nil)
        let access = try await model.startBrowserAccessForThisRun(network: true)
        #expect(access.page == FakeRemoteControl.browserPage)
        #expect(access.networkPages.isEmpty)
        #expect(access.networkProblem == "the certificate could not be made")
    }

    @Test func thePersonsChoicesReplaceTheRunsAndKeepItsNames() async throws {
        let defaults = scratchDefaults()
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: defaults)
        _ = try await model.startBrowserAccessForThisRun(network: true, extraHosts: ["mac.example.ts.net"])

        // Editing the names in Settings keeps this run's after the person's.
        model.setBrowserAllowedHosts(text: "proxy.example.com")
        #expect(fake.browserAllowedHosts == ["proxy.example.com", "mac.example.ts.net"])
        #expect(model.browserAllowedHosts.names.map(\.description) == ["proxy.example.com"])

        // Turning the network switch off stops it, saves nothing new and ends this run's.
        model.setAllowsBrowserNetwork(false)
        #expect(!fake.allowsBrowserNetwork)
        #expect(!model.browserNetworkForThisRun)
        #expect(defaults.object(forKey: Preferences.remoteBrowserNetworkEnabled) == nil)

        // The switch off is the person's: remembered, as before.
        model.setEnabled(false)
        #expect(!model.isOnForThisRun)
        #expect(await eventually { fake.status == .stopped })
        #expect(defaults.object(forKey: Preferences.remoteControlEnabled) as? Bool == false)
        #expect(model.forThisRunText == "On until Tether quits, for browser pairing from an agent or the tether command: mac.example.ts.net.")
    }
}

/// The Allow over Tailscale switch: its own permission beside the local network's.
@MainActor
struct RemoteTailscaleTests {
    private let port = Tether.identity.remoteBrowserSecurePort

    @Test func offByDefaultThenServesTheTailnetAddressesAndIsRemembered() async {
        let defaults = scratchDefaults()
        let fake = FakeRemoteControl(tailnet: FakeRemoteControl.demoTailnet)
        let model = RemoteModel(service: fake, store: defaults)
        model.load()
        #expect(!model.allowsTailscale)
        #expect(!fake.allowsTailscale)
        #expect(model.browserTailscaleText == "Devices on your tailnet open the page over HTTPS and connect the iPhone app")

        model.setAllowsTailscale(true)
        #expect(fake.allowsTailscale)
        #expect(defaults.bool(forKey: Preferences.remoteTailscaleEnabled))
        #expect(model.browserTailscaleText == "Starts when remote control is on")

        model.setEnabled(true)
        #expect(await eventually { model.browserNetwork.isRunning })
        #expect(model.tailnet == FakeRemoteControl.demoTailnet)
        // The MagicDNS name first, then the address; the local network stays off.
        #expect(model.browserTailscaleText == "https://demo-mac.example-tailnet.ts.net:\(port)/")
        #expect(model.browserTailscaleOtherAddresses == ["https://100.64.0.4:\(port)/"])
        #expect(model.browserNetworkText == "Other devices on this network open the page over HTTPS")
        #expect(model.browserNetworkFingerprint == FakeRemoteControl.networkAccess.certificateFingerprint)

        // The next launch gives the choice to the server before it starts.
        let nextService = FakeRemoteControl()
        _ = RemoteModel(service: nextService, store: defaults)
        #expect(nextService.allowsTailscale)

        model.setAllowsTailscale(false)
        #expect(!fake.allowsTailscale)
        #expect(defaults.object(forKey: Preferences.remoteTailscaleEnabled) == nil)
        #expect(await eventually { model.browserNetwork == .off })
        #expect(model.browserTailscaleOtherAddresses.isEmpty)
    }

    @Test func bothSwitchesServeBothSetsOfAddressesFromOnePage() async {
        let model = RemoteModel(service: FakeRemoteControl(tailnet: FakeRemoteControl.demoTailnet), store: nil)
        model.setAllowsBrowserNetwork(true)
        model.setAllowsTailscale(true)
        model.setEnabled(true)
        #expect(await eventually { model.browserNetwork.isRunning })
        #expect(model.browserNetworkText == "https://demo-mac.local:\(port)/")
        #expect(model.browserTailscaleText == "https://demo-mac.example-tailnet.ts.net:\(port)/")

        // Turning Tailscale off leaves the local network's page.
        model.setAllowsTailscale(false)
        #expect(await eventually { model.browserTailscaleText == "Devices on your tailnet open the page over HTTPS and connect the iPhone app" })
        #expect(model.browserNetworkText == "https://demo-mac.local:\(port)/")
    }

    @Test func aMacOnNoTailnetSaysSo() async {
        let model = RemoteModel(service: FakeRemoteControl(), store: nil)
        model.setEnabled(true)
        #expect(await eventually { model.status.isRunning })
        #expect(model.browserTailscaleText == "Devices on your tailnet open the page over HTTPS and connect the iPhone app. Tailscale is not connected on this Mac.")

        model.setAllowsTailscale(true)
        #expect(await eventually { model.browserNetwork.isRunning })
        #expect(model.browserTailscaleText == RemoteModel.notOnTailnet)
        #expect(model.browserTailscaleOtherAddresses.isEmpty)
    }

    @Test func aReplacedCertificateIsShown() async {
        let model = RemoteModel(service: FakeRemoteControl(), store: nil)
        model.setAllowsBrowserNetwork(true)
        model.setEnabled(true)
        #expect(await eventually { model.browserNetwork.isRunning })
        #expect(model.browserNetworkCertificateChange == nil)

        let renamed = RemoteModel(service: FakeRemoteControl(certificateReplaced: true), store: nil)
        renamed.setAllowsBrowserNetwork(true)
        renamed.setEnabled(true)
        #expect(await eventually { renamed.browserNetwork.isRunning })
        #expect(renamed.browserNetworkCertificateChange?.contains("compare the new fingerprint") == true)
    }

    @Test func pairingOverTailscaleIsForTheRunAndGivesTailnetLinks() async throws {
        let defaults = scratchDefaults()
        let fake = FakeRemoteControl.demo()
        let model = RemoteModel(service: fake, store: defaults)
        let pairing = try await model.startBrowserPairing(tailscale: true)

        #expect(pairing.access.networkPages.isEmpty)
        #expect(pairing.access.tailnetPages.map(\.absoluteString) == [
            "https://demo-mac.example-tailnet.ts.net:\(port)/", "https://100.64.0.4:\(port)/",
        ])
        #expect(pairing.tailnetLinks.map(\.absoluteString) == pairing.access.tailnetPages.map { "\($0.absoluteString)#pair=\(FakeRemoteControl.demoCode)" })
        #expect(pairing.access.tailnetProblem == nil)
        #expect(pairing.access.networkProblem == nil)
        #expect(pairing.access.certificateFingerprint != nil)

        #expect(model.servesTailscale)
        #expect(!model.allowsTailscale)
        #expect(model.tailscaleForThisRun)
        #expect(fake.allowsTailscale)
        #expect(defaults.object(forKey: Preferences.remoteTailscaleEnabled) == nil)
        #expect(model.forThisRunText == "On until Tether quits, for browser pairing from an agent or the tether command: remote control and connections over Tailscale.")

        // The person's choice replaces this run's.
        model.setAllowsTailscale(false)
        #expect(!model.tailscaleForThisRun)
        #expect(!fake.allowsTailscale)
        #expect(defaults.object(forKey: Preferences.remoteTailscaleEnabled) == nil)
    }

    @Test func askingForTailscaleOnNoTailnetIsAProblemBesideThePageThatWorks() async throws {
        let model = RemoteModel(service: FakeRemoteControl(), store: nil)
        let access = try await model.startBrowserAccessForThisRun(tailscale: true)
        #expect(access.page == FakeRemoteControl.browserPage)
        #expect(access.tailnetPages.isEmpty)
        #expect(access.tailnetProblem == RemoteModel.notOnTailnet)
        #expect(access.networkProblem == nil)
    }
}

/// Codes the hub opens for its members on this Mac's server: the Mac is told only that a member
/// is pairing, never their code, and what it opened itself is what it shows and hands out.
@MainActor
struct RemoteMemberCodeTests {
    static let member = FleetMember(id: "m_1", name: "Test team")
    static let membersCode = "517204"

    private static func code(_ pairing: RemotePairingState) -> String? {
        switch pairing {
        case .open(let code, _, _, _), .coolingDown(let code, _, _, _): code
        case .closed, .expired, .paired, .openForMember: nil
        }
    }

    @Test func aBrowserPairingHandsOutItsOwnCodeWhenAMemberAsksTheMomentAfter() async throws {
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: nil)
        let membersCode = Self.membersCode
        fake.afterOpening = { [fake] in _ = fake.openMemberPairing(code: membersCode) }
        let pairing = try await model.startBrowserPairing(network: true)
        #expect(pairing.code == FakeRemoteControl.demoCode)
        #expect(pairing.link.fragment == "pair=\(FakeRemoteControl.demoCode)")
        #expect(!pairing.networkLinks.isEmpty)
        #expect(pairing.networkLinks.allSatisfy { $0.fragment == "pair=\(FakeRemoteControl.demoCode)" })
        #expect(fake.pairingState == .openForMember)
    }

    @Test func theSheetNeverShowsAMembersCode() async {
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: nil)
        model.setEnabled(true)
        model.beginPairing()
        #expect(await eventually { Self.code(model.pairing) == FakeRemoteControl.demoCode })
        #expect(!model.pairingIsForMember)

        // A member's code replaces the sheet's: the sheet says so, and has no code to show.
        fake.openMemberPairing(code: Self.membersCode)
        #expect(await eventually { model.pairingIsForMember })
        #expect(Self.code(model.pairing) == nil)
        #expect(model.isPairing)
        // The member's browser pairs with it: not what the sheet waits for, so it stays up and
        // shows a code of its own again.
        fake.completePairing(name: "Test Browser", member: Self.member)
        #expect(await eventually { fake.pairingsOpened == 2 && Self.code(model.pairing) == fake.lastCodeOpened })
        #expect(Self.code(model.pairing) != FakeRemoteControl.demoCode)
        #expect(!model.pairingIsForMember)
        #expect(model.isPairing)
    }

    @Test func theSheetLeavesAFreshMembersCodeUntilAskedForANewOne() async throws {
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: nil)
        model.setEnabled(true)
        #expect(await eventually { model.browser.isRunning })
        fake.openMemberPairing(code: Self.membersCode)
        model.beginPairing()
        #expect(await eventually { model.pairingIsForMember })
        // The sheet asked, and was refused: it stays up, says a member is pairing, and shows no
        // failure.
        try await Task.sleep(for: .milliseconds(300))
        #expect(fake.pairingsOpened == 0)
        #expect(model.isPairing)
        #expect(model.failure == nil)
        #expect(fake.pairingState == .openForMember)

        // Show a New Code replaces it.
        model.beginPairing(replacingMembers: true)
        #expect(await eventually { fake.pairingsOpened == 1 && Self.code(model.pairing) == FakeRemoteControl.demoCode })
        #expect(!model.pairingIsForMember)
    }

    @Test func theSheetReplacesAMembersCodeOnceItIsNoLongerFresh() async {
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: nil, sheetRetryInterval: .milliseconds(20))
        model.setEnabled(true)
        #expect(await eventually { model.browser.isRunning })
        fake.openMemberPairing(code: Self.membersCode)
        model.beginPairing()
        #expect(await eventually { model.pairingIsForMember })
        #expect(fake.pairingsOpened == 0)
        // The member's code was given up on: the sheet shows a code of its own.
        fake.freshPairingCode = .zero
        #expect(await eventually { fake.pairingsOpened == 1 && Self.code(model.pairing) == FakeRemoteControl.demoCode })
        #expect(model.isPairing)
        #expect(model.failure == nil)
    }

    @Test func aMembersCodeThatReplacedTheSheetsGivesWayToTheSheetOnceItIsNoLongerFresh() async {
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: nil, sheetRetryInterval: .milliseconds(20))
        model.setEnabled(true)
        model.beginPairing()
        #expect(await eventually { Self.code(model.pairing) == FakeRemoteControl.demoCode })
        // The sheet's code went unused, and the hub opened a member's in its place.
        fake.openMemberPairing(code: Self.membersCode)
        #expect(await eventually { model.pairingIsForMember })
        // The member's code goes unused too: the sheet shows a code of its own again.
        fake.freshPairingCode = .zero
        #expect(await eventually { fake.pairingsOpened == 2 && Self.code(model.pairing) == fake.lastCodeOpened })
        #expect(!model.pairingIsForMember)
        #expect(model.isPairing)
        #expect(model.failure == nil)
    }

    @Test func aMemberWhoKeepsAskingCannotTakeTheCodeTheSheetIsWaitingFor() async throws {
        let fake = FakeRemoteControl()
        // Longer than the sheet's wait, and not a whole number of waits: a sheet that only
        // looked, and did not ask, would leave the next code free for half a wait before it
        // asked.
        fake.freshPairingCode = .milliseconds(1000)
        let model = RemoteModel(service: fake, store: nil, sheetRetryInterval: .milliseconds(400))
        model.setEnabled(true)
        model.beginPairing()
        #expect(await eventually { Self.code(model.pairing) == FakeRemoteControl.demoCode })
        // The hub opens a member's code in place of the sheet's. The sheet asks for its own
        // again, and is refused: the next code is held for the Mac.
        fake.openMemberPairing(code: Self.membersCode)
        #expect(await eventually { model.pairingIsForMember && fake.nextCodeIsHeldForTheMac })
        // The member asks for a code again and again until the sheet has one of its own.
        var membersCodes = 0
        let deadline = ContinuousClock.now + .seconds(6)
        while fake.pairingsOpened < 2, ContinuousClock.now < deadline {
            do {
                try fake.requestMemberPairing(code: Self.membersCode)
                membersCodes += 1
            } catch RemoteServerError.heldForTheMac {}
            try await Task.sleep(for: .milliseconds(20))
        }
        #expect(membersCodes == 0)
        #expect(fake.pairingsOpened == 2)
        #expect(await eventually { Self.code(model.pairing) == fake.lastCodeOpened })
        #expect(!model.pairingIsForMember)
        #expect(model.isPairing)
        #expect(model.failure == nil)
    }

    @Test func aMembersCodeThatRanOutGivesTheSheetACodeOfItsOwn() async {
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: nil)
        model.setEnabled(true)
        model.beginPairing()
        #expect(await eventually { Self.code(model.pairing) == FakeRemoteControl.demoCode })
        fake.openMemberPairing(code: Self.membersCode)
        #expect(await eventually { model.pairingIsForMember })
        fake.expirePairing()
        #expect(await eventually { fake.pairingsOpened == 2 && Self.code(model.pairing) == fake.lastCodeOpened })
        #expect(!model.pairingIsForMember)
        #expect(model.isPairing)
    }

    @Test func aCodeOpenBeforeTheModelReadsItIsAMembers() async {
        let fake = FakeRemoteControl()
        try? await fake.start()
        fake.openMemberPairing(code: Self.membersCode)
        let model = RemoteModel(service: fake, store: nil)
        model.load()
        #expect(model.pairing == .openForMember)
        #expect(model.pairingIsForMember)
    }

    @Test func closingTheSheetLeavesAMembersCodeOpen() async {
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: nil)
        model.setEnabled(true)
        model.beginPairing()
        #expect(await eventually { Self.code(model.pairing) == FakeRemoteControl.demoCode })
        fake.openMemberPairing(code: Self.membersCode)
        model.endPairing()
        #expect(!model.isPairing)
        #expect(fake.pairingState == .openForMember)
        #expect(fake.memberIsPairing)

        // The sheet's own code is still withdrawn when it closes.
        #expect(await eventually { model.pairingIsForMember })
        model.beginPairing(replacingMembers: true)
        #expect(await eventually { fake.pairingsOpened == 2 && Self.code(model.pairing) == fake.lastCodeOpened })
        model.endPairing()
        #expect(fake.pairingState == .closed)
    }

    @Test func anAgentIsToldAMemberIsPairingAndTheirCodeIsLeftAsItIs() async {
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: nil)
        fake.openMemberPairing(code: Self.membersCode)
        let refusal = RemoteServerError.memberIsPairing.localizedDescription
        await #expect(throws: RemoteRefusal(refusal)) {
            try await model.startBrowserPairing(network: true)
        }
        #expect(!refusal.contains("Settings"))
        #expect(fake.pairingsOpened == 0)
        #expect(fake.pairingState == .openForMember)
        // Refused before anything was turned on.
        #expect(!model.isEnabled)
        #expect(!model.browserNetworkForThisRun)
    }

    @Test func anAgentReplacesAMembersCodeNoLongerFresh() async throws {
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: nil)
        fake.openMemberPairing(code: Self.membersCode)
        fake.freshPairingCode = .zero
        let pairing = try await model.startBrowserPairing()
        #expect(fake.pairingsOpened == 1)
        #expect(pairing.code == fake.lastCodeOpened)
        #expect(Self.code(fake.pairingState) == pairing.code)
    }

    @Test func openInBrowserLeavesAFreshMembersCode() async {
        let opened = OpenedURLs()
        let fake = FakeRemoteControl()
        let model = RemoteModel(service: fake, store: nil, openURL: { opened.add($0) })
        model.setEnabled(true)
        #expect(await eventually { model.browser.isRunning })
        fake.openMemberPairing(code: Self.membersCode)
        model.openInBrowser()
        #expect(opened.urls.isEmpty)
        #expect(model.browserFailure == "Could not open the browser: \(RemoteModel.memberIsPairingAtTheMac)")
        // The person at the Mac is told how to take the code over, unlike an agent.
        #expect(model.browserFailure?.hasSuffix("or choose Show a New Code in Pair a Device.") == true)
        #expect(fake.pairingsOpened == 0)
        #expect(fake.pairingState == .openForMember)
    }
}
