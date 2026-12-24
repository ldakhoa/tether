import Foundation
import Synchronization
import TetherCore
import TetherHubLink

/// Makes the one device of an open worker when the hub link asks for it. The link has checked the
/// request against the operator's rules by then; what this checks is the Mac: its place in the
/// pool, its disk and its memory.
///
/// Making a device is never stopped halfway, because a tool that was cut off may still finish it.
/// Whoever no longer wants it waits for `finish()` and deletes what is there.
final class FleetCreation: HubDeviceMaker {
    typealias Making = @Sendable (DeviceTemplate.ID, OSRuntime.ID, @Sendable () throws -> Void) async throws -> any FleetWorkerSlot

    /// What this needs of the Mac.
    struct Steps: Sendable {
        var blueprints: @Sendable () async throws -> [DeviceBlueprint]
        /// Makes the device, calling the last argument right before the first change for it.
        var make: Making
        /// Whether the pool takes no new devices.
        var draining: @Sendable () -> Bool
        /// Whether the pool has a free place for a simulator, or else an emulator.
        var hasRoom: @Sendable (_ simulator: Bool) -> Bool = { _ in true }
        /// Why nothing may start on this Mac now.
        var shortage: @Sendable () -> HubCreationFailure?
        /// Whether the registry shows the device `id`, started.
        var isListed: @Sendable (DeviceID) async -> Bool
        /// Whether the Mac is over its load limit, at which it hands out no device.
        var isOverloaded: @Sendable () async -> Bool
        /// Ends the worker unless a lease started on the device.
        var end: @Sendable () -> Void
        /// How long making a device usually takes at most.
        var usual: Duration = BootWatch.usualCreation
        /// How long a started device waits for the Mac to calm down, looking this often.
        var patience: Duration = .seconds(180)
        var interval: Duration = .seconds(2)
    }

    /// How a worker ends.
    enum Ending {
        /// Nobody asked for a device, or none was begun.
        case nothingMade
        case made(any FleetWorkerSlot)
        /// Something was begun and is not known to be gone.
        case unconfirmed
    }

    private struct State {
        /// Whether the worker still takes an order.
        var isOpen = true
        var making: Task<Result<DeviceID, HubCreationFailure>, Never>?
        var booting: Task<HubCreationFailure?, Never>?
        var isDiscarded = false
        var isUnconfirmed = false
    }

    private let state = Mutex(State())
    private let slot: FleetOpenSlot
    private let place: FleetWorkerPlace
    private let steps: Steps
    private let output: DaemonOutput

    init(slot: FleetOpenSlot, place: FleetWorkerPlace, steps: Steps, output: DaemonOutput) {
        self.slot = slot
        self.place = place
        self.steps = steps
        self.output = output
    }

    var isOpen: Bool { state.withLock { $0.isOpen } }

    /// Takes no order any more. False when the worker took one: its device is somebody's.
    func close() -> Bool {
        state.withLock { state in
            defer { state.isOpen = false }
            return state.isOpen
        }
    }

    func blueprints() async -> [DeviceBlueprint]? {
        guard isOpen else { return nil }
        do {
            return try await steps.blueprints()
        } catch {
            output.refused(error)
            return nil
        }
    }

    /// Whether a device with this system is an emulator. Its ID is the folder of an image.
    static func isEmulator(_ runtime: OSRuntime.ID) -> Bool { runtime.hasPrefix("system-images/") }

    /// Takes the place in the pool as well, so that of two workers asked at the same moment for
    /// the last one, only one begins.
    func noRoom(emulator: Bool) -> HubCreationFailure? {
        if let reason = refusal() { return reason }
        // Under the lock, so that nothing is taken once `finish()` has given everything back.
        let refused = state.withLock { state -> (reason: HubCreationFailure?, error: (any Error)?)? in
            guard state.isOpen else { return (.busy, nil) }
            do {
                try place.reserve(simulator: !emulator)
                return nil
            } catch { return (nil, error) }
        }
        guard let refused else { return nil }
        if let error = refused.error { output.refused(error) }
        return refused.reason ?? refusal() ?? .poolFull
    }

    func isFull(emulator: Bool) -> Bool { steps.draining() || !steps.hasRoom(!emulator) }

    func create(template: DeviceTemplate.ID, runtime: OSRuntime.ID) async throws(HubCreationFailure) -> DeviceID {
        let task = state.withLock { state -> Task<Result<DeviceID, HubCreationFailure>, Never>? in
            guard state.isOpen else { return nil }
            state.isOpen = false
            let task = Task { await self.make(template: template, runtime: runtime) }
            state.making = task
            return task
        }
        guard let task else { throw .busy }
        let made = await task.value
        if case .failure(let reason) = made { failed(reason) }
        return try made.get()
    }

