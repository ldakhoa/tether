import Darwin
import TetherCore

/// How much processor time a disposable worker's prepared device uses while it waits. Measured
/// once for each worker, a minute after the device is ready, so that the work a boot leaves
/// behind is mostly over.
enum FleetIdleUse {
    static let settle: Duration = .seconds(60)
    static let window: Duration = .seconds(5)

    /// The share in percent of one core, or nil when the device was claimed before the end, had
    /// no process to read, or the task was cancelled. A claim is final for a worker, so asking
    /// after the measurement also covers one that came during it.
    static func measure(
        settle: Duration = settle, window: Duration = window,
        claimed: () async -> Bool, processes: () async -> [pid_t],
        seconds: ([pid_t]) -> [pid_t: Double] = ProcessorTime.seconds
    ) async -> Int? {
        do {
            try await Task.sleep(for: settle)
            guard await !claimed() else { return nil }
            let first = seconds(await processes())
            guard !first.isEmpty else { return nil }
            let began = ContinuousClock.now
            try await Task.sleep(for: window)
            let last = seconds(await processes())
            let elapsed = began.duration(to: .now)
            guard !last.isEmpty, await !claimed() else { return nil }
            return ProcessorTime.percent(from: first, to: last, elapsed: elapsed)
        } catch {
            return nil
        }
    }

    /// The service tier as the hub lists it for the device; nil for one without tiers.
    static func tier(of device: DeviceDescriptor) -> String? {
        guard device.kind == .simulator else { return nil }
        return device.isSlim ? device.serviceTier?.name.rawValue ?? "reduced" : "stock"
    }
}
