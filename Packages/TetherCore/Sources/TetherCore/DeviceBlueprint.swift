/// A device a backend could make from what is installed on this Mac, with what the finished
/// device will say of itself.
public struct DeviceBlueprint: Hashable, Sendable {
    public var templateID: DeviceTemplate.ID
    public var runtimeID: OSRuntime.ID
    public var platform: DevicePlatform
    public var modelName: String
    public var osVersion: String
    public var facts: DeviceFacts
    public var capabilities: DeviceCapabilities

    public init(
        templateID: DeviceTemplate.ID, runtimeID: OSRuntime.ID, platform: DevicePlatform, modelName: String,
        osVersion: String, facts: DeviceFacts, capabilities: DeviceCapabilities
    ) {
        self.templateID = templateID
        self.runtimeID = runtimeID
        self.platform = platform
        self.modelName = modelName
        self.osVersion = osVersion
        self.facts = facts
        self.capabilities = capabilities
    }
}
