import Foundation

/// The ports of this Mac's loopback interface that adb and the emulators take by themselves.
public enum AndroidToolPorts {
    /// Console ports of emulators, every second one, each with its adb port right above. adb looks
    /// for emulators here.
    public static let consoles = 5554...5584
    /// Console ports of the emulators Tether starts for its tests and workers, where the adb
    /// servers of others do not look.
    public static let workerConsoles = 5600...5680
    /// The port of an adb server that `ANDROID_ADB_SERVER_PORT` does not move.
    static let adbServer = 5037

    /// Whether an adb server or an emulator may want `port`, whether or not one runs now.
    public static func include(
        _ port: UInt16, environment: [String: String] = ProcessInfo.processInfo.environment
    ) -> Bool {
        let port = Int(port)
        return port == adbServer || port == AdbServerClient.defaultPort(environment: environment)
            || [consoles, workerConsoles].contains { $0.contains(port) || $0.contains(port - 1) }
    }
}
