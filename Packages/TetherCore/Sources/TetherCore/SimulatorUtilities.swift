public enum SimulatorBiometric: String, CaseIterable, Sendable {
    case faceID = "face_id"
    case touchID = "touch_id"

    public var name: String { self == .faceID ? "Face ID" : "Touch ID" }
}

/// Biometric events, app data, time zone and library operations on a simulator session.
public protocol SimulatorUtilities: Sendable {
    var biometricSensors: [SimulatorBiometric] { get }
    func simulatorUtility(action: String, value: String?, bundleID: String?) async throws -> String
}

extension SimulatorUtilities {
    public var biometricSensors: [SimulatorBiometric] { [] }
}
