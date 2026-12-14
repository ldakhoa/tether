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
    /// The last boot or shutdown that failed, per device, shown next to that device.
    private(set) var deviceFailures: [String: DeviceFailure] = [:]
    /// Changes with each boot or shutdown that ends, for haptic feedback.
    private(set) var deviceActionResult: DeviceActionResult?

    /// Why the last pairing failed, shown in the pairing sheet that asked for it.
    var pairingError: String?
    /// Something about the Macs to read, shown at the top of the list of Macs: a pairing that
    /// ended, a link that was not a pairing link, a Mac that was not found.
    var macsNotice: String?
    /// Why connecting to a paired Mac did not work, shown in that Mac's row.
    private(set) var macProblems: [String: String] = [:]
    /// A pairing link that was scanned or opened, shown in a sheet over everything.
    var pendingLink: PairingLink?
    /// The demo's made-up Mac is open (`DemoMac`): its devices are listed with no session, and
    /// boots and shutdowns finish here.
    private(set) var isDemo = false
    private var demoTasks: [Task<Void, Never>] = []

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
        if launch.demo, !started, !isDemo { startDemo() }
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
            Task { await self.connect(to: mac, at: [host]) }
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
                if let pairingError {
                    macsNotice = pairingError
                    self.pairingError = nil
                }
                return
            }
            try? await Task.sleep(for: .milliseconds(100))
        }
        macsNotice = "No Mac with Tether was found on this network. Open Tether on the Mac and turn on Remote Control."
    }

    /// The address of a paired Mac when it is on the network now.
    func endpoint(for mac: PairedMac) -> NWEndpoint? {
        if let host = launch.host { return host }
        return discovered.first { $0.id == mac.id }?.endpoint
    }

    /// Where to try a paired Mac, in order: where Bonjour sees it, then the addresses it was
    /// reached at before (such as its name on a Tailscale tailnet, where Bonjour does not reach).
    func endpoints(for mac: PairedMac) -> [NWEndpoint] {
        if let host = launch.host { return [host] }
        return MacEndpoints.candidates(nearby: endpoint(for: mac), addresses: mac.lastAddresses)
    }

    /// Bonjour sees the Mac on this network now.
    func isNearby(_ mac: PairedMac) -> Bool { endpoint(for: mac) != nil }

    /// The Mac is nearby, or has an address to try.
    func isReachable(_ mac: PairedMac) -> Bool { !endpoints(for: mac).isEmpty }

    /// Discovered Macs this device has not paired with.
    var unpairedMacs: [DiscoveredMac] {
        discovered.filter { found in !pairedMacs.contains { $0.id == found.id } }
    }

    private func discoveredChanged() {
        macProblems = macProblems.filter { id, _ in !discovered.contains { $0.id == id } }
        // Reconnect as soon as the Mac we lost shows up again.
        if case .lost = connection, let mac = currentMac, let endpoint = endpoint(for: mac) {
            Task { await connect(to: mac, at: [endpoint]) }
        }
    }

    // MARK: Pairing and connecting

    func pair(code: String, at endpoint: NWEndpoint, name: String) async {
        await pair(code: code, at: [endpoint], name: name)
    }

    /// Pairs at the first of `endpoints` that answers. A wrong code ends the tries. Returns the
    /// error that ended them, also shown as `pairingError`.
    @discardableResult
    func pair(code: String, at endpoints: [NWEndpoint], name: String) async -> (any Error)? {
        guard let credentials else { return nil }
        let normalized = remoteNormalizeCode(input: code)
        pairingError = nil
        macsNotice = nil
        connection = .connecting(name)
        flowLog.log("pairing started")
        do {
            let session = try await MacEndpoints.firstThatOpens(endpoints) { endpoint in
                try await RemoteSession.pair(
                    code: normalized, at: endpoint, credentials: credentials, timeout: Self.timeout(trying: endpoints)
                )
            }
            flowLog.log("paired")
            adopt(session)
            return nil
        } catch {
            flowLog.log("pairing failed")
            connection = .disconnected
            pairingError = error.localizedDescription
            return error
        }
    }

    /// Pairs from a `tether-remote://pair?…` link (the Mac's QR code).
    func handle(url: URL) {
        flowLog.log("pairing link opened")
        pairingError = nil
        pendingLink = PairingRequest(url: url).map(PairingLink.pair) ?? .notTether
    }

    /// Finishes a pairing request: where Bonjour sees its Mac, else at the addresses the link
    /// gave (the Mac's tailnet name and addresses when it allows Tailscale). The link's addresses
    /// are kept for connecting again.
    func pair(_ request: PairingRequest) async {
        let nearby = launch.host ?? discovered.first { $0.id == request.hostID }?.endpoint
        let endpoints = MacEndpoints.candidates(nearby: nearby, addresses: request.addresses)
        guard !endpoints.isEmpty else {
            pairingError = "\(request.name) is not on this network. Make sure \(Self.thisDevice) and the Mac are on the same Wi-Fi, and that Remote Control is on in Tether on the Mac."
            return
        }
        let error = await pair(code: request.code, at: endpoints, name: request.name)
        if error == nil, let mac = currentMac, mac.id == request.hostID {
            try? credentials?.addAddresses(request.addresses, for: mac.id)
        } else if let error, nearby == nil, !(error is Rejection) {
            // No address answered at all; a refusal (a wrong code) keeps its own message.
            pairingError = "\(request.name) did not answer at \(request.addresses.map(\.text).formatted(.list(type: .or))). Make sure Remote Control is on in Tether on the Mac, and Allow over Tailscale when \(Self.thisDevice) reaches it over Tailscale."
        }
    }

    func connect(to mac: PairedMac) async {
        let endpoints = endpoints(for: mac)
        guard !endpoints.isEmpty else {
            macProblems[mac.id] = "Not found. Open Tether on the Mac and turn on Remote Control."
            return
        }
        await connect(to: mac, at: endpoints)
    }

    /// Connects at the first of `endpoints` that answers.
    private func connect(to mac: PairedMac, at endpoints: [NWEndpoint]) async {
        guard let credentials, session == nil else { return }
        if case .connecting = connection { return }
        currentMac = mac
        macProblems[mac.id] = nil
        macsNotice = nil
        connection = .connecting(mac.name)
        do {
            adopt(try await MacEndpoints.firstThatOpens(endpoints) { endpoint in
                try await RemoteSession.connect(to: mac, at: endpoint, credentials: credentials, timeout: Self.timeout(trying: endpoints))
            })
        } catch let rejection as Rejection where rejection == .notPaired || rejection == .authenticationFailed {
            try? credentials.forget(mac.id)
            connection = .disconnected
            macsNotice = "\(mac.name) no longer knows \(Self.thisDevice). \(rejection.localizedDescription) To connect again, pair with a new code."
        } catch {
            connection = .lost(error.localizedDescription)
            scheduleReconnect()
        }
    }

    private func adopt(_ session: RemoteSession) {
        // A real Mac takes over from the demo, such as after a pairing link opened during it.
        if isDemo { leaveDemo() }
        reconnectTask?.cancel()
        self.session = session
        currentMac = session.mac
        connection = .connected
        // A pairing link's sheet has done its job: close it now rather than over the devices.
        if case .pair = pendingLink { pendingLink = nil }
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
        if self.devices.isEmpty, !devices.isEmpty { flowLog.log("devices received") }
        self.devices = devices
        deviceFailures = deviceFailures.filter { id, _ in devices.contains { $0.id == id } }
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
            macsNotice = reason.message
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
                let endpoints = self.endpoints(for: mac)
                if !endpoints.isEmpty { await self.connect(to: mac, at: endpoints) }
                if self.connection == .connected { return }
            }
        }
    }

    func reconnect() {
        guard let mac = currentMac else { return }
        Task { await connect(to: mac) }
    }

    func disconnect() {
        if isDemo {
            leaveDemo()
            return
        }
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

    // MARK: Demo

    /// Opens the demo's made-up Mac, as if it had connected. Nothing is paired or stored.
    func startDemo() {
        guard session == nil else { return }
        if case .connecting = connection { return }
        flowLog.log("demo opened")
        reconnectTask?.cancel()
        isDemo = true
        currentMac = DemoMac.mac
        macsNotice = nil
        busyDevices = []
        deviceFailures = [:]
        devices = []
        selectedDeviceID = nil
        devicesChanged(DemoMac.devices)
        connection = .connected
    }

    /// Back to the first screen, as if the made-up Mac had disconnected.
    private func leaveDemo() {
        demoTasks.forEach { $0.cancel() }
        demoTasks = []
        isDemo = false
        currentMac = nil
        connection = .disconnected
        devices = []
        selectedDeviceID = nil
        busyDevices = []
        deviceFailures = [:]
    }

    /// A boot or shutdown on a demo device: the device turns booting or shutting down, then
    /// booted or shut down after `DemoMac.actionTime`, as the Mac would report it.
    private func runInDemo(_ device: RemoteDevice, _ action: DeviceAction) {
        busyDevices.insert(device.id)
        deviceFailures[device.id] = nil
        setDemoState(of: device.id, action == .boot ? .booting : .shuttingDown)
        demoTasks.append(Task { [weak self] in
            try? await Task.sleep(for: DemoMac.actionTime)
            guard let self, !Task.isCancelled, self.isDemo else { return }
            self.busyDevices.remove(device.id)
            if self.launch.demoDeviceFailure {
                self.setDemoState(of: device.id, device.state)
                self.deviceFailures[device.id] = DeviceFailure(action: action, message: DemoFailure().localizedDescription)
                self.deviceActionResult = DeviceActionResult(succeeded: false)
                return
            }
            self.setDemoState(of: device.id, action == .boot ? .booted : .shutdown)
            self.deviceActionResult = DeviceActionResult(succeeded: true)
        })
    }

    private func setDemoState(of id: String, _ state: RemoteDeviceState) {
        devices = devices.map { $0.id == id ? $0.with(state: state) : $0 }
    }

    // MARK: Devices

    var selectedDevice: RemoteDevice? { devices.first { $0.id == selectedDeviceID } }

    func boot(_ device: RemoteDevice) { run(device, .boot) { try await $0.boot(device.id) } }
    func shutdown(_ device: RemoteDevice) { run(device, .shutDown) { try await $0.shutdown(device.id) } }

    /// Does the action again after it failed.
    func retry(_ failure: DeviceFailure, on device: RemoteDevice) {
        switch failure.action {
        case .boot: boot(device)
        case .shutDown: shutdown(device)
        }
    }

    func dismissFailure(of device: RemoteDevice) { deviceFailures[device.id] = nil }

    private func run(_ device: RemoteDevice, _ action: DeviceAction, _ operation: @escaping (RemoteSession) async throws -> Void) {
        if isDemo {
            runInDemo(device, action)
            return
        }
        guard let session else { return }
        busyDevices.insert(device.id)
        deviceFailures[device.id] = nil
        Task {
            defer { busyDevices.remove(device.id) }
            do {
                if launch.demoDeviceFailure {
                    try await Task.sleep(for: .seconds(1))
                    throw DemoFailure()
                }
                try await operation(session)
                deviceActionResult = DeviceActionResult(succeeded: true)
            } catch {
                deviceFailures[device.id] = DeviceFailure(action: action, message: error.localizedDescription)
                deviceActionResult = DeviceActionResult(succeeded: false)
            }
        }
    }

    /// How long to wait for each endpoint: less when there are others to try.
    private static func timeout(trying endpoints: [NWEndpoint]) -> Duration {
        endpoints.count > 1 ? .seconds(6) : .seconds(15)
    }

    /// "this iPhone" or "this iPad", for sentences about the device the app runs on.
    static var thisDevice: String { "this \(UIDevice.current.model)" }
    /// "This iPhone" or "This iPad", to start a sentence.
    static var thisDeviceAtStart: String { "This \(UIDevice.current.model)" }
}

