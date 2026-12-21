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

    static func entries(of value: String?) -> [String] {
        (value ?? "").split(separator: ":").map(String.init).filter { !$0.isEmpty }
    }
}

extension SimulatorSession: NetworkRoutingSession {
    /// Trusts the certificate, then sets the simulator's own proxy for apps, WKWebView and Safari.
    /// Runtimes without a writable dynamic store fall back to NSURLSession in newly launched apps.
    public func setNetworkRoute(_ route: NetworkRoute?) async throws {
        let routing = SimulatorNetworkRouting(simctl: simctl, udid: device.id.rawValue, name: device.name, directory: networkRouteDirectory)
        try await routing.setNetworkRoute(route)
    }
}

struct SimulatorNetworkRouting {
    let simctl: Simctl
    let udid: String
    let name: String
    let directory: URL

    func setNetworkRoute(_ route: NetworkRoute?) async throws {
        guard let route else {
            return try await clear()
        }

        let host = route.proxyHost.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !host.isEmpty, !host.contains(where: \.isWhitespace) else {
            throw DeviceError.operationFailed("The proxy address \"\(route.proxyHost)\" is not a host name or IP address.")
        }
        guard (1...65535).contains(route.proxyPort) else {
            throw DeviceError.operationFailed("The proxy port \(route.proxyPort) is not between 1 and 65535.")
        }
        guard FileManager.default.fileExists(atPath: route.certificateURL.path) else {
            throw DeviceError.operationFailed("The certificate \(route.certificateURL.path) does not exist, so \(name) cannot trust it.")
        }

        let trust = try await simctl.run(["keychain", udid, "add-root-cert", route.certificateURL.path], timeout: .seconds(60))
        guard trust.succeeded else {
            throw DeviceError.operationFailed(
                "\(name) could not trust the certificate \(route.certificateURL.lastPathComponent): \(trust.failureMessage)")
        }

        do {
            try await runHelper(["set", host, String(route.proxyPort)])
        } catch {
            try Task.checkCancellation()
            try await insertLibrary(host: host, port: route.proxyPort)
        }
    }

    private func runHelper(_ arguments: [String]) async throws {
        let helper = try await NetworkRouteHelper.ensureBuilt(in: directory, developerDirectory: simctl.developerDirectory)
        try await simctl.check(["spawn", udid, helper.path] + arguments, operation: "to change the proxy of \(name)")
    }

    private func insertLibrary(host: String, port: Int) async throws {
        let library = try await NetworkRouteLibrary.ensureBuilt(in: directory, developerDirectory: simctl.developerDirectory)
        let current = try await insertedLibraries()
        try await simctl.check(
            [
                "spawn", udid, "launchctl", "setenv",
                NetworkRouteEnvironment.insertName, NetworkRouteEnvironment.inserting(library.path, into: current),
                NetworkRouteEnvironment.hostName, host,
                NetworkRouteEnvironment.portName, String(port),
            ],
            operation: "to put \(name) on the proxy")
    }

    /// Takes the simulator off the proxy. A simulator that is shut down (or gone) is off it
    /// already: the route lives in its launchd environment and the `State:` keys of its dynamic
    /// store, and neither survives a shutdown, so a reset that fails because it is off succeeds.
    private func clear() async throws {
        do {
            try await clearRunning()
        } catch {
            try Task.checkCancellation()
            if (try? await isShutDown()) == true { return }
            throw error
        }
    }

    /// Whether `simctl` lists the simulator as shut down, or no longer lists it.
    func isShutDown() async throws -> Bool {
        let output = try await simctl.check(["list", "-j", "devices"], timeout: .seconds(60), operation: "to list the simulators")
        struct Listing: Decodable {
            struct Device: Decodable {
                let udid: String
                let state: String
            }

            let devices: [String: [Device]]
        }
        guard let listing = try? JSONDecoder().decode(Listing.self, from: Data(output.standardOutput.utf8)) else { return false }
        guard let device = listing.devices.values.joined().first(where: { $0.udid == udid }) else { return true }
        return device.state == "Shutdown"
    }

    private func clearRunning() async throws {
        var helperError: (any Error)?
        do {
            try await runHelper(["clear"])
        } catch {
            helperError = error
        }

        let current = try await insertedLibraries()
        guard NetworkRouteEnvironment.entries(of: current).contains(where: NetworkRouteEnvironment.isOurs) else {
            if let helperError { throw helperError }
            return
        }
        let remaining = NetworkRouteEnvironment.removingOurs(from: current)
        var names = [NetworkRouteEnvironment.hostName, NetworkRouteEnvironment.portName]
        if let remaining {
            try await simctl.check(
                ["spawn", udid, "launchctl", "setenv", NetworkRouteEnvironment.insertName, remaining],
                operation: "to restore the library list of \(name)")
        } else {
            names.append(NetworkRouteEnvironment.insertName)
        }
        try await simctl.check(["spawn", udid, "launchctl", "unsetenv"] + names, operation: "to take \(name) off the proxy")
    }

    private func insertedLibraries() async throws -> String? {
        let output = try await simctl.run(["spawn", udid, "launchctl", "getenv", NetworkRouteEnvironment.insertName], timeout: .seconds(30))
        let value = output.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)
        if output.succeeded || value.isEmpty { return value.isEmpty ? nil : value }
        throw DeviceError.operationFailed("Failed to read \(NetworkRouteEnvironment.insertName) of \(name): \(output.failureMessage)")
    }
}
