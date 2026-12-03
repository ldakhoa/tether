import Foundation
import Network
import Observation
import TetherRemoteClient
import UIKit

/// Where the app stands with the Mac.
enum ConnectionState: Equatable {
    case disconnected
    case connecting(String)
    case connected
    /// The connection dropped; the app retries on its own and offers a button.
    case lost(String)
}

/// The app's state: Macs found and paired, the open session, and its devices.
@MainActor
@Observable
final class AppModel {
    let launch: LaunchOptions
    private(set) var credentials: ClientCredentials?
    private(set) var setupError: String?

    private let browser = RemoteBrowser()
    private(set) var discovered: [DiscoveredMac] = []
    private(set) var browserProblem: String?
    private(set) var pairedMacs: [PairedMac] = []

    private(set) var session: RemoteSession?
    private(set) var connection: ConnectionState = .disconnected
    /// The Mac the session is (or was last) with.
    private(set) var currentMac: PairedMac?
    private(set) var devices: [RemoteDevice] = []
    var selectedDeviceID: String?
    /// Devices with a boot or shutdown on its way.
    private(set) var busyDevices: Set<String> = []
    /// Something went wrong that the person should read.
    var alert: String?
    /// A Mac to pair with, from a scanned or opened pairing link.
    var pendingPairing: PairingRequest?

    private var sessionTasks: [Task<Void, Never>] = []
    private var reconnectTask: Task<Void, Never>?
    private var started = false

    init(launch: LaunchOptions = .current) {
        self.launch = launch
        let store = KeychainSecureStore(service: ClientCredentials.keychainService)
        do {
            if launch.resetPairings {
                for account in ["client-identity", "paired-macs"] { try? store.remove(account) }
            }
            credentials = try ClientCredentials(store: store, deviceName: UIDevice.current.name)
        } catch {
            setupError = error.localizedDescription
        }
    }

    // MARK: Discovery

    func start() {
        guard !started, let credentials else { return }
        started = true
        browser.start()
        let found = browser.updates()
        let browserStates = browser.stateUpdates()
        Task { [weak self] in
            for await macs in found {
                self?.discovered = macs
                self?.discoveredChanged()
            }
        }
        Task { [weak self] in
            for await state in browserStates {
                if case .failed(let message) = state { self?.browserProblem = message } else { self?.browserProblem = nil }
            }
        }
        Task { [weak self] in
            for await macs in credentials.pairedMacUpdates() {
                self?.pairedMacs = macs
            }
        }
        // The self-check pairs and connects through its own steps, so it can report each one.
        if launch.selfCheck { return }
        if let code = launch.pairCode {
            Task { await self.pairFromLaunchArguments(code: code) }
        } else if let host = launch.host, let mac = credentials.pairedMacs.first {
            Task { await self.connect(to: mac, at: host) }
        }
    }

    private func pairFromLaunchArguments(code: String) async {
        if let host = launch.host {
            await pair(code: code, at: host, name: "Mac")
            return
        }
        // Wait for a Mac to show up on the network.
        for _ in 0..<100 {
            if let mac = discovered.first {
                await pair(code: code, at: mac.endpoint, name: mac.name)
                return
            }
            try? await Task.sleep(for: .milliseconds(100))
        }
        alert = "No Mac with Tether was found on the local network."
    }

    /// The address of a paired Mac when it is on the network now.
    func endpoint(for mac: PairedMac) -> NWEndpoint? {
        if let host = launch.host { return host }
        return discovered.first { $0.id == mac.id }?.endpoint
    }

    func isReachable(_ mac: PairedMac) -> Bool { endpoint(for: mac) != nil }

    /// Discovered Macs this device has not paired with.
    var unpairedMacs: [DiscoveredMac] {
        discovered.filter { found in !pairedMacs.contains { $0.id == found.id } }
    }

    private func discoveredChanged() {
        // Reconnect as soon as the Mac we lost shows up again.
        if case .lost = connection, let mac = currentMac, let endpoint = endpoint(for: mac) {
            Task { await connect(to: mac, at: endpoint) }
        }
    }

    // MARK: Pairing and connecting

    func pair(code: String, at endpoint: NWEndpoint, name: String) async {
        guard let credentials else { return }
        let normalized = remoteNormalizeCode(input: code)
        connection = .connecting(name)
        do {
            let session = try await RemoteSession.pair(code: normalized, at: endpoint, credentials: credentials)
            adopt(session)
        } catch {
            connection = .disconnected
            alert = error.localizedDescription
        }
    }

    /// Pairs from a `tether-remote://pair?…` link (the Mac's QR code).
    func handle(url: URL) {
        guard let link = remoteParsePairingUri(uri: url.absoluteString) else {
            alert = "That is not a Tether pairing code."
            return
        }
        pendingPairing = PairingRequest(hostID: link.hostId, name: link.hostName, code: link.code)
    }

