import Foundation
import AppKit
import Observation
import TetherCore
import TetherRemoteHost

/// The remote control switch, its status, pairing and the paired devices, for Settings ▸ Remote
/// and the menu bar. The switch is off until the person turns it on; the choice is remembered in
/// the live app (`store`), and the server comes back on at launch if it was on.
@MainActor
@Observable
final class RemoteModel {
    /// How the status reads at a glance, for its dot.
    enum Health: Equatable {
        case off, working, ok, failed
    }

    private(set) var isEnabled: Bool
    private(set) var status: RemoteServerStatus
    /// Whether a browser can reach remote control; follows the service like `status`.
    private(set) var browser: BrowserAccessStatus = .off
    /// The extra host names for the browser page as the person typed them, separated by commas or
    /// spaces. Remembered in the live app and given to the service at once.
    private(set) var browserAllowedHostsText: String
    /// How `browserAllowedHostsText` reads: the names allowed and the entries that are not names.
    private(set) var browserAllowedHosts = BrowserHostList()
    /// Whether the page is also served over HTTPS to other machines on the local network. Off
    /// until the person turns it on; remembered in the live app and given to the service at once.
    private(set) var allowsBrowserNetwork: Bool
    /// How serving the page on the network stands, for the local network and the tailnet alike;
    /// follows the service like `browser`.
    private(set) var browserNetwork: BrowserNetworkStatus = .off
    /// Whether machines on this Mac's Tailscale tailnet may connect: the iPhone app, and browsers
    /// to the page over HTTPS. Off until the person turns it on; remembered in the live app and
    /// given to the service at once.
    private(set) var allowsTailscale: Bool
    /// This Mac's tailnet addresses and MagicDNS name, read while remote control runs.
    private(set) var tailnet = TailnetNames()
    /// Whether a paired browser may call the debugging tools from its side panel. On until the
    /// person turns it off; remembered in the live app and given to the service at once.
    private(set) var allowsBrowserTools: Bool
    /// Whether a paired browser may also start network capture and read what it records. On
    /// until the person turns it off; applies only while `allowsBrowserTools` is on.
    private(set) var allowsBrowserNetworkCapture: Bool
    /// Whether a paired browser that asks hears the device it shows. Off until the person turns
    /// it on; remembered in the live app and given to the service at once.
    private(set) var allowsDeviceSound: Bool
    private(set) var allowsBrowserMicrophone: Bool
    /// Read from the preferences each time a browser asks, so a change counts at once.
    private(set) var allowsBrowserSavedPasscodes: Bool
    private(set) var allowsSimulatorNetwork = false
    static let pairingDurations = [5, 15, 30, 60, 120, 240, 1440]
    private(set) var pairingMinutes: Int

    func setPairingMinutes(_ minutes: Int) {
        guard Self.pairingDurations.contains(minutes) else { return }
        pairingMinutes = minutes
        store?.set(minutes, forKey: Preferences.remotePairingMinutes)
    }

    private(set) var pairing: RemotePairingState
    private(set) var clients: [PairedClient]
    /// Why loading, starting or revoking failed, when the service threw.
    private(set) var failure: String?
    /// Why opening the browser failed, when the service threw.
    private(set) var browserFailure: String?
    /// Whether the pairing sheet is up. Closes by itself when a device pairs or the server stops.
    private(set) var isPairing = false
    /// The device that paired last while Settings was open, to say so in the pane.
    private(set) var lastPaired: PairedClient?

    // Turned on for this run only, by `tether headless --remote-browser`, `tether remote browser`
    // or an agent's `start_browser_pairing` (`startBrowserAccessForThisRun`). Never saved: the
    // next launch is back to the person's settings.

    /// Remote control is on because of this run, not the person's switch.
    private(set) var isOnForThisRun = false
    /// The page is served on the local network because of this run, not the person's switch.
    private(set) var browserNetworkForThisRun = false
    /// The tailnet may connect because of this run, not the person's switch.
    private(set) var tailscaleForThisRun = false
    /// Host names added for this run, after the person's.
    private(set) var browserHostsForThisRun: [String] = []
    /// The code `startBrowserPairing` opened last and when it expires, so a second call returns
    /// it instead of replacing it.
    @ObservationIgnored private var browserPairingCode: (code: String, expiresAt: Date)?

    let fleet: FleetModel?
    private let directService: any RemoteControlService
    private(set) var service: any RemoteControlService
    @ObservationIgnored private var deviceOrder: RemoteDeviceOrder?
    private let store: UserDefaults?
    /// Opens a URL in the default browser; replaced under tests.
    private let openURL: (URL) -> Void
    /// How long the sheet waits before asking again for a code of its own, while a member's is fresh.
    private let sheetRetryInterval: Duration
    @ObservationIgnored private var tasks: [Task<Void, Never>] = []
    @ObservationIgnored private var lastTransition: Task<Void, Never>?
    /// Watches a member's code while the sheet waits for it (`openSheetCodeOnceMembersIsStale`).
    @ObservationIgnored private var membersCodeWatch: Task<Void, Never>?
    @ObservationIgnored private var isLoaded = false

