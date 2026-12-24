import Foundation
import TetherCore

/// One reading of the Mac's load: the same numbers the Mac reports to a fleet hub.
public struct SessionLoad: Hashable, Sendable {
    /// Processor use of the whole Mac, all cores together being 100.
    public var cpuPercent: Double
    /// Memory in use, as a percentage of all of it.
    public var memoryPercent: Double

    public init(cpuPercent: Double, memoryPercent: Double) {
        self.cpuPercent = cpuPercent
        self.memoryPercent = memoryPercent
    }
}

/// The Mac's limits on what runs, for the sessions that let starts wait for their turn. The
/// device registry counts the devices and takes a place for every start itself; the sessions ask
/// it first, so that a start waits instead of failing.
public struct SessionPlaces: Sendable {
    /// Which limit a start of the device would reach now.
    public var limit: @Sendable (_ deviceID: String) -> StartWaitReason? = { _ in nil }
    /// Takes a place for a start until it is given back, or says which limit has none left.
    public var take: @Sendable (_ deviceID: String, _ token: UUID) -> StartWaitReason? = { _, _ in nil }
    public var giveBack: @Sendable (_ deviceID: String, _ token: UUID) -> Void = { _, _ in }
    /// What the device counts in the agents' cap, in quarters of a device. Nil is the usual one,
    /// and an Android emulator then counts as two.
    public var weight: @Sendable (_ deviceID: String) -> Int? = { _ in nil }
    /// What devices count, for a refusal over the agents' cap.
    public var weightNote = "an Android emulator counts as two"
    /// How many devices may start at the same time.
    public var startsAtOnce = 1
    /// What runs now and what each device counts, for the report of the Mac's capacity.
    var report: (@Sendable () -> MacCapacityReport)?

    public init() {}
}

/// What a Mac that keeps sessions checks before it hands out a free device or starts one.
public struct SessionAdmission: Sendable {
    /// The load limit unless one is given, in percent.
    public static let defaultLoadLimit = 80
    /// Where the system does not say how short memory is, a start waits at or above this share of
    /// memory in use.
    public static let criticalMemoryPercent: Double = 95
    /// How long a person's start waits for its turn before it goes ahead anyway.
    public static let personStartWait: TimeInterval = 60
    /// How long an agent's start waits for its turn before it is refused: well inside the time
    /// an agent's client gives one tool call (a minute for the shortest common ones).
    public static let agentStartWait: TimeInterval = 30
    /// A start nobody said was over stops counting after this long.
    public static let startLapsesAfter: TimeInterval = 180
    /// Match tether-hub-link Request.operation_limit for boot_device.
    /// This bounds the callback, independently of the agent renewal deadline.
    static let fleetBootLapsesAfter: TimeInterval = 360
    /// An agents' device unused for longer than this may be shut down to make room for another.
    public static let agentIdleBeforeFreeing: TimeInterval = 60

    /// Above this share of processor or memory use, in percent, no free device is handed out;
    /// nil is no limit.
    public var loadLimit: Int?
    /// The agents' cap set on this Mac (`--agent-devices`), which wins over the fleet's.
    public var agentDevices: Int?
    /// The agents' cap the fleet hub sets.
    public var fleetAgentDevices: Int?
    /// The Mac's memory, for the agents' cap when none is set.
    public var memoryBytes: UInt64
    /// The latest recent reading of the Mac's load; nil when there is none, and then nothing is
    /// refused for load.
    public var readings: @Sendable () -> SessionLoad?
    /// The memory pressure at which a start waits for memory to free up, at most as long as a
    /// start waits for another.
    public var pressureLimit = MemoryPressureLimit.critical
    /// The memory pressure now; nil when the system does not say.
    public var pressure: @Sendable () -> MemoryPressure? = { nil }

    /// The Mac's limits on what runs.
    public var places = SessionPlaces()
    /// The longest a start may take when a time is set for it; nil keeps the usual times.
    public var startTimeout: TimeInterval?