/// Only with -TetherDemoDeviceFailure: lets a person or a test see how a failed boot looks.
private struct DemoFailure: LocalizedError {
    var errorDescription: String? { "The Mac reported that the simulator runtime is not installed. (A failure shown on purpose by -TetherDemoDeviceFailure.)" }
}

enum DeviceAction: Equatable {
    case boot, shutDown
}

/// A boot or shutdown that did not work, kept until the person dismisses it or tries again.
struct DeviceFailure: Equatable {
    let action: DeviceAction
    let message: String

    var title: String {
        switch action {
        case .boot: "Couldn’t Boot"
        case .shutDown: "Couldn’t Shut Down"
        }
    }
}

struct DeviceActionResult: Equatable {
    let id = UUID()
    let succeeded: Bool
}

/// A Mac and code to pair with, from a QR code or link.
struct PairingRequest: Identifiable, Equatable {
    let hostID: String
    let name: String
    let code: String
    /// Where the Mac listens besides what Bonjour finds: its tailnet name and addresses while it
    /// allows Tailscale, then its local addresses. Empty in links from older versions.
    let addresses: [MacAddress]
    var id: String { hostID + code }

    /// Nil when the link is not a Tether pairing link.
    init?(url: URL) {
        guard let link = remoteParsePairingUri(uri: url.absoluteString) else { return nil }
        hostID = link.hostId
        name = link.hostName
        code = link.code
        addresses = link.addresses.map(MacAddress.init)
    }
}

/// What an opened or scanned link asks for.
enum PairingLink: Identifiable, Equatable {
    case pair(PairingRequest)
    /// A link or code that is not Tether's.
    case notTether

    var id: String {
        switch self {
        case .pair(let request): request.id
        case .notTether: "not-tether"
        }
    }
}