    /// - Parameters:
    ///   - store: where the switch is remembered; nil (the demo, the tests) remembers nothing.
    ///   - enabled: the switch's state when the store holds none.
    ///   - openURL: opens the address "Open in Browser" produces.
    ///   - sheetRetryInterval: see `openSheetCodeOnceMembersIsStale`.
    init(
        service: any RemoteControlService,
        store: UserDefaults?,
        enabled: Bool = false,
        fleet: FleetModel? = nil,
        openURL: @escaping (URL) -> Void = { NSWorkspace.shared.open($0) },
        sheetRetryInterval: Duration = .seconds(1)
    ) {
        self.fleet = fleet
        directService = service
        self.service = service
        self.store = store
        self.openURL = openURL
        self.sheetRetryInterval = sheetRetryInterval
        let minutes = store?.integer(forKey: Preferences.remotePairingMinutes) ?? 0
        pairingMinutes = Self.pairingDurations.contains(minutes) ? minutes : 60
        isEnabled = store?.object(forKey: Preferences.remoteControlEnabled) as? Bool ?? enabled
        browserAllowedHostsText = store?.string(forKey: Preferences.remoteBrowserAllowedHosts) ?? ""
        allowsBrowserNetwork = store?.bool(forKey: Preferences.remoteBrowserNetworkEnabled) ?? false
        allowsTailscale = store?.bool(forKey: Preferences.remoteTailscaleEnabled) ?? false
        allowsBrowserTools = store?.object(forKey: Preferences.remoteBrowserToolsEnabled) as? Bool ?? true
        allowsBrowserNetworkCapture = store?.object(forKey: Preferences.remoteBrowserNetworkCaptureEnabled) as? Bool ?? true
        allowsDeviceSound = store?.object(forKey: Preferences.remoteDeviceSoundEnabled) as? Bool ?? DeviceSoundHub.defaultEnabled
        allowsBrowserMicrophone = store?.bool(forKey: Preferences.remoteBrowserMicrophone) ?? false
        allowsBrowserSavedPasscodes = store?.bool(forKey: Preferences.remoteBrowserSavedPasscodes) ?? false
        status = .stopped
        pairing = .closed
        clients = []
        // Before the server starts, so it starts with them.
        applyPolicy()
    }

    func setDeviceOrder(_ order: @escaping RemoteDeviceOrder) {
        deviceOrder = order
        service.setDeviceOrder(order)
    }

    private func applyPolicy() {
        applyBrowserHosts()
        service.setAllowsBrowserNetwork(servesBrowserNetwork)
        service.setAllowsTailscale(servesTailscale)
        service.setAllowsBrowserTools(allowsBrowserTools)
        service.setAllowsBrowserNetworkCapture(allowsBrowserNetworkCapture)
        service.setAllowsDeviceSound(allowsDeviceSound)
        service.setAllowsBrowserMicrophone(allowsBrowserMicrophone)
        if let deviceOrder { service.setDeviceOrder(deviceOrder) }
    }

    isolated deinit {
        for task in tasks { task.cancel() }
    }

    /// At launch: turns the server on when the switch was left on. Reads nothing otherwise.
    func start() {
        if isEnabled { transition(to: true) }
    }

    /// Reads the paired devices and starts following the service, once. Called when the Remote
    /// pane or the menu shows it.
    func load() {
        guard !isLoaded else { return }
        do {
            try service.load()
        } catch {
            failure = error.localizedDescription
            return
        }
        isLoaded = true
        failure = nil
        status = service.status
        pairing = service.pairingState
        clients = service.pairedClients
        browser = service.browserStatus
        browserNetwork = service.browserNetworkStatus
        tailnet = service.tailnetNames
        let browserUpdates = service.browserStatusUpdates()
        let networkUpdates = service.browserNetworkStatusUpdates()
        let tailnetUpdates = service.tailnetUpdates()
        let statusUpdates = service.statusUpdates()
        let pairingUpdates = service.pairingUpdates()
        let clientUpdates = service.pairedClientUpdates()
        tasks.append(Task { [weak self] in
            for await status in statusUpdates where !Task.isCancelled { self?.apply(status) }
        })
        tasks.append(Task { [weak self] in
            for await browser in browserUpdates where !Task.isCancelled { self?.apply(browser) }
        })
        tasks.append(Task { [weak self] in
            for await network in networkUpdates where !Task.isCancelled { self?.browserNetwork = network }
        })
        tasks.append(Task { [weak self] in
            for await tailnet in tailnetUpdates where !Task.isCancelled { self?.tailnet = tailnet }
        })
        tasks.append(Task { [weak self] in
            for await pairing in pairingUpdates where !Task.isCancelled { self?.apply(pairing) }
        })
        tasks.append(Task { [weak self] in
            for await clients in clientUpdates where !Task.isCancelled { self?.clients = clients }
        })
    }

    /// Turns the server on or off at once and remembers the choice.
    func setEnabled(_ enabled: Bool) {
        guard enabled != isEnabled else { return }
        isEnabled = enabled
        // The person's choice replaces this run's.
        isOnForThisRun = false
        store?.set(enabled, forKey: Preferences.remoteControlEnabled)
        if !enabled, fleet?.isEnabled == true { fleet?.setEnabled(false) }
        transition(to: enabled)
    }