    private func make(template: DeviceTemplate.ID, runtime: OSRuntime.ID) async -> Result<DeviceID, HubCreationFailure> {
        if let reason = refusal() {
            giveBack()
            return .failure(reason)
        }
        let began = Mutex(false)
        do {
            // Told like any other device that is slow to make. The work goes on.
            let made = try await BootWatch.run(limit: steps.usual, stalled: { [output] in output.creationStalled(.create) }) {
                try await steps.make(template, runtime) { [place] in
                    do { try place.reserve(simulator: !Self.isEmulator(runtime)) } catch { throw PlaceRefused(cause: error) }
                    began.withLock { $0 = true }
                }
            }
            slot.fill(made)
            output.emit("provisioned", "Created \(made.created.name) (\(made.created.id)).",
                        fields: place.fields(device: made.created.id.rawValue))
            return .success(made.created.id)
        } catch let error as PlaceRefused {
            output.refused(error.cause)
            return .failure(.poolFull)
        } catch let undone as FleetProvisioningUndone {
            output.refused(undone.cause)
            giveBack()
            return .failure(refusal() ?? .create)
        } catch {
            output.refused(error)
            if began.withLock({ $0 }) { state.withLock { $0.isUnconfirmed = true } } else { giveBack() }
            return .failure(refusal() ?? .create)
        }
    }

    /// Frees the place when nothing was made in it.
    private func giveBack() {
        do { try place.release() } catch {
            output.refused(error)
            state.withLock { $0.isUnconfirmed = true }
        }
    }

    private struct PlaceRefused: Error { let cause: any Error }

    private func refusal() -> HubCreationFailure? {
        steps.draining() ? .poolFull : steps.shortage()
    }

    func boot(serviceTier: SimulatorServiceTier?) async throws(HubCreationFailure) {
        let task = state.withLock { state -> Task<HubCreationFailure?, Never>? in
            guard !state.isDiscarded, state.booting == nil else { return nil }
            let task = Task { await self.start(serviceTier) }
            state.booting = task
            return task
        }
        guard let task else { throw .cancelled }
        if let reason = await task.value {
            failed(reason)
            throw reason
        }
    }

    /// The word only: what the platform's tools said can hold paths of this Mac.
    private func failed(_ reason: HubCreationFailure) {
        output.emit("creation_failed", "The device for a booking was not made: \(reason.rawValue).",
                    fields: place.fields.merging(["reason": reason.rawValue]) { _, new in new })
    }

    private func start(_ tier: SimulatorServiceTier?) async -> HubCreationFailure? {
        guard let made = slot.made else { return .boot }
        do {
            let queued = ContinuousClock.now
            let permit = try await place.pool?.acquireWarmBoot()
            let began = ContinuousClock.now
            do {
                defer { try? permit?.close() }
                try await made.warmUp(options: BootOptions(serviceTier: tier))
            }
            let booted = ContinuousClock.now
            slot.offer()
            guard await steps.isListed(made.created.id) else { return .boot }
            // The boot itself keeps the processor busy, and a Mac over its limit hands out no
            // device: the booking would be refused what was just made for it.
            let deadline = booted + steps.patience
            while await steps.isOverloaded() {
                guard ContinuousClock.now < deadline else { return .busy }
                try await Task.sleep(for: steps.interval)
            }
            try Task.checkCancellation()
            var fields = place.fields(device: made.created.id.rawValue)
            fields["wait_ms"] = String(Self.milliseconds(queued.duration(to: began)))
            fields["boot_ms"] = String(Self.milliseconds(began.duration(to: booted)))
            output.emit("warmed", "Disposable device booted.", fields: fields)
            return nil
        } catch {
            if Task.isCancelled { return .cancelled }
            output.refused(error)
            return refusal() ?? .boot
        }
    }

    private static func milliseconds(_ duration: Duration) -> Int64 {
        let parts = duration.components
        return parts.seconds * 1000 + parts.attoseconds / 1_000_000_000_000_000
    }

    func discard() {
        abandon()
        steps.end()
    }

    private func abandon() {
        state.withLock { state in
            state.isOpen = false
            state.isDiscarded = true
            return state.booting
        }?.cancel()
    }

    /// Waits for what was begun, which nobody gets any more, and says what there is to delete.
    func finish() async -> Ending {
        abandon()
        let (making, booting) = state.withLock { ($0.making, $0.booting) }
        _ = await making?.value
        _ = await booting?.value
        if let made = slot.made { return .made(made) }
        // Unless something may be left, the place that was taken for an order goes back.
        if !state.withLock({ $0.isUnconfirmed }) { giveBack() }
        return state.withLock { $0.isUnconfirmed } ? .unconfirmed : .nothingMade
    }

    /// Ends the worker once nobody may ask for a device any more: the pool is being emptied, or
    /// the supervisor wants the slot back. Only while no order was taken.
    func watch(releasesBefore: Int, interval: Duration = .seconds(1), releases: @escaping @Sendable () -> Int = {
        FleetWorkerRelease.requests
    }) -> Task<Void, Never> {
        Task {
            while !Task.isCancelled, isOpen {
                if steps.draining() || releases() > releasesBefore {
                    if close() { steps.end() }
                    return
                }
                do { try await Task.sleep(for: interval) } catch { return }
            }
        }
    }
}
