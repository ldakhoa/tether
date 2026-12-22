import Dispatch
import Foundation

/// What every Mac that has joined a fleet tells its hub about itself, whether it runs the app or
/// a worker: its memory pressure level at the start and whenever it changes (the link repeats the
/// last one on every connection), and low disk every five minutes while it lasts. The hub raises
/// `memory.pressure` after five minutes above normal and `disk.low` while the reports keep coming
/// (see docs/fleet-alerts.md).
enum HubLinkSystemReports {
    /// The free space under which the Mac reports low disk.
    static let lowDisk: Int64 = 4 << 30
    /// How often low disk is reported while it lasts.
    static let diskInterval: Duration = .seconds(300)

    /// The level a memory pressure event names, as the hub's `reason`.
    static func level(_ event: DispatchSource.MemoryPressureEvent) -> String {
        if event.contains(.critical) { return "critical" }
        if event.contains(.warning) { return "warning" }
        return "normal"
    }

    /// The level `kern.memorystatus_vm_pressure_level` names: 1 normal, 2 warning, 4 critical.
    static func level(sysctl value: Int32) -> String {
        switch value {
        case 4: "critical"
        case 2: "warning"
        default: "normal"
        }
    }

    /// The memory pressure level now. The dispatch source reports only changes.
    static func currentLevel() -> String {
        var value: Int32 = 1
        var size = MemoryLayout<Int32>.size
        guard sysctlbyname("kern.memorystatus_vm_pressure_level", &value, &size, nil, 0) == 0 else {
            return "normal"
        }
        return level(sysctl: value)
    }

    /// The whole GiB free, if under `lowDisk`.
    static func lowDiskGiB(free: Int64) -> UInt32? {
        free < lowDisk ? UInt32(max(0, free) >> 30) : nil
    }

    /// Starts the reports for `link`; cancel the tasks to stop them.
    static func start(_ link: HubLink) -> [Task<Void, Never>] {
        let levels = AsyncStream<String> { continuation in
            let pressure = PressureSource()
            pressure.source.setEventHandler { continuation.yield(level(pressure.source.data)) }
            continuation.onTermination = { _ in pressure.source.cancel() }
            pressure.source.activate()
        }
        let memory = Task { [weak link] in
            var last = currentLevel()
            link?.memoryLevelChanged(last)
            for await level in levels where level != last {
                last = level
                link?.memoryLevelChanged(level)
            }
        }
        let disk = Task { [weak link] in
            let home = URL(fileURLWithPath: NSHomeDirectory(), isDirectory: true)
            while !Task.isCancelled {
                if let free = try? home.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey])
                    .volumeAvailableCapacityForImportantUsage,
                    let gib = lowDiskGiB(free: free) {
                    link?.report(event: "low_disk", count: gib)
                }
                try? await Task.sleep(for: diskInterval)
            }
        }
        return [memory, disk]
    }
}

/// The system's memory pressure source. Its handler runs on its own queue and only reads `data`
/// there, and `cancel` may be called from any thread.
private final class PressureSource: @unchecked Sendable {
    let source = DispatchSource.makeMemoryPressureSource(
        eventMask: [.normal, .warning, .critical], queue: .global(qos: .utility)
    )
}