    var canJoinFleet: Bool { isEnabled && !isOnForThisRun }
    private var wantsFleet: Bool { canJoinFleet && fleet?.isEnabled == true }

    @discardableResult
    func joinFleet(address: String, token: String, devices: Set<DeviceOffer.Chosen>? = nil) -> Bool {
        guard canJoinFleet, let fleet, !fleet.isEnabled,
              fleet.join(address: address, token: token, devices: devices) else { return false }
        transition(to: true)
        return true
    }

    func joinFleet(link: String, devices: Set<DeviceOffer.Chosen>?) async -> Bool {
        guard canJoinFleet, let fleet, !fleet.isEnabled, await fleet.join(link: link, devices: devices) else { return false }
        // The link is used up. When remote control was turned off meanwhile, the Mac keeps its
        // place in the fleet and connects once someone turns both on.
        if canJoinFleet { transition(to: true) } else { fleet.setEnabled(false) }
        return true
    }

    /// Changes which devices the fleet gets, and connects again when it is on.
    @discardableResult
    func setFleetDevices(_ devices: Set<DeviceOffer.Chosen>?) -> Bool {
        guard let fleet else { return false }
        guard devices != fleet.devices else { return true }
        guard fleet.setDevices(devices) else { return false }
        if wantsFleet {
            setFleetEnabled(false)
            setFleetEnabled(true)
        }
        return true
    }

    func setFleetEnabled(_ enabled: Bool) {
        guard let fleet, enabled != fleet.isEnabled, !enabled || (canJoinFleet && fleet.origin != nil) else { return }
        fleet.setEnabled(enabled)
        transition(to: isEnabled)
    }

    func setAllowsFleetAgents(_ allowed: Bool) {
        guard !allowed || (wantsFleet && allowsBrowserTools) else { return }
        fleet?.setAllowsAgents(allowed)
    }

    func setAllowsSimulatorNetwork(_ allowed: Bool) {
        guard allowed != allowsSimulatorNetwork,
              !allowed || (wantsFleet && service !== directService && allowsBrowserTools && service.status.isRunning) else { return }
        allowsSimulatorNetwork = allowed
        service.setAllowsSimulatorNetwork(allowed)
    }

    func leaveFleet() {
        guard let fleet else { return }
        let wasEnabled = fleet.isEnabled
        fleet.leave()
        if wasEnabled { transition(to: isEnabled) }
    }

    /// Opens pairing and shows the sheet. Waits for a start still under way. A code a hub
    /// member's browser is probably using (opened moments ago) is left as it is, unless
    /// `replacingMembers` (the sheet's Show a New Code): the sheet then says a member is pairing,
    /// and shows a code of its own once theirs is used, ends, or is no longer fresh
    /// (`RemoteControlServer.freshPairingCode`), when anyone at the Mac may replace it.
    func beginPairing(replacingMembers: Bool = false) {
        guard isEnabled else { return }
        isPairing = true
        lastPaired = nil
        openSheetCode(replacingMembers: replacingMembers)
    }

    private func openSheetCode(replacingMembers: Bool) {
        let previous = lastTransition
        lastTransition = Task { [weak self] in
            await previous?.value
            guard let self, self.isPairing else { return }
            do {
                try self.service.beginPairing(minutes: UInt32(self.pairingMinutes), replacingMembers: replacingMembers)
            } catch RemoteServerError.memberIsPairing {
                // The server says so too (`openForMember`), and the sheet shows it.
                self.openSheetCodeOnceMembersIsStale()
            } catch {
                self.failure = error.localizedDescription
                self.isPairing = false
            }
        }
    }

    /// While the sheet waits for a member's code that is still fresh, asks for its own code again
    /// a second later, and so opens it about a second after the member's is no longer fresh. Each
    /// request refused while the member's code is fresh starts this wait again, and holds the
    /// server's next code for the Mac for as long as a code stays fresh
    /// (`RemoteServerError.heldForTheMac`): asking every second keeps that hold in place, so a
    /// member who asks again as soon as theirs is no longer fresh does not get the code before
    /// the sheet. A code that is used or ends before then changes the published state, and
    /// `apply` opens the sheet's code.
    private func openSheetCodeOnceMembersIsStale() {
        membersCodeWatch?.cancel()
        membersCodeWatch = Task { [weak self, sheetRetryInterval] in
            try? await Task.sleep(for: sheetRetryInterval)
            guard let self, !Task.isCancelled, self.isPairing, self.pairing == .openForMember else { return }
            self.openSheetCode(replacingMembers: false)
        }
    }

    /// The sheet was dismissed: withdraws its code unless a device already used it. A code the hub
    /// opened for a member stays open, for the member's browser: the server tells the two apart
    /// under the lock that opens codes, so one that replaced the sheet's a moment ago is kept.
    func endPairing() {
        guard isPairing else { return }
        isPairing = false
        membersCodeWatch?.cancel()
        membersCodeWatch = nil
        service.cancelPairing()
    }

    /// Whether the server holds a code the hub opened for one of its members: the sheet says so
    /// instead of showing a code. The server never tells the Mac a member's code.
    var pairingIsForMember: Bool { pairing == .openForMember }

