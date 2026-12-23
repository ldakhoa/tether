import Darwin

/// How short of memory macOS says this Mac is.
public enum MemoryPressure: Int32, Sendable, CaseIterable, Comparable {
    case normal = 1
    case warning = 2
    case critical = 4

    public static func < (one: Self, other: Self) -> Bool { one.rawValue < other.rawValue }

    /// The level now; nil when the system does not say.
    public static func current() -> MemoryPressure? {
        reading("kern.memorystatus_vm_pressure_level").flatMap(MemoryPressure.init)
    }

    /// The share of the memory that is free or can be freed at once, in percent, as macOS counts it;
    /// nil when the system does not say.
    public static func freePercent() -> Int? {
        reading("kern.memorystatus_level").flatMap { (0...100).contains($0) ? Int($0) : nil }
    }

    private static func reading(_ name: String) -> Int32? {
        var value: Int32 = 0
        var size = MemoryLayout<Int32>.size
        guard sysctlbyname(name, &value, &size, nil, 0) == 0, size == MemoryLayout<Int32>.size else { return nil }
        return value
    }
}

/// The memory pressure at which something waits.
public enum MemoryPressureLimit: String, Sendable, CaseIterable {
    case off
    case warn
    case critical

    /// The lowest level that counts; nil when none does.
    public var level: MemoryPressure? {
        switch self {
        case .off: nil
        case .warn: .warning
        case .critical: .critical
        }
    }

    public func isReached(by pressure: MemoryPressure) -> Bool {
        level.map { pressure >= $0 } ?? false
    }
}
