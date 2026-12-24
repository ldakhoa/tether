/// A device a backend could make from what is installed on this Mac, with what the finished
/// device will say of itself. With `systems` it is a model that waits for a system instead: its
/// `runtimeID` and `osVersion` are empty, and nothing can be made from it until one is installed.
public struct DeviceBlueprint: Hashable, Sendable {
    /// The first and the last system a model runs, where there is such a limit.
    public struct Systems: Hashable, Sendable {
        public var oldest: String?
        public var newest: String?

        public init(oldest: String? = nil, newest: String? = nil) {
            self.oldest = oldest
            self.newest = newest
        }
    }

    public var templateID: DeviceTemplate.ID
    public var runtimeID: OSRuntime.ID
    public var platform: DevicePlatform
    public var modelName: String
    public var osVersion: String
    public var facts: DeviceFacts
    public var capabilities: DeviceCapabilities
    public var systems: Systems?

    public init(
        templateID: DeviceTemplate.ID, runtimeID: OSRuntime.ID, platform: DevicePlatform, modelName: String,
        osVersion: String, facts: DeviceFacts, capabilities: DeviceCapabilities, systems: Systems? = nil
    ) {
        self.templateID = templateID
        self.runtimeID = runtimeID
        self.platform = platform
        self.modelName = modelName
        self.osVersion = osVersion
        self.facts = facts
        self.capabilities = capabilities
        self.systems = systems
    }
}