    /// Replaces the extra host names with those in `text` (separated by commas or spaces),
    /// remembers the text and applies it to the server at once. Entries that are not names are
    /// kept in the text, so the person can fix them, and listed in `browserAllowedHosts.invalid`.
    func setBrowserAllowedHosts(text: String) {
        browserAllowedHostsText = text
        if text.isEmpty {
            store?.removeObject(forKey: Preferences.remoteBrowserAllowedHosts)
        } else {
            store?.set(text, forKey: Preferences.remoteBrowserAllowedHosts)
        }
        applyBrowserHosts()
    }

    /// Gives the service the person's host names and this run's.
    private func applyBrowserHosts() {
        let applied = service.setBrowserAllowedHosts(BrowserHostList.entries(in: browserAllowedHostsText) + browserHostsForThisRun)
        // The pane lists the person's own entries; this run's names were checked when added.
        let own = BrowserHostList(parsing: BrowserHostList.entries(in: browserAllowedHostsText))
        browserAllowedHosts = BrowserHostList(names: own.names, invalid: applied.invalid)
    }

    /// Whether the page is served on the local network: the person's switch, or this run.
    var servesBrowserNetwork: Bool { allowsBrowserNetwork || browserNetworkForThisRun }

    /// Allows or stops serving the page on the local network, remembers the choice and applies it
    /// at once. The person's choice replaces this run's.
    func setAllowsBrowserNetwork(_ allowed: Bool) {
        let wasServing = servesBrowserNetwork
        browserNetworkForThisRun = false
        if allowed != allowsBrowserNetwork {
            allowsBrowserNetwork = allowed
            if allowed {
                store?.set(true, forKey: Preferences.remoteBrowserNetworkEnabled)
            } else {
                store?.removeObject(forKey: Preferences.remoteBrowserNetworkEnabled)
            }
        }
        if servesBrowserNetwork != wasServing { service.setAllowsBrowserNetwork(allowed) }
    }

    /// Whether the tailnet may connect: the person's switch, or this run.
    var servesTailscale: Bool { allowsTailscale || tailscaleForThisRun }

    /// Allows or stops connections from the tailnet, remembers the choice and applies it at once.
    /// The person's choice replaces this run's.
    func setAllowsTailscale(_ allowed: Bool) {
        let wasServing = servesTailscale
        tailscaleForThisRun = false
        if allowed != allowsTailscale {
            allowsTailscale = allowed
            if allowed {
                store?.set(true, forKey: Preferences.remoteTailscaleEnabled)
            } else {
                store?.removeObject(forKey: Preferences.remoteTailscaleEnabled)
            }
        }
        if servesTailscale != wasServing { service.setAllowsTailscale(allowed) }
    }

    /// Allows or stops a paired browser calling the debugging tools, remembers the choice and
    /// applies it at once. Only the change from the default (on) is kept.
    func setAllowsBrowserTools(_ allowed: Bool) {
        guard allowed != allowsBrowserTools else { return }
        allowsBrowserTools = allowed
        if !allowed {
            setAllowsFleetAgents(false)
            setAllowsSimulatorNetwork(false)
        }
        if allowed {
            store?.removeObject(forKey: Preferences.remoteBrowserToolsEnabled)
        } else {
            store?.set(false, forKey: Preferences.remoteBrowserToolsEnabled)
        }
        service.setAllowsBrowserTools(allowed)
    }

    /// Lets paired browsers hear the devices they show, or stops it, remembers the choice and
    /// applies it at once: off stops every capture, and a simulator plays on this Mac again.
    /// Only a change from the default is kept.
    func setAllowsDeviceSound(_ allowed: Bool) {
        guard allowed != allowsDeviceSound else { return }
        allowsDeviceSound = allowed
        if allowed == DeviceSoundHub.defaultEnabled {
            store?.removeObject(forKey: Preferences.remoteDeviceSoundEnabled)
        } else {
            store?.set(allowed, forKey: Preferences.remoteDeviceSoundEnabled)
        }
        service.setAllowsDeviceSound(allowed)
    }

    func setAllowsBrowserMicrophone(_ allowed: Bool) {
        guard allowed != allowsBrowserMicrophone else { return }
        allowsBrowserMicrophone = allowed
        if allowed { store?.set(true, forKey: Preferences.remoteBrowserMicrophone) }
        else { store?.removeObject(forKey: Preferences.remoteBrowserMicrophone) }
        service.setAllowsBrowserMicrophone(allowed)
    }

    /// Allows or stops a paired browser using a passcode saved without Touch ID, and remembers it.
    func setAllowsBrowserSavedPasscodes(_ allowed: Bool) {
        guard allowed != allowsBrowserSavedPasscodes else { return }
        allowsBrowserSavedPasscodes = allowed
        if allowed { store?.set(true, forKey: Preferences.remoteBrowserSavedPasscodes) }
        else { store?.removeObject(forKey: Preferences.remoteBrowserSavedPasscodes) }
    }

