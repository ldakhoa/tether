import os

/// One line per event, in the unified log (subsystem `com.example.LakesideDemo`, category `app`),
/// with every value public so `log stream` and Tether's log tools show it. The Android app writes
/// the same lines.
enum AppLog {
    private static let logger = Logger(subsystem: "com.example.LakesideDemo", category: "app")

    static func info(_ line: String) {
        logger.info("\(line, privacy: .public)")
    }

    static func error(_ line: String) {
        logger.error("\(line, privacy: .public)")
    }

    static func yesNo(_ value: Bool) -> String {
        value ? "yes" : "no"
    }
}
