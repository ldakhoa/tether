import Foundation
import NetworkExtension
import SystemExtensions
import TetherNetworkFilter

struct SetupFailure: LocalizedError {
    let message: String
    let code: Int32

    init(_ message: String, code: Int32 = 1) {
        self.message = message
        self.code = code
    }

    var errorDescription: String? { message }
}

struct ExtensionStatus: Sendable {
    let bundleVersion: String
    let isEnabled: Bool
    let isAwaitingUserApproval: Bool
    let isUninstalling: Bool

    init(_ properties: OSSystemExtensionProperties) {
        bundleVersion = properties.bundleVersion
        isEnabled = properties.isEnabled
        isAwaitingUserApproval = properties.isAwaitingUserApproval
        isUninstalling = properties.isUninstalling
    }
}

@MainActor
final class ExtensionRequest: NSObject, @preconcurrency OSSystemExtensionRequestDelegate {
    private var pending: CheckedContinuation<[ExtensionStatus], Error>?
    private var timer: Task<Void, Never>?
    private let ignoreRunning: Bool

    init(ignoreRunning: Bool) { self.ignoreRunning = ignoreRunning }

    func submit(activate: Bool) async throws -> [ExtensionStatus] {
        let identifier = FilterIdentity.provider
        let request = activate
            ? OSSystemExtensionRequest.activationRequest(forExtensionWithIdentifier: identifier, queue: .main)
            : OSSystemExtensionRequest.propertiesRequest(forExtensionWithIdentifier: identifier, queue: .main)
        request.delegate = self
        defer {
            request.delegate = nil
            withExtendedLifetime(self) {}
        }
        return try await withCheckedThrowingContinuation { continuation in
            pending = continuation
            waitForReply(approval: false)
            OSSystemExtensionManager.shared.submitRequest(request)
        }
    }

    private func waitForReply(approval: Bool) {
        timer?.cancel()
        timer = Task { [weak self] in
            let deadline = ContinuousClock.now + .seconds(approval ? 120 : 45)
            while ContinuousClock.now < deadline {
                do { try await Task.sleep(until: min(deadline, .now + .seconds(2)), clock: .continuous) } catch { return }
                if approval, self?.ignoreRunning == false, !FilterInstallation.safeToInstall() {
                    self?.finish(.failure(SetupFailure("Devices came into use. Stop them before finishing network setup.")))
                    return
                }
            }
            self?.finish(.failure(approval
                ? SetupFailure("Approval is still needed. Approve Tether Network in System Settings, then run --install again.", code: 2)
                : SetupFailure("macOS did not answer the system extension request.", code: 6)))
        }
    }

    private func finish(_ result: Result<[ExtensionStatus], Error>) {
        timer?.cancel()
        pending?.resume(with: result)
        pending = nil
    }

    func request(_ request: OSSystemExtensionRequest, foundProperties properties: [OSSystemExtensionProperties]) {
        finish(.success(properties.map(ExtensionStatus.init)))
    }

    func request(_ request: OSSystemExtensionRequest, actionForReplacingExtension existing: OSSystemExtensionProperties,
                 withExtension replacement: OSSystemExtensionProperties) -> OSSystemExtensionRequest.ReplacementAction {
        guard pending != nil, ignoreRunning || FilterInstallation.safeToInstall(),
              FilterInstallation.decision(installed: [existing.bundleVersion], bundled: replacement.bundleVersion) == .replace
        else { return .cancel }
        return .replace
    }

    func requestNeedsUserApproval(_ request: OSSystemExtensionRequest) {
        guard pending != nil else { return }
        print("Approve Tether Network in System Settings → General → Login Items & Extensions → Network Extensions. Waiting up to two minutes.")
        waitForReply(approval: true)
    }

    func request(_ request: OSSystemExtensionRequest, didFinishWithResult result: OSSystemExtensionRequest.Result) {
        switch result {
        case .completed: finish(.success([]))
        case .willCompleteAfterReboot: finish(.failure(SetupFailure("Restart this Mac, then run --install again.", code: 3)))
        @unknown default: finish(.failure(SetupFailure("The system extension did not finish installing.")))
        }
    }

    func request(_ request: OSSystemExtensionRequest, didFailWithError error: Error) {
        finish(.failure(error))
    }
}

@main
@MainActor
struct Manager {
    static let usage = "TetherNetwork --status | --install [--ignore-running-devices] | --off"

    static func main() async {
        do {
            try await run(Array(CommandLine.arguments.dropFirst()))
        } catch {
            FileHandle.standardError.write(Data((error.localizedDescription + "\n").utf8))
            exit((error as? SetupFailure)?.code ?? 1)
        }
    }