    /// Allows or stops a paired browser capturing network traffic, remembers the choice and
    /// applies it at once. Turning it off stops the captures browsers started. Only the change
    /// from the default (on) is kept.
    func setAllowsBrowserNetworkCapture(_ allowed: Bool) {
        guard allowed != allowsBrowserNetworkCapture else { return }
        allowsBrowserNetworkCapture = allowed
        if allowed {
            store?.removeObject(forKey: Preferences.remoteBrowserNetworkCaptureEnabled)
        } else {
            store?.set(false, forKey: Preferences.remoteBrowserNetworkCaptureEnabled)
        }
        service.setAllowsBrowserNetworkCapture(allowed)
    }

    /// Opens this Mac's remote control page in the default browser. A browser that is not paired
    /// yet pairs by itself with the code in the address, so the pairing sheet stays closed.
    func openInBrowser() {
        guard browser.isRunning else { return }
        browserFailure = nil
        do {
            let opened = try service.beginBrowserPairing(minutes: UInt32(pairingMinutes))
            openURL(opened.url)
        } catch RemoteServerError.memberIsPairing {
            browserFailure = "Could not open the browser: \(Self.memberIsPairingAtTheMac)"
        } catch {
            browserFailure = "Could not open the browser: \(error.localizedDescription)"
        }
    }

    /// Why Open in Browser opened nothing while a hub member's code is fresh: the server's
    /// sentence, with the way the person at the Mac can replace that code at once.
    static let memberIsPairingAtTheMac =
        "A hub member is pairing a browser with this Mac, so no code was opened and theirs was left as it is; ask again in a few seconds, or choose Show a New Code in Pair a Device."

    // MARK: For this run