    /// Finishes a pairing request once its Mac is on the network.
    func pair(_ request: PairingRequest) async {
        let endpoint = launch.host ?? discovered.first { $0.id == request.hostID }?.endpoint
        guard let endpoint else {
            alert = "\(request.name) is not on this network. Make sure both are on the same Wi-Fi."
            return
        }
        await pair(code: request.code, at: endpoint, name: request.name)
    }

    func connect(to mac: PairedMac) async {
        guard let endpoint = endpoint(for: mac) else {
            alert = "\(mac.name) is not on this network. Open Tether on the Mac and turn on Remote."
            return
        }
        await connect(to: mac, at: endpoint)
    }

    private func connect(to mac: PairedMac, at endpoint: NWEndpoint) async {
        guard let credentials, session == nil else { return }
        if case .connecting = connection { return }
        currentMac = mac
        connection = .connecting(mac.name)
        do {
            adopt(try await RemoteSession.connect(to: mac, at: endpoint, credentials: credentials))
        } catch let rejection as Rejection where rejection == .notPaired || rejection == .authenticationFailed {
            try? credentials.forget(mac.id)
            connection = .disconnected
            alert = rejection.localizedDescription
        } catch {
            connection = .lost(error.localizedDescription)
            scheduleReconnect()
        }
    }

    private func adopt(_ session: RemoteSession) {
        reconnectTask?.cancel()
        self.session = session
        currentMac = session.mac
        connection = .connected
        sessionTasks.forEach { $0.cancel() }
        sessionTasks = [
            Task { [weak self] in
                for await devices in session.deviceUpdates() {
                    self?.devicesChanged(devices)
                }
            },
            Task { [weak self] in
                for await state in session.stateUpdates() {
                    if case .closed(let reason) = state { self?.sessionClosed(session, reason: reason) }
                }
            },
        ]
    }

    private func devicesChanged(_ devices: [RemoteDevice]) {
        self.devices = devices
        if selectedDeviceID == nil, let wanted = launch.device {
            selectedDeviceID = devices.first { $0.id == wanted || $0.name == wanted }?.id
        }
        if let selected = selectedDeviceID, !devices.contains(where: { $0.id == selected }) {
            selectedDeviceID = nil
        }
    }

    private func sessionClosed(_ closed: RemoteSession, reason: RemoteCloseReason) {
        guard session === closed else { return }
        session = nil
        busyDevices = []
        switch reason {
        case .closedByClient:
            connection = .disconnected
        case .revoked:
            connection = .disconnected
            devices = []
            selectedDeviceID = nil
            alert = reason.message
        case .hostStopped, .connectionLost:
            connection = .lost(reason.message)
            scheduleReconnect()
        }
    }

    /// Tries again every few seconds while the connection is lost.
    private func scheduleReconnect() {
        reconnectTask?.cancel()
        reconnectTask = Task { [weak self] in
            for attempt in 0..<20 {
                try? await Task.sleep(for: .seconds(min(2 * (attempt + 1), 10)))
                guard let self, !Task.isCancelled else { return }
                guard case .lost = self.connection, let mac = self.currentMac else { return }
                if let endpoint = self.endpoint(for: mac) { await self.connect(to: mac, at: endpoint) }
                if self.connection == .connected { return }
            }
        }
    }

    func reconnect() {
        guard let mac = currentMac else { return }
        Task { await connect(to: mac) }
    }

    func disconnect() {
        reconnectTask?.cancel()
        session?.close()
        session = nil
        connection = .disconnected
        devices = []
        selectedDeviceID = nil
    }

    func forget(_ mac: PairedMac) {
        if currentMac?.id == mac.id { disconnect(); currentMac = nil }
        try? credentials?.forget(mac.id)
    }

    // MARK: Devices

    var selectedDevice: RemoteDevice? { devices.first { $0.id == selectedDeviceID } }

    func boot(_ device: RemoteDevice) { run(device, "boot") { try await $0.boot(device.id) } }
    func shutdown(_ device: RemoteDevice) { run(device, "shut down") { try await $0.shutdown(device.id) } }

    private func run(_ device: RemoteDevice, _ verb: String, _ operation: @escaping (RemoteSession) async throws -> Void) {
        guard let session else { return }
        busyDevices.insert(device.id)
        Task {
            defer { busyDevices.remove(device.id) }
            do {
                try await operation(session)
            } catch {
                alert = "Could not \(verb) \(device.name). \(error.localizedDescription)"
            }
        }
    }
}

/// A Mac and code to pair with, from a QR code or link.
struct PairingRequest: Identifiable, Equatable {
    let hostID: String
    let name: String
    let code: String
    var id: String { hostID + code }
}
