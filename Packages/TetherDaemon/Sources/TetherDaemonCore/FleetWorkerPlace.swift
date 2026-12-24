import Foundation
import Synchronization

/// A worker's numbered place in the local pool, and the fields its events carry. The place is
/// taken right before the first change for a device and given back once that device is confirmed
/// gone, so a worker that dies in between leaves a marker and one that made nothing leaves none.
final class FleetWorkerPlace: Sendable {
    private struct State {
        var pool: FleetWorkerPool?
        /// What the place was taken for.
        var simulator = false
        var fields = ["worker_generation": UUID().uuidString]
    }

    private let state = Mutex(State())
    private let taking: @Sendable (_ simulator: Bool) throws -> FleetWorkerPool?
    private let reserved: @Sendable ([String: String]) -> Void

    /// - Parameters:
    ///   - taking: takes a place in the pool for a simulator, or else an emulator; nil for a
    ///     worker outside one.
    ///   - reserved: told the event fields once the place is taken.
    init(taking: @escaping @Sendable (_ simulator: Bool) throws -> FleetWorkerPool?, reserved: @escaping @Sendable ([String: String]) -> Void) {
        self.taking = taking
        self.reserved = reserved
    }

    /// The place while the worker has it.
    var pool: FleetWorkerPool? { state.withLock { $0.pool } }
    var fields: [String: String] { state.withLock { $0.fields } }

    func fields(device: String) -> [String: String] {
        fields.merging(["device": device]) { kept, _ in kept }
    }

    /// Takes the place, unless the worker has it already.
    func reserve(simulator: Bool) throws {
        try Task.checkCancellation()
        if let held = state.withLock({ $0.pool == nil ? nil : $0.simulator }) {
            if held == simulator { return }
            try release()
        }
        guard let pool = try taking(simulator) else { return }
        let fields = state.withLock { state in
            state.pool = pool
            state.simulator = simulator
            // A worker for either platform decides here, and its supervisor counts it from now on.
            state.fields["platform"] = simulator ? "ios" : "android"
            state.fields["worker_generation"] = pool.generation
            state.fields["pool_slot"] = String(pool.number)
            return state.fields
        }
        reserved(fields)
    }

    /// Only after everything made in this place is confirmed gone. After an error the worker still
    /// has it.
    func release() throws {
        guard let pool else { return }
        try pool.release()
        state.withLock { $0.pool = nil }
    }
}