    /// Turns remote control and browser access on until Tether quits, without saving it in the
    /// person's settings, for `tether headless --remote-browser` and `startBrowserPairing`.
    /// `network` also serves the page over HTTPS on the local network, `tailscale` on the Mac's
    /// tailnet; `extraHosts` are added to the person's host names. Waits for the page (and the
    /// network page) to start. Throws a sentence when the page cannot run, for example when its
    /// port is taken; a network page that cannot run is `networkProblem` instead, and a Mac on no
    /// tailnet `tailnetProblem`, since the page on this Mac still works.
    func startBrowserAccessForThisRun(network: Bool = false, tailscale: Bool = false, extraHosts: [String] = []) async throws -> BrowserAccessForRun {
        let added = BrowserHostList(parsing: extraHosts)
        if let bad = added.invalid.first {
            throw RemoteRefusal("\u{201C}\(bad)\u{201D} is not a host name: give the proxy's name, such as mac.example.ts.net, without a scheme or path.")
        }
        load()
        guard isLoaded else {
            throw RemoteRefusal("Remote control could not start: \(failure ?? "this Mac's remote identity could not be read").")
        }
        let newHosts = added.names.map(\.description).filter { name in
            !browserHostsForThisRun.contains(name) && !browserAllowedHosts.names.map(\.description).contains(name)
        }
        if !newHosts.isEmpty {
            browserHostsForThisRun += newHosts
            applyBrowserHosts()
        }
        if network, !servesBrowserNetwork {
            browserNetworkForThisRun = true
            service.setAllowsBrowserNetwork(true)
        }
        if tailscale, !servesTailscale {
            tailscaleForThisRun = true
            service.setAllowsTailscale(true)
        }
        var turnedOn = false
        if !isEnabled {
            isEnabled = true
            isOnForThisRun = true
            turnedOn = true
            transition(to: true)
        } else if !service.browserStatus.isRunning {
            // On, but the page stopped or failed earlier (its port was taken): starting again
            // retries it.
            transition(to: true)
        }
        await lastTransition?.value
        let service = service
        await waitFor(seconds: 10) {
            if case .failed = service.status { return true }
            return service.browserStatus != .starting && service.browserStatus != .off
        }

        // Leaves remote control as the person had it when this call turned it on and it failed.
        func undo(_ message: String) -> RemoteRefusal {
            if turnedOn, isOnForThisRun {
                isEnabled = false
                isOnForThisRun = false
                transition(to: false)
            }
            return RemoteRefusal(message)
        }
        if case .failed(let message) = service.status {
            throw undo("Remote control could not start: \(message)")
        }
        let page: URL
        switch service.browserStatus {
        case .running(let pageURL):
            page = pageURL
        case .failed(let message):
            throw undo("The browser page could not start on port \(Tether.identity.remoteBrowserPort): \(message)")
        case .off, .starting:
            throw undo("The browser page did not start in time; try again.")
        }

        var networkPages: [URL] = []
        var tailnetPages: [URL] = []
        var fingerprint: String?
        var networkProblem: String?
        var tailnetProblem: String?
        let servesNetwork = servesBrowserNetwork
        let servesTailnet = servesTailscale
        if servesNetwork || servesTailnet {
            // Making the certificate the first time can take a few seconds, and the page server
            // starts again when Tailscale was just allowed.
            await waitFor(seconds: 15) { switch service.browserNetworkStatus {
                case .running(let access): !servesTailnet || !access.tailnetPageURLs.isEmpty || !service.tailnetNames.isAvailable
                case .failed: true
                case .off, .starting: false
                }
            }
            var problem: String?
            switch service.browserNetworkStatus {
            case .running(let access):
                networkPages = access.pageURLs
                tailnetPages = access.tailnetPageURLs
                fingerprint = access.certificateFingerprint
            case .failed(let message): problem = message
            case .starting: problem = "it is still starting; ask again in a moment"
            case .off: problem = "it did not start"
            }
            if servesNetwork { networkProblem = problem }
            if servesTailnet {
                tailnetProblem = problem ?? (tailnetPages.isEmpty ? Self.notOnTailnet : nil)
            }
        }
        var hosts: [String] = []
        for name in browserAllowedHosts.names.map(\.description) + browserHostsForThisRun where !hosts.contains(name) {
            hosts.append(name)
        }
        return BrowserAccessForRun(
            page: page,
            port: page.port.flatMap { UInt16(exactly: $0) } ?? Tether.identity.remoteBrowserPort,
            networkPages: networkPages,
            tailnetPages: tailnetPages,
            certificateFingerprint: fingerprint,
            networkProblem: networkProblem,
            tailnetProblem: tailnetProblem,
            allowedHosts: hosts,
            isOnForThisRun: isOnForThisRun
        )
    }

    /// Turns browser access on as `startBrowserAccessForThisRun` does, then opens a pairing code
    /// for a browser elsewhere and returns it with the page's links.
    /// It never replaces a code that is in use: while the code an earlier call opened has time
    /// left, that one comes back again, and while another code is open (the pairing sheet's for
    /// the iPhone app, or one from Settings ▸ Remote) the call is refused with a sentence and turns
    /// nothing on. So is it while a code the hub opened for a member opened moments ago
    /// (`RemoteControlServer.freshPairingCode`) is open; one older than that was given up on and
    /// is replaced, as the hub replaces it. The code returned is always one this Mac opened; the
    /// Mac is never told a member's.
    func startBrowserPairing(network: Bool = false, tailscale: Bool = false, extraHosts: [String] = []) async throws -> BrowserPairingForRun {
        // Before turning anything on, and again after: the sheet may have opened while the page
        // started.
        _ = try openBrowserPairing()
        let access = try await startBrowserAccessForThisRun(network: network, tailscale: tailscale, extraHosts: extraHosts)
        if let open = try openBrowserPairing() {
            var components = URLComponents(url: access.page, resolvingAgainstBaseURL: false)
            components?.fragment = "pair=\(open.code)"
            let link = components?.url ?? access.page
            return BrowserPairingForRun(access: access, code: open.code, expiresAt: open.expiresAt, attemptsLeft: open.attemptsLeft, link: link)
        }
        let opened: (pairing: RemotePairingState, url: URL)
        do {
            opened = try service.beginBrowserPairing(minutes: UInt32(pairingMinutes))
        } catch RemoteServerError.memberIsPairing {
            // A member's code opened since the look above.
            throw RemoteRefusal(RemoteServerError.memberIsPairing.localizedDescription)
        } catch {
            throw RemoteRefusal("Pairing could not open: \(error.localizedDescription)")
        }
        // What this call opened, not the server's state afterwards: a hub member's code may
        // already have replaced it there.
        guard case .open(let code, _, let expiresAt, let attemptsLeft) = opened.pairing else {
            throw RemoteRefusal("Pairing did not open; try again.")
        }
        browserPairingCode = (code, expiresAt)
        return BrowserPairingForRun(access: access, code: code, expiresAt: expiresAt, attemptsLeft: attemptsLeft, link: opened.url)
    }

    /// The browser pairing code an earlier `startBrowserPairing` opened, while it is open with
    /// time left; nil when no code is open. Throws a sentence while another code is open.
    private func openBrowserPairing() throws -> (code: String, expiresAt: Date, attemptsLeft: Int)? {
        if isPairing {
            throw RemoteRefusal(
                "The pairing sheet in Settings \u{25B8} Remote is open for the iPhone app, so no browser code was opened; ask again once it is closed."
            )
        }
        let code: String
        let attemptsLeft: Int
        switch service.pairingState {
        case .closed, .expired, .paired:
            return nil
        case .openForMember:
            // Left as it is while the member's browser is probably using it; the server decides
            // again as it opens, under its lock.
            if service.memberIsPairing { throw RemoteRefusal(RemoteServerError.memberIsPairing.localizedDescription) }
            return nil
        case .open(let open, _, _, let attempts), .coolingDown(let open, _, _, let attempts):
            code = open
            attemptsLeft = attempts
        }
        if let opened = browserPairingCode, opened.code == code {
            // Ours, but run out a moment before the server noticed: a new one replaces it.
            return opened.expiresAt > Date() ? (code, opened.expiresAt, attemptsLeft) : nil
        }
        throw RemoteRefusal(
            "Another pairing code is open on this Mac, from Settings \u{25B8} Remote, and was left as it is; ask again once it is used, cancelled or expired."
        )
    }

    /// What this run turned on, for a line in Settings ▸ Remote; nil when it turned on nothing.
    var forThisRunText: String? {
        var parts: [String] = []
        if isOnForThisRun { parts.append("remote control") }
        if browserNetworkForThisRun { parts.append("the page on this network") }
        if tailscaleForThisRun { parts.append("connections over Tailscale") }
        if !browserHostsForThisRun.isEmpty { parts.append(browserHostsForThisRun.joined(separator: ", ")) }
        guard !parts.isEmpty else { return nil }
        return "On until Tether quits, for browser pairing from an agent or the tether command: \(parts.formatted(.list(type: .and)))."
    }

    private func waitFor(seconds: Double, until done: () -> Bool) async {
        let deadline = ContinuousClock.now + .seconds(seconds)
        while !done(), ContinuousClock.now < deadline {
            try? await Task.sleep(for: .milliseconds(50))
        }
    }

    /// Forgets a paired device and disconnects it.
    func revoke(_ client: PairedClient) {
        do {
            try service.revoke(client.id)
            if lastPaired?.id == client.id { lastPaired = nil }
        } catch {
            failure = "Could not revoke \(client.name): \(error.localizedDescription)"
        }
    }

    /// Stops the server, before the app quits.
    func stop() {
        setAllowsSimulatorNetwork(false)
        service.stop()
        let previous = lastTransition
        lastTransition = Task { [weak self] in
            await previous?.value
            self?.service.stop()
            await self?.fleet?.stop()
        }
    }

    // MARK: Status

    var health: Health {
        if failure != nil { return .failed }
        switch status {
        case .stopped: return isEnabled ? .working : .off
        case .starting: return .working
        case .running: return .ok
        case .failed: return .failed
        }
    }

    var statusText: String {
        if let failure { return failure }
        switch status {
        case .stopped: return isEnabled ? "Starting…" : "Off"
        case .starting: return "Starting…"
        case .running(let port, let connected):
            let devices = switch connected.count {
            case 0: "no devices connected"
            case 1: "\(connected[0]) connected"
            default: "\(connected.count) devices connected"
            }
            return "Listening on port \(port) · \(devices)"
        case .failed(let message): return "Not available: \(message)"
        }
    }

    /// One line on browser access for the pane: the page's address while it runs, else why not.
    var browserText: String {
        if let browserFailure { return browserFailure }
        switch browser {
        case .off: return isEnabled ? "Starting…" : "Off"
        case .starting: return "Starting…"
        case .running(let pageURL):
            let host = pageURL.host() ?? "localhost"
            return pageURL.port.map { "\(host):\($0)" } ?? host
        case .failed(let message): return "Not available: \(message)"
        }
    }

    /// The second line of the Allow on This Network switch: what it does while off, the address
    /// to open while it runs, else what it waits for or why it failed.
    var browserNetworkText: String {
        guard servesBrowserNetwork else { return "Other devices on this network open the page over HTTPS" }
        switch browserNetwork {
        case .off:
            if !isEnabled { return "Starts when remote control is on" }
            if case .failed = browser { return "Not available: the browser page is not running" }
            return "Starting…"
        case .starting: return "Starting…"
        case .running(let access): return access.pageURLs.first?.absoluteString ?? "Running on port \(access.port)"
        case .failed(let message): return "Not available: \(message)"
        }
    }

    /// While the page is served on the local network: the addresses after the first, for devices
    /// that do not resolve `.local` names.
    var browserNetworkOtherAddresses: [String] {
        guard case .running(let access) = browserNetwork else { return [] }
        return access.pageURLs.dropFirst().map(\.absoluteString)
    }

    /// How a Mac on no tailnet is described.
    static let notOnTailnet = "Tailscale is not connected on this Mac"

    /// The second line of the Allow over Tailscale switch: what it does while off, the page's
    /// address on the tailnet while it runs, else what it waits for or why not.
    var browserTailscaleText: String {
        let described = "Devices on your tailnet open the page over HTTPS and connect the iPhone app"
        // The tailnet is read only while remote control runs.
        let onNoTailnet = status.isRunning && !tailnet.isAvailable
        guard servesTailscale else { return onNoTailnet ? "\(described). \(Self.notOnTailnet)." : described }
        if !isEnabled { return "Starts when remote control is on" }
        if onNoTailnet { return Self.notOnTailnet }
        switch browserNetwork {
        case .running(let access):
            if let page = access.tailnetPageURL { return page.absoluteString }
            return status.isRunning ? Self.notOnTailnet : "Starting…"
        case .off:
            if case .failed = browser { return "Not available: the browser page is not running" }
            return "Starting…"
        case .starting: return "Starting…"
        case .failed(let message): return "Not available: \(message)"
        }
    }

    /// While the page is served on the tailnet: the addresses after the first.
    var browserTailscaleOtherAddresses: [String] {
        guard servesTailscale, case .running(let access) = browserNetwork else { return [] }
        return access.tailnetPageURLs.dropFirst().map(\.absoluteString)
    }

    /// While the page is served on the network: its certificate's SHA-256 fingerprint.
    var browserNetworkFingerprint: String? {
        guard case .running(let access) = browserNetwork else { return nil }
        return access.certificateFingerprint
    }

    /// While the page is served with a certificate that replaced an earlier one in this run: a
    /// sentence saying so, since browsers that accepted the old one warn again.
    var browserNetworkCertificateChange: String? {
        guard case .running(let access) = browserNetwork, access.replacedFingerprint != nil else { return nil }
        return "The certificate changed to name this Mac\u{2019}s current names. Browsers that accepted the old one warn again: compare the new fingerprint."
    }

    /// The names of the devices connected now.
    var connectedNames: [String] {
        if case .running(_, let connected) = status { return connected }
        return []
    }

    // MARK: Updates

    private func apply(_ status: RemoteServerStatus) {
        // A server that stops takes pairing with it. Only a change counts: the stream first
        // replays the status it had when the model subscribed.
        let stopped = status == .stopped && self.status != .stopped
        self.status = status
        if stopped { isPairing = false }
    }

    private func apply(_ browser: BrowserAccessStatus) {
        // A new status supersedes an earlier failure to open the page.
        self.browser = browser
        browserFailure = nil
    }

    private func apply(_ pairing: RemotePairingState) {
        let memberWasPairing = self.pairing == .openForMember
        self.pairing = pairing
        if case .paired(let client) = pairing {
            lastPaired = client
            // A member's browser pairing with the hub's code is not what the sheet waits for.
            if client.member == nil { isPairing = false }
        }
        guard isPairing else { return }
        if memberWasPairing {
            // The sheet waited while a member's code was in use. Theirs is used or gone now, so
            // it shows a code of its own.
            switch pairing {
            case .closed, .expired, .paired: openSheetCode(replacingMembers: false)
            case .open, .coolingDown, .openForMember: break
            }
        } else if pairing == .openForMember {
            // A member's code replaced the sheet's. The sheet asks for its own again: refused while
            // the member's is fresh, it then waits for theirs as when it found one open, and has
            // the next code.
            openSheetCode(replacingMembers: false)
        }
    }

    private func transition(to enabled: Bool) {
        setAllowsSimulatorNetwork(false)
        // Chain transitions so a quick off-on cannot run stop after start.
        let previous = lastTransition
        let useFleet = enabled && wantsFleet
        if enabled, !useFleet, service === directService { load() }
        lastTransition = Task { [weak self] in
            await previous?.value
            guard let self, !useFleet || wantsFleet else { return }
            if let fleet, useFleet, service === directService {
                service.stop()
                do {
                    switchHost(to: try await fleet.prepare())
                } catch {
                    failure = error.localizedDescription
                    return
                }
            } else if let fleet, !useFleet, service !== directService {
                await fleet.stop()
                switchHost(to: directService)
            }
            if enabled {
                guard isEnabled, useFleet == wantsFleet else { return }
                do {
                    load()
                    try await service.start()
                    if isLoaded { failure = nil }
                    if useFleet, wantsFleet { fleet?.start() }
                } catch {
                    if useFleet, let fleet {
                        await fleet.stop()
                        switchHost(to: directService)
                        fleet.startFailed()
                    }
                    failure = "Could not start: \(error.localizedDescription)"
                }
            } else {
                isPairing = false
                service.stop()
                if isLoaded { failure = nil }
            }
        }
    }

    private func switchHost(to next: any RemoteControlService) {
        for task in tasks { task.cancel() }
        tasks = []
        membersCodeWatch?.cancel()
        membersCodeWatch = nil
        isLoaded = false
        isPairing = false
        lastPaired = nil
        browserPairingCode = nil
        status = .stopped
        browser = .off
        browserNetwork = .off
        clients = []
        pairing = .closed
        service = next
        applyPolicy()
        load()
    }
}

/// How a browser reaches remote control once `RemoteModel.startBrowserAccessForThisRun` has
/// turned it on.
struct BrowserAccessForRun: Equatable, Sendable {
    /// `http://localhost:<port>/`.
    var page: URL
    var port: UInt16
    /// The page over HTTPS on each local network address, while that runs.
    var networkPages: [URL] = []
    /// The page over HTTPS under the MagicDNS name and each tailnet IPv4 address, while Tailscale
    /// is allowed and the Mac is on a tailnet.
    var tailnetPages: [URL] = []
    var certificateFingerprint: String?
    /// Why the network page is not running when it was asked for.
    var networkProblem: String?
    /// Why the page cannot be reached over Tailscale when that was asked for, such as a Mac on no
    /// tailnet.
    var tailnetProblem: String?
    /// Every host name a proxy may use for the page: the person's and this run's.
    var allowedHosts: [String] = []
    /// Remote control is on for this run only, not by the person's switch.
    var isOnForThisRun: Bool

    /// The SSH command that brings the page to another machine's `localhost`.
    var sshForward: String { "ssh -L \(port):localhost:\(port) <this Mac>" }
}

/// An open pairing code with the page's links, from `RemoteModel.startBrowserPairing`.
struct BrowserPairingForRun: Equatable, Sendable {
    var access: BrowserAccessForRun
    var code: String
    var expiresAt: Date
    var attemptsLeft: Int
    /// The page on this Mac with the code in it: `http://localhost:<port>/#pair=<code>`.
    var link: URL

    /// The network pages with the code in them.
    var networkLinks: [URL] { access.networkPages.compactMap(withCode) }

    /// The tailnet pages with the code in them.
    var tailnetLinks: [URL] { access.tailnetPages.compactMap(withCode) }

    private func withCode(_ page: URL) -> URL? {
        var components = URLComponents(url: page, resolvingAgainstBaseURL: false)
        components?.fragment = "pair=\(code)"
        return components?.url
    }
}

/// Why remote control or pairing could not be turned on for this run, as a sentence.
struct RemoteRefusal: LocalizedError, Equatable {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}
