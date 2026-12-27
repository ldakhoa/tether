import Foundation
import Observation
import TetherCore
import TetherHubLink
import TetherRemoteHost

@MainActor
@Observable
final class FleetModel {
    static let account = "fleet-enrollment"
    /// Written and removed to see whether the store takes a token.
    private static let trialAccount = "fleet-enrollment-trial"

    private let hosting: FleetHosting
    private let secrets: any RemoteSecureStore
    private let preferences: UserDefaults?
    private(set) var isEnabled: Bool
    private(set) var allowsAgents = false
    /// What agents may use of this Mac for a device they hold, while they are allowed at all.
    private(set) var holdExtras: HubLink.HoldExtras = []
    private(set) var usbDevices: [FleetUSBDevices.Choice] = []
    @ObservationIgnored private var usb: FleetUSBDevices?
    private(set) var origin: String?
    /// The simulators and emulators the fleet gets; nil is all of them.
    private(set) var devices: Set<DeviceOffer.Chosen>?
    /// Whether a link is being used now.
    private(set) var isJoining = false
    private(set) var failure: String?
    private(set) var status = "Off"
    private(set) var health = RemoteModel.Health.off
    private(set) var pairingNotice: String?
    private(set) var needsRemoval = false
    @ObservationIgnored private var link: (any FleetLink)?
    @ObservationIgnored private var tasks: [Task<Void, Never>] = []

    init(hosting: FleetHosting, secrets: any RemoteSecureStore, preferences: UserDefaults?) {
        self.hosting = hosting
        self.secrets = secrets
        self.preferences = preferences
        isEnabled = preferences?.bool(forKey: Preferences.remoteFleetEnabled) == true
    }

    isolated deinit {
        usb?.reset()
        for task in tasks { task.cancel() }
    }

    var persists: Bool { preferences != nil }

    func load() {
        guard origin == nil, failure == nil else { return }
        _ = read()
    }

    private func read() -> FleetEnrollment? {
        do {
            let saved = try secrets.codable(FleetEnrollment.self, for: Self.account)?.validated()
            origin = saved?.origin
            devices = saved?.devices
            needsRemoval = false
            if saved == nil, isEnabled {
                setEnabled(false)
                failure = "The saved host token is missing. Join again with this Mac’s token."
            } else {
                failure = nil
            }
            return saved
        } catch {
            failure = "Could not read the saved fleet. Check Keychain access or leave the fleet and join again."
            needsRemoval = true
            return nil
        }
    }

    /// Joins with a link, which works once: what could fail on this Mac is tried before it is used.
    func join(link text: String, devices: Set<DeviceOffer.Chosen>?) async -> Bool {
        guard !isJoining else { return false }
        isJoining = true
        defer { isJoining = false }
        failure = nil
        let link: FleetJoinLink
        do {
            link = try FleetJoinLink(text)
        } catch {
            failure = error.localizedDescription
            return false
        }
        do {
            try secrets.set(Data(), for: Self.trialAccount)
            try secrets.remove(Self.trialAccount)
        } catch {
            failure = "This Mac could not save a host token, so the link was not used. Check Keychain access and try again."
            return false
        }
        do {
            return join(address: link.origin, token: try await hosting.exchange(link), devices: devices)
        } catch {
            failure = error.localizedDescription
            return false
        }
    }

    /// Changes which simulators and emulators the fleet gets. The next connection offers them.
    func setDevices(_ devices: Set<DeviceOffer.Chosen>?) -> Bool {
        guard var enrollment = read() else { return false }
        enrollment.devices = devices
        do {
            try secrets.setCodable(enrollment, for: Self.account)
        } catch {
            failure = "Could not save the choice, so the fleet gets the same devices as before. Check Keychain access and try again."
            return false
        }
        self.devices = devices
        return true
    }

    func join(address: String, token: String, devices: Set<DeviceOffer.Chosen>? = nil) -> Bool {
        let enrollment: FleetEnrollment
        do {
            enrollment = try FleetEnrollment(address: address, token: token, devices: devices)
        } catch {
            failure = error.localizedDescription
            return false
        }
        do {
            try secrets.setCodable(enrollment, for: Self.account)
        } catch {
            failure = "Could not save this Mac’s host token. Check Keychain access and try again."
            return false
        }
        origin = enrollment.origin
        self.devices = devices
        needsRemoval = false
        setEnabled(true)
        return true
    }

    func setEnabled(_ enabled: Bool) {
        isEnabled = enabled
        if !enabled {
            allowsAgents = false
            holdExtras = []
            resetUSB()
        }
        preferences?.set(enabled, forKey: Preferences.remoteFleetEnabled)
        failure = nil
    }

