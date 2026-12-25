import Foundation
import Synchronization
import TetherCore

/// The backend of a worker that starts without a device and makes one when a booking asks for it.
/// It shows no device until the one it made is started, and stands for that device from then on.
final class FleetOpenSlot: FleetWorkerSlot {
    let id: String
    let displayName = "Device made for a booking"
    private struct State {
        var made: (any FleetWorkerSlot)?
        var offered = false
        var following: Task<Void, Never>?
    }

    private let state = Mutex(State())
    private let changes = Broadcaster<[DeviceDescriptor]>(delivery: .latestOnly, replaysLatest: true, initial: [])

    /// - Parameter id: the backend that will make the device, or one of them. The registry finds
    ///   the device under this one, whichever made it.
    init(id: String) { self.id = id }

    deinit { state.withLock { $0.following }?.cancel() }

    /// The slot of the device that was made, whether or not anybody may use it yet.
    var made: (any FleetWorkerSlot)? { state.withLock { $0.made } }
    private var offered: (any FleetWorkerSlot)? { state.withLock { $0.offered ? $0.made : nil } }

    /// Takes the device that was made. It stays hidden until `offer()`.
    func fill(_ slot: any FleetWorkerSlot) {
        state.withLock { state in
            precondition(state.made == nil, "A worker makes one device.")
            state.made = slot
        }
    }

    /// Shows the started device to the registry, and every later change of it.
    func offer() {
        state.withLock { state in
            guard let made = state.made, !state.offered else { return }
            state.offered = true
            state.following = Task { [changes, id] in
                for await rows in made.deviceChanges() { changes.send(rows.map { Self.row($0, of: id) }) }
                changes.finish()
            }
        }
    }

    private static func row(_ device: DeviceDescriptor, of backend: String) -> DeviceDescriptor {
        var device = device
        device.backendID = backend
        return device
    }

    private func slot(for target: DeviceID) throws -> any FleetWorkerSlot {
        guard let offered else { throw DeviceError.deviceNotFound(target.rawValue) }
        return offered
    }

    var created: DeviceDescriptor {
        made.map { Self.row($0.created, of: id) } ?? DeviceDescriptor(
            id: DeviceID(rawValue: ""), name: displayName, kind: .simulator, platform: .iOS, osVersion: "",
            modelName: "", state: .unavailable, backendID: id
        )
    }

    func retire() async throws { try await made?.retire() }

    /// The device was started for the booking, so it must also still run.
    func verifyForClaim(warm _: Bool) throws {
        guard let offered else { throw DeviceError.operationFailed("This worker has made no device yet.") }
        try offered.verifyForClaim(warm: true)
    }

    func guestStopped() async -> Bool { await offered?.guestStopped() ?? false }
    func guestProcesses() async -> [pid_t] { await offered?.guestProcesses() ?? [] }
    func flushGuest() async throws { try await made?.flushGuest() }
    func checkSandbox() async { await made?.checkSandbox() }

    func devices() async throws -> [DeviceDescriptor] {
        try await offered?.devices().map { Self.row($0, of: id) } ?? []
    }
    func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { changes.stream() }

    func boot(_ target: DeviceID) async throws { try await slot(for: target).boot(target) }

    func boot(_ target: DeviceID, options: BootOptions) async throws {
        try await slot(for: target).boot(target, options: options)
    }

    func shutdown(_ target: DeviceID) async throws { try await slot(for: target).shutdown(target) }

    func openSession(for target: DeviceID) async throws -> any DeviceSession {
        try await slot(for: target).openSession(for: target)
    }

    func simulatorRuntimes() async throws -> [SimulatorRuntimeCache] {
        try await offered?.simulatorRuntimes() ?? []
    }

    func buildSharedCache(runtimeID: String) async throws -> SimulatorRuntimeCache {
        guard let offered else { throw DeviceError.operationFailed("This worker has made no device yet.") }
        return try await offered.buildSharedCache(runtimeID: runtimeID)
    }
}
