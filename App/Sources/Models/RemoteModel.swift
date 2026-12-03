import Foundation
import Observation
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
    private(set) var pairing: RemotePairingState
    private(set) var clients: [PairedClient]
    /// Why loading, starting or revoking failed, when the service threw.
    private(set) var failure: String?
    /// Whether the pairing sheet is up. Closes by itself when a device pairs or the server stops.
    private(set) var isPairing = false
    /// The device that paired last while Settings was open, to say so in the pane.
    private(set) var lastPaired: PairedClient?

    let service: any RemoteControlService
    private let store: UserDefaults?
    @ObservationIgnored private var tasks: [Task<Void, Never>] = []
    @ObservationIgnored private var lastTransition: Task<Void, Never>?
    @ObservationIgnored private var isLoaded = false

    /// - Parameters:
    ///   - store: where the switch is remembered; nil (the demo, the tests) remembers nothing.
    ///   - enabled: the switch's state when the store holds none.
    init(service: any RemoteControlService, store: UserDefaults?, enabled: Bool = false) {
        self.service = service
        self.store = store
        isEnabled = store?.object(forKey: Preferences.remoteControlEnabled) as? Bool ?? enabled
        status = .stopped
        pairing = .closed
        clients = []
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
        let statusUpdates = service.statusUpdates()
        let pairingUpdates = service.pairingUpdates()
        let clientUpdates = service.pairedClientUpdates()
        tasks.append(Task { [weak self] in
            for await status in statusUpdates { self?.apply(status) }
        })
        tasks.append(Task { [weak self] in
            for await pairing in pairingUpdates { self?.apply(pairing) }
        })
        tasks.append(Task { [weak self] in
            for await clients in clientUpdates { self?.clients = clients }
        })
    }

    /// Turns the server on or off at once and remembers the choice.
    func setEnabled(_ enabled: Bool) {
        guard enabled != isEnabled else { return }
        isEnabled = enabled
        store?.set(enabled, forKey: Preferences.remoteControlEnabled)
        transition(to: enabled)
    }

    /// Opens pairing and shows the sheet. Waits for a start still under way.
    func beginPairing() {
        guard isEnabled else { return }
        isPairing = true
        lastPaired = nil
        let previous = lastTransition
        lastTransition = Task { [weak self] in
            await previous?.value
            guard let self, self.isPairing else { return }
            do {
                try self.service.beginPairing()
            } catch {
                self.failure = error.localizedDescription
                self.isPairing = false
            }
        }
    }

    /// The sheet was dismissed: withdraws the code unless a device already used it.
    func endPairing() {
        guard isPairing else { return }
        isPairing = false
        switch pairing {
        case .open, .coolingDown, .expired: service.cancelPairing()
        case .closed, .paired: break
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
        service.stop()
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

    private func apply(_ pairing: RemotePairingState) {
        self.pairing = pairing
        if case .paired(let client) = pairing {
            lastPaired = client
            isPairing = false
        }
    }

    private func transition(to enabled: Bool) {
        // Chain transitions so a quick off-on cannot run stop after start.
        let previous = lastTransition
        let service = service
        if enabled { load() }
        lastTransition = Task { [weak self] in
            await previous?.value
            if enabled {
                do {
                    try await service.start()
                    if self?.isLoaded == true { self?.failure = nil }
                } catch {
                    self?.failure = "Could not start: \(error.localizedDescription)"
                }
            } else {
                self?.isPairing = false
                service.stop()
                if self?.isLoaded == true { self?.failure = nil }
            }
        }
    }
}