    static func run(_ arguments: [String]) async throws {
        if arguments == ["--help"] { print(usage); return }
        guard [["--status"], ["--off"], ["--install"], ["--install", "--ignore-running-devices"]].contains(arguments) else {
            throw SetupFailure(usage, code: 64)
        }
        guard Bundle.main.bundleIdentifier == FilterIdentity.manager, FilterIdentity.team != nil,
              let build = Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String else {
            throw SetupFailure("Run the signed Tether Network app from Applications.")
        }
        let manager = NEFilterManager.shared()
        try await load(manager)
        if arguments == ["--off"] {
            try await disable(manager)
            print("Tether Network is switched off.")
            return
        }
        let ignore = arguments.contains("--ignore-running-devices")
        let properties = try await ExtensionRequest(ignoreRunning: ignore).submit(activate: false)
        let versions = properties.map(\.bundleVersion)
        let decision = FilterInstallation.decision(installed: versions, bundled: build)
        if arguments == ["--status"] {
            let status = properties.contains(where: \.isUninstalling) ? "pending removal"
                : properties.contains(where: \.isAwaitingUserApproval) ? "approval needed"
                : properties.contains(where: \.isEnabled) ? "approved" : properties.isEmpty ? "not installed" : "disabled"
            let running = manager.isEnabled ? await responding() : false
            print("Network filter: \(status), \(manager.isEnabled ? "enabled" : "off"), \(running ? "responding" : "not confirmed")")
            print("Network filter version: app \(build), extension \(versions.isEmpty ? "none" : versions.joined(separator: ", "))")
            if decision == .decline { throw SetupFailure("Check the installed versions. Tether will not downgrade or replace a pending extension.") }
            if decision == .replace { throw SetupFailure("The extension is behind the app. Run tether-fleet migrate net-filter at this Mac.") }
            guard status == "approved", running, decision == .enable else {
                throw SetupFailure("Offline tests are unavailable. Check Network Extensions and run tether-fleet setup ios at this Mac.")
            }
            return
        }
        guard Bundle.main.bundleURL.deletingLastPathComponent().path == "/Applications",
              FilterInstallation.localOperator(terminal: isatty(STDIN_FILENO) == 1, environment: ProcessInfo.processInfo.environment) else {
            throw SetupFailure("Install from a local terminal on this Mac with Tether Network in Applications.")
        }
        let embedded = Bundle.main.bundleURL.appending(path: "Contents/Library/SystemExtensions/\(FilterIdentity.provider).systemextension")
        guard let service = Bundle(url: embedded), service.bundleIdentifier == FilterIdentity.provider,
              service.object(forInfoDictionaryKey: "CFBundleVersion") as? String == build else {
            throw SetupFailure("The embedded network extension is missing or does not match this app.")
        }
        guard decision != .decline, !properties.contains(where: \.isUninstalling) else {
            throw SetupFailure("A newer or pending system extension is installed. Finish any pending restart and check --status.")
        }
        if decision == .enable, properties.contains(where: \.isEnabled), manager.isEnabled, await responding() {
            print("The network filter is up to date and responding.")
            return
        }
        try checkUsage(ignore: ignore)
        print("Installing can interrupt this Mac’s connections. The filter checks new socket connections system-wide without reading their contents.")
        print("Install and enable Tether Network? [y/N]")
        guard let answer = readLine(), ["y", "yes"].contains(answer.lowercased()) else { throw SetupFailure("Cancelled.") }
        try checkUsage(ignore: ignore)
        if decision != .enable || !properties.contains(where: \.isEnabled) {
            if decision == .replace {
                try await load(manager)
                try await disable(manager)
            }
            _ = try await ExtensionRequest(ignoreRunning: ignore).submit(activate: true)
        }
        try checkUsage(ignore: ignore)
        try await load(manager)
        let configuration = NEFilterProviderConfiguration()
        configuration.filterSockets = true
        configuration.filterPackets = false
        configuration.filterDataProviderBundleIdentifier = FilterIdentity.provider
        manager.providerConfiguration = configuration
        manager.localizedDescription = "Tether Network"
        manager.isEnabled = true
        print("Allow Tether Network to filter connections if macOS asks.")
        try await manager.saveToPreferences()
        let deadline = ContinuousClock.now + .seconds(30)
        while ContinuousClock.now < deadline {
            if await responding() {
                print("The filter is responding. No simulator is blocked by installation.")
                return
            }
            try await Task.sleep(for: .milliseconds(500))
        }
        throw SetupFailure("Installed but the filter has not answered. Check Network Extensions or run --off to disable it.", code: 8)
    }

    static func checkUsage(ignore: Bool) throws {
        guard ignore || FilterInstallation.safeToInstall() else {
            throw SetupFailure("Stop simulators, emulators, Tether commands and servers before installing the filter.")
        }
    }

    static func load(_ manager: NEFilterManager) async throws {
        try await manager.loadFromPreferences()
        if let configuration = manager.providerConfiguration,
           configuration.filterDataProviderBundleIdentifier != FilterIdentity.provider {
            throw SetupFailure("This configuration belongs to another network filter. Nothing was changed.")
        }
    }

    static func disable(_ manager: NEFilterManager) async throws {
        if manager.isEnabled {
            manager.isEnabled = false
            try await manager.saveToPreferences()
        }
    }

    static func responding() async -> Bool {
        guard let service = SystemFilterChannel() else { return false }
        defer { service.close() }
        return await service.request(.check, device: UUID()) == .ready
    }
}
