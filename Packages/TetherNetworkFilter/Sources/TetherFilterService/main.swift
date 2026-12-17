import FilterEngine
import Foundation
import NetworkExtension

autoreleasepool {
    _ = NSStringFromClass(SimulatorFilter.self)
    NEProvider.startSystemExtensionMode()
}
dispatchMain()
