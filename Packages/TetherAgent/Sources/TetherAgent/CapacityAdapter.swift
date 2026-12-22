import TetherCore
package import TetherCoreFFI

extension FfiMacCapacity {
    /// The Mac's report for the core, which sends it to the hub and answers `tether status` with it.
    package init(_ report: MacCapacityReport) {
        func platform(_ place: DeviceCapacity.Platform, _ kind: DeviceKind, agents: Int) -> FfiPlatformCapacity {
            FfiPlatformCapacity(
                running: UInt32(clamping: place.running), starting: UInt32(clamping: place.starting),
                limit: place.limit.map { UInt32(clamping: $0) }, overLimit: place.isOverLimit,
                agents: UInt32(clamping: agents), next: report.next(kind)?.rawValue)
        }
        let places = report.places
        self.init(
            ios: platform(places.ios, .simulator, agents: report.agents?.simulators ?? 0),
            android: platform(places.android, .emulator, agents: report.agents?.emulators ?? 0),
            limit: places.limit.map { UInt32(clamping: $0) }, overLimit: places.isOverLimit,
            agents: report.agents.map { FfiAgentCapacity(held: UInt32(clamping: $0.held), limit: UInt32(clamping: $0.limit)) },
            weightIos: UInt32(clamping: report.weights.ios), weightSlim: UInt32(clamping: report.weights.slim),
            weightAndroid: UInt32(clamping: report.weights.android),
            memory: places.memoryBudget.map { FfiMemoryCapacity(estimated: places.estimatedMemory ?? 0, budget: $0) },
            startSeconds: UInt64(clamping: report.startSeconds ?? 360))
    }
}
