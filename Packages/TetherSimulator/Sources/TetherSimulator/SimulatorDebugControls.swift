import Foundation
import TetherCore
import TetherSimulatorBridge

public enum SimulatorCADebugOption: String, CaseIterable, Sendable, Codable {
    case colorBlended = "debug_color_blended"
    case colorCopies = "debug_color_copies"
    case colorMisaligned = "debug_color_misaligned"
    case colorOffscreen = "debug_color_offscreen"
    case slowAnimations = "debug_slow_animations"
}

enum SimulatorDebugControls {
    static func set(
        _ option: SimulatorCADebugOption, enabled: Bool, udid: String, simctl: Simctl,
        overlay: @escaping @Sendable (String, Bool) throws -> Void
    ) async throws {
        if option == .slowAnimations {
            // UIKit reads the notification's state at launch and observes changes while running.
            let name = "com.apple.UIKit.SimulatorSlowMotionAnimationState"
            try await simctl.check(
                ["spawn", udid, "notifyutil", "-s", name, enabled ? "1" : "0", "-p", name],
                operation: "to change slow animations")
        } else {
            try await perform("setting a Core Animation debug overlay") { try overlay(option.rawValue, enabled) }
        }
    }

    static func perform(_ operation: String, _ action: @escaping @Sendable () throws -> Void) async throws {
        do {
            try await runBlocking(action)
        } catch {
            throw DeviceError.from(error, operation: operation)
        }
    }
}

extension SimulatorSession {
    public func setCADebugOption(_ option: CADebugOption, enabled: Bool) async throws {
        let simulatorOption: SimulatorCADebugOption = switch option {
        case .colorBlended: .colorBlended
        case .colorCopies: .colorCopies
        case .colorMisaligned: .colorMisaligned
        case .colorOffscreen: .colorOffscreen
        case .slowAnimations: .slowAnimations
        }
        try await setCADebugOption(simulatorOption, enabled: enabled)
    }

    /// Changes a Core Animation debug overlay or UIKit's slow animations setting.
    public func setCADebugOption(_ option: SimulatorCADebugOption, enabled: Bool) async throws {
        try checkOpen()
        let bridge = bridgeDevice
        try await SimulatorDebugControls.set(option, enabled: enabled, udid: device.id.rawValue, simctl: simctl) {
            try bridge.setCADebugOption($0, enabled: $1)
        }
    }

    /// Asks CoreSimulator to deliver a memory warning to apps on the simulator.
    public func simulateMemoryWarning() async throws {
        try checkOpen()
        let bridge = bridgeDevice
        try await SimulatorDebugControls.perform("simulating a memory warning") {
            try bridge.simulateMemoryWarning()
        }
    }
}
