import Foundation
import TetherCore

/// How the injected library (`NetworkRouteLibrary`) is wired into a simulator: three variables in
/// the simulator's launchd, which every app launched afterwards inherits.
enum NetworkRouteEnvironment {
    static let insertName = "DYLD_INSERT_LIBRARIES"
    static let hostName = "TETHER_PROXY_HOST"
    static let portName = "TETHER_PROXY_PORT"

    /// True for a library path that is one of Tether's, from any build of it.
    static func isOurs(_ entry: String) -> Bool {
        entry.split(separator: "/").last.map(String.init) == NetworkRouteLibrary.fileName
    }

    /// `DYLD_INSERT_LIBRARIES` with our library added after whatever is already inserted, and
    /// without an older build of ours.
    static func inserting(_ library: String, into existing: String?) -> String {
        let others = entries(of: existing).filter { !isOurs($0) }
        return (others + [library]).joined(separator: ":")
    }

    /// `DYLD_INSERT_LIBRARIES` without our library, keeping everything else. Nil when nothing
    /// else is left, meaning the variable should be removed.
    static func removingOurs(from existing: String?) -> String? {
        let others = entries(of: existing).filter { !isOurs($0) }
        return others.isEmpty ? nil : others.joined(separator: ":")
    }

    private static func entries(of value: String?) -> [String] {
        (value ?? "").split(separator: ":").map(String.init).filter { !$0.isEmpty }
    }
}

extension SimulatorSession: NetworkRoutingSession {
    /// Trusts the route's certificate, then sets the variables. Apps already running are not routed
    /// until relaunched; an app launched while the route is on keeps working when the proxy stops
    /// (it connects directly) and is captured again when a proxy listens on the same port.
    /// WKWebView and Safari are never routed (see `NetworkRouteLibrary`).
    public func setNetworkRoute(_ route: NetworkRoute?) async throws {
        let udid = device.id.rawValue
        let current = try await launchdValue(of: NetworkRouteEnvironment.insertName)

        guard let route else {
            // Leaves the certificate trusted, and any library another tool inserted.
            let remaining = NetworkRouteEnvironment.removingOurs(from: current)
            if let remaining {
                try await simctl.check(
                    ["spawn", udid, "launchctl", "setenv", NetworkRouteEnvironment.insertName, remaining],
                    operation: "to restore the library list of \(device.name)")
            }
            var names = [NetworkRouteEnvironment.hostName, NetworkRouteEnvironment.portName]
            if remaining == nil { names.append(NetworkRouteEnvironment.insertName) }
            try await simctl.check(
                ["spawn", udid, "launchctl", "unsetenv"] + names,
                operation: "to take \(device.name) off the proxy")
            return
        }

        let host = route.proxyHost.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !host.isEmpty, !host.contains(where: \.isWhitespace) else {
            throw DeviceError.operationFailed("The proxy address \"\(route.proxyHost)\" is not a host name or IP address.")
        }
        guard (1...65535).contains(route.proxyPort) else {
            throw DeviceError.operationFailed("The proxy port \(route.proxyPort) is not between 1 and 65535.")
        }
        guard FileManager.default.fileExists(atPath: route.certificateURL.path) else {
            throw DeviceError.operationFailed("The certificate \(route.certificateURL.path) does not exist, so \(device.name) cannot trust it.")
        }

        let library = try await NetworkRouteLibrary.ensureBuilt(in: networkRouteDirectory, developerDirectory: simctl.developerDirectory)

        let trust = try await simctl.run(["keychain", udid, "add-root-cert", route.certificateURL.path], timeout: .seconds(60))
        guard trust.succeeded else {
            throw DeviceError.operationFailed(
                "\(device.name) could not trust the certificate \(route.certificateURL.lastPathComponent): \(trust.failureMessage)")
        }

        try await simctl.check(
            [
                "spawn", udid, "launchctl", "setenv",
                NetworkRouteEnvironment.insertName, NetworkRouteEnvironment.inserting(library.path, into: current),
                NetworkRouteEnvironment.hostName, host,
                NetworkRouteEnvironment.portName, String(route.proxyPort),
            ],
            operation: "to put \(device.name) on the proxy")
    }

    /// A variable of the simulator's launchd, or nil when it is not set.
    private func launchdValue(of name: String) async throws -> String? {
        let output = try await simctl.run(["spawn", device.id.rawValue, "launchctl", "getenv", name], timeout: .seconds(30))
        let value = output.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)
        if output.succeeded || value.isEmpty { return value.isEmpty ? nil : value }
        throw DeviceError.operationFailed("Failed to read \(name) of \(device.name): \(output.failureMessage)")
    }
}