    /// A local start stops counting after this long, a Fleet start after `fleetStartLimit`. A
    /// start with more time than usual gets that and a minute to end in.
    var localStartLimit: TimeInterval { max(Self.startLapsesAfter, (startTimeout ?? 0) + 60) }
    /// How long a hub may have to wait for a start here.
    public var fleetStartLimit: TimeInterval { max(Self.fleetBootLapsesAfter, (startTimeout ?? 0) + 60) }

    /// Check local worker storage and pressure at the first grant, even
    /// when Fleet's load limit is disabled. Shared devices skip this check.
    public var workerReady: @Sendable () -> Bool = { true }

    public init(
        loadLimit: Int? = defaultLoadLimit,
        agentDevices: Int? = nil,
        memoryBytes: UInt64 = ProcessInfo.processInfo.physicalMemory,
        readings: @escaping @Sendable () -> SessionLoad? = { nil }
    ) {
        self.loadLimit = loadLimit
        self.agentDevices = agentDevices
        self.memoryBytes = memoryBytes
        self.readings = readings
    }

    /// Whether a start has to wait for memory. Without any reading none does.
    var isShortOfMemory: Bool {
        guard pressureLimit != .off else { return false }
        if let pressure = pressure() { return pressureLimit.isReached(by: pressure) }
        return readings().map { $0.memoryPercent >= Self.criticalMemoryPercent } ?? false
    }

    /// How many devices agents may keep started, an Android emulator counting as two.
    public var agentCap: Int {
        agentDevices ?? fleetAgentDevices ?? Self.automaticAgentCap(memoryBytes: memoryBytes)
    }

    /// Half the Mac's memory in gigabytes, at least 1 and at most 8: 8 on a Mac with 16 GB.
    public static func automaticAgentCap(memoryBytes: UInt64) -> Int {
        min(8, max(1, Int(memoryBytes >> 30) / 2))
    }
}

extension DeviceSessions {
    /// Sets the load limit, as a fleet hub does for every Mac of the fleet; nil is none.
    public func setLoadLimit(_ percent: Int?) {
        admission.loadLimit = percent
    }

    /// Sets the agents' cap the fleet hub gives (nil: the Mac works it out). A cap set on this Mac
    /// wins over it.
    public func setFleetAgentDevices(_ count: Int?) {
        admission.fleetAgentDevices = count
    }

    /// Whether macOS is so short of memory that starts wait for it.
    public var isShortOfMemory: Bool { admission.isShortOfMemory }

    /// The agents' cap now.
    public var agentCap: Int { admission.agentCap }

    /// Which readings are over the load limit now; nil when none is, there is no limit or no
    /// recent reading. Processor use does not count while a device on the Mac is starting: a boot
    /// fills the processor for a minute.
    public func overload() -> SessionOverload? {
        guard let limit = admission.loadLimit, let load = admission.readings() else { return nil }
        let cpu = !isStartingDevice && load.cpuPercent > Double(limit)
        let memory = load.memoryPercent > Double(limit)
        return cpu || memory ? SessionOverload(cpu: cpu, memory: memory, limit: limit) : nil
    }

    /// Whether a device on the Mac is starting: booting, or holding a start's turn.
    var isStartingDevice: Bool {
        !activeStarts.isEmpty || devices.values.contains { $0.isStarting }
    }

    /// Why `holder` may not take the free device `deviceID` now: the Mac is over its load limit.
    /// Over it on memory alone, a person may still take a device that is already running (it
    /// needs no more memory); an agent may not.
    func admissionRefusal(for holder: SessionHolder, on deviceID: String) -> SessionRefusal? {
        if let refusal = cleanupRefusal(deviceID) { return refusal }
        guard let overload = overload() else { return nil }
        if !overload.cpu, holder.person != nil, devices[deviceID]?.isRunning == true { return nil }
        return .macBusy(overload)
    }
}
