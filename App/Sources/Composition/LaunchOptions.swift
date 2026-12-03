import Foundation
import TetherCore

struct LaunchOptions: Equatable, Sendable {
    /// Use the in-memory fakes instead of real devices.
    var usesDemo: Bool
    /// An agent started the app in the background.
    var launchedByAgent: Bool
    /// The app is hosting unit tests.
    var isTestHost: Bool

    init(arguments: [String], environment: [String: String]) {
        // A unit test host must not touch real devices or pop a window.
        isTestHost = environment["XCTestConfigurationFilePath"] != nil
            || environment["XCTestSessionIdentifier"] != nil
        usesDemo = arguments.contains("--demo") || environment["TETHER_DEMO"] == "1" || isTestHost
        launchedByAgent = arguments.contains(Tether.launchedByAgentArgument) || isTestHost
    }

    /// Whether to launch without a window. An agent's launch stays out of the way only while
    /// the server it wants is on; otherwise the user has to see the app to turn the server on.
    func startsHidden(serverEnabled: Bool) -> Bool {
        isTestHost || (launchedByAgent && serverEnabled)
    }

    static let current = LaunchOptions(
        arguments: ProcessInfo.processInfo.arguments,
        environment: ProcessInfo.processInfo.environment
    )
}