    func leave() {
        setEnabled(false)
        do {
            try secrets.remove(Self.account)
            origin = nil
            devices = nil
            needsRemoval = false
        } catch {
            needsRemoval = true
            failure = "Fleet access is off, but the saved token could not be removed. Check Keychain access and try again."
        }
    }

    func prepare() async throws -> any RemoteControlService {
        guard let enrollment = read() else { throw RemoteRefusal(failure ?? "Join a fleet first.") }
        show("Starting…", .working)
        let connection: FleetConnection
        do {
            connection = try await hosting.make(enrollment)
            try await hosting.host.activate(connection)
        } catch {
            let message = "Could not prepare this Mac for the fleet. Turn fleet access off and on to retry."
            show(message, .failed)
            throw RemoteRefusal(message)
        }
        link = connection.link
        usb = connection.usb
        let updates = connection.link.statusUpdates()
        let events = connection.link.events()
        tasks = [
            Task { [weak self] in
                for await status in updates {
                    guard !Task.isCancelled else { return }
                    self?.apply(status, enrollment: enrollment)
                }
            },
            Task { [weak self] in
                for await event in events {
                    guard !Task.isCancelled else { return }
                    switch event {
                    case .pairingStarted(let requester):
                        self?.pairingNotice = "Pairing requested by \(enrollment.display(requester))."
                    case .pairingRefused(let requester, let reason):
                        self?.pairingNotice = "Pairing refused for \(enrollment.display(requester)): \(enrollment.display(reason))"
                    }
                }
            },
        ]
        if let usb {
            let changes = usb.choiceUpdates()
            tasks.append(Task { [weak self] in
                for await _ in changes {
                    guard !Task.isCancelled, let self, self.usb === usb else { return }
                    usbDevices = usb.choices
                }
            })
        }
        return connection.service
    }

    var sharesUSB: Bool { usbDevices.contains(where: \.shared) }

    @discardableResult
    func shareUSB(_ choice: FleetUSBDevices.Choice) -> Bool {
        guard isEnabled, health == .ok, !allowsAgents, let usb, usb.share(choice) else { return false }
        usbDevices = usb.choices
        return true
    }

    func stopSharingUSB(_ choice: FleetUSBDevices.Choice) {
        usb?.unshare(choice)
        usbDevices = usb?.choices ?? []
    }

    private func resetUSB() {
        usb?.reset()
        usbDevices = usb?.choices ?? []
    }

    func setAllowsAgents(_ allowed: Bool) {
        guard isEnabled, allowed != allowsAgents, !allowed || !sharesUSB else { return }
        if allowed { resetUSB() }
        allowsAgents = allowed
        if !allowed { holdExtras = [] }
        link?.setAllowsAgents(allowed, extras: holdExtras)
    }

    func setHoldExtra(_ extra: HubLink.HoldExtras, allowed: Bool) {
        guard allowsAgents, allowed != holdExtras.isSuperset(of: extra) else { return }
        if allowed { holdExtras.formUnion(extra) } else { holdExtras.subtract(extra) }
        link?.setAllowsAgents(true, extras: holdExtras)
    }

    func start() {
        link?.setAllowsAgents(allowsAgents, extras: holdExtras)
        link?.start()
    }

    func startFailed() {
        show("Remote control could not start. Turn fleet access off and on to retry.", .failed)
    }

    func stop() async {
        allowsAgents = false
        holdExtras = []
        usb?.reset()
        usb = nil
        usbDevices = []
        for task in tasks { task.cancel() }
        tasks = []
        link = nil
        pairingNotice = nil
        show("Off", .off)
        await hosting.host.stop()
    }

    private func show(_ text: String, _ health: RemoteModel.Health) {
        if self.health == .ok, health != .ok { resetUSB() }
        status = text
        self.health = health
    }

    private func apply(_ status: HubLinkStatus, enrollment: FleetEnrollment) {
        switch status {
        case .waitingForPage: show("Waiting for browser access…", .working)
        case .connecting: show("Connecting…", .working)
        case .connected(_, let name): show("Connected as \(enrollment.display(name))", .ok)
        case .refused(let reason, let delay):
            show("Refused: \(enrollment.display(reason)) Retrying in \(delay.components.seconds) seconds.", .failed)
        case .disconnected(let reason, let delay):
            show("Disconnected: \(enrollment.display(reason)) Retrying in \(delay.components.seconds) seconds.", .failed)
        case .failed(let reason): show("Could not connect: \(enrollment.display(reason))", .failed)
        case .stopped: show("Off", .off)
        }
    }
}
