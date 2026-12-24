/// How much runs on this Mac and what stops the next start, as a hub and `tether status` read it.
public struct MacCapacityReport: Sendable, Equatable {
    /// What agents keep started, on a Mac that keeps sessions.
    public struct Agents: Sendable, Equatable {
        public var simulators: Int
        public var emulators: Int
        /// What those devices count in the agents' cap, and the cap, in quarters of a device.
        public var held: Int
        public var limit: Int
        /// The part of `held` that nothing can free for another start.
        public var fixed: Int

        public init(simulators: Int, emulators: Int, held: Int, limit: Int, fixed: Int) {
            self.simulators = simulators
            self.emulators = emulators
            self.held = held
            self.limit = limit
            self.fixed = fixed
        }
    }

    public let places: DeviceCapacity.Snapshot
    public let weights: PerDeviceSize<Int>
    public let agents: Agents?
    /// The longest one start may take, in seconds; nil is the usual time.
    public let startSeconds: Int?
    /// macOS is so short of memory that starts wait for it.
    public let isShortOfMemory: Bool

    public init(
        places: DeviceCapacity.Snapshot, weights: PerDeviceSize<Int>, agents: Agents? = nil, startSeconds: Int? = nil,
        isShortOfMemory: Bool = false
    ) {
        self.places = places
        self.weights = weights
        self.agents = agents
        self.startSeconds = startSeconds
        self.isShortOfMemory = isShortOfMemory
    }

    /// What stops an agent's next start. Only certain when it says something: a simulator counts
    /// as the lightest kind here, and the Mac decides again at the start itself.
    public func next(_ kind: DeviceKind) -> StartLimit? {
        let place = kind == .emulator ? places.android : places.ios
        if let limit = place.next { return limit }
        if isShortOfMemory { return .pressure }
        guard let agents else { return nil }
        let adding = kind == .emulator ? weights.android : min(weights.ios, weights.slim)
        return agents.fixed + adding > agents.limit ? .agents : nil
    }
}
