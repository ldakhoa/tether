import AppKit
import Foundation
import Observation
import TetherCore
import TetherDiagnostics

/// What Help ▸ Export Diagnostics… collects, from the app's own values.
enum DiagnosticsSetup {
    /// The configuration the app exports with.
    /// - Parameters:
    ///   - deviceNames: the name of every device and simulator the registry knows; none of them
    ///     may reach the file.
    ///   - settings: the app's defaults domain.
    ///   - socketPath: the agent server's socket, when it has one.
    static func configuration(
        info: [String: Any],
        settings: [String: Any],
        deviceNames: [String],
        socketPath: String?,
        identity: HostIdentity = .current(),
        macNames: [String] = [Host.current().localizedName].compactMap { $0 }
    ) -> DiagnosticsConfiguration {
        var configuration = DiagnosticsConfiguration(identity: identity)
        // The build that is exporting: its folder, and its log subsystem only when it is not the
        // release (the release reads every `dev.tether` subsystem, as before).
        let build = TetherIdentity.resolving(info["CFBundleIdentifier"] as? String)
        if !build.isRelease {
            let support = identity.homePath + "/Library/Application Support/" + build.displayName
            if configuration.socketPath == configuration.applicationSupportPath + "/mcp.sock" {
                configuration.socketPath = support + "/mcp.sock"
            }
            configuration.applicationSupportPath = support
            configuration.appName = build.displayName
            configuration.subsystemPrefix = build.loggerSubsystem
        }
        configuration.appVersion = info["CFBundleShortVersionString"] as? String ?? "unknown"
        configuration.appBuild = info["CFBundleVersion"] as? String ?? "unknown"
        if let identifier = info["CFBundleIdentifier"] as? String { configuration.bundleIdentifier = identifier }
        configuration.settings = SettingsValue.strings(from: settings)
        configuration.agents = agentTargets
        if let socketPath, !socketPath.isEmpty { configuration.socketPath = socketPath }
        configuration.extraRedactions = redactions(deviceNames: deviceNames, macNames: macNames + [identity.computerName].compactMap { $0 })
        return configuration
    }

    /// The configuration for this app, this Mac and the devices the registry knows now.
    static func live(registry: DeviceRegistry, socketURL: URL?) async -> DiagnosticsConfiguration {
        let names = await registry.refresh().map(\.name)
        let bundle = Bundle.main
        return configuration(
            info: bundle.infoDictionary ?? [:],
            settings: UserDefaults.standard.persistentDomain(forName: Tether.bundleIdentifier) ?? [:],
            deviceNames: names,
            socketPath: socketURL?.path(percentEncoded: false)
        )
    }

    /// The clients Settings ▸ Agents can connect, and where each keeps Tether's entry. The marker
    /// is the helper's name, which every entry's command ends with.
    static var agentTargets: [DiagnosticsConfiguration.AgentTarget] {
        AgentSetup.Client.allCases.compactMap { client in
            let path: String? = switch client {
            case .claudeCode: "~/.claude.json"
            case .codex: "~/.codex/config.toml"
            case .cursor: "~/.cursor/mcp.json"
            case .vsCode: "~/Library/Application Support/Code/User/mcp.json"
            case .antigravity: "~/" + AgentSetup.antigravityConfigRelativePath
            case .manual: nil
            }
            return path.map { .init(name: client.displayName, configPath: $0, marker: Tether.mcpExecutableName) }
        }
    }

    /// Device and Mac names, each once, without blanks.
    static func redactions(deviceNames: [String], macNames: [String]) -> [String] {
        var seen = Set<String>()
        return (deviceNames + macNames)
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty && seen.insert($0).inserted }
    }

    /// `Tether Diagnostics 2026-12-04.zip`.
    static func defaultFileName(for date: Date) -> String {
        "Tether Diagnostics \(date.formatted(.iso8601.year().month().day())).zip"
    }
}

/// The Export Diagnostics sheet: collects once, shows what would be saved, saves that.
@MainActor
@Observable
final class DiagnosticsExportModel: Identifiable {
    enum Phase {
        case collecting
        case ready(DiagnosticsReport)
        case saving(DiagnosticsReport)
        case failed(String, DiagnosticsReport?)
    }

    let id = UUID()
    private(set) var phase: Phase = .collecting
    private let makeConfiguration: @Sendable () async -> DiagnosticsConfiguration
    private let sources: [any DiagnosticSource]?
    /// Help ▸ Report a Bug…: the page the sheet opens in the browser after the file is saved and
    /// shown in Finder. Nil for a plain export.
    let issuePage: URL?

    init(
        sources: [any DiagnosticSource]? = nil,
        issuePage: URL? = nil,
        configuration: @escaping @Sendable () async -> DiagnosticsConfiguration
    ) {
        self.makeConfiguration = configuration
        self.sources = sources
        self.issuePage = issuePage
    }

    var report: DiagnosticsReport? {
        switch phase {
        case .collecting: nil
        case .ready(let report), .saving(let report): report
        case .failed(_, let report): report
        }
    }

    var isBusy: Bool {
        switch phase {
        case .collecting, .saving: true
        case .ready, .failed: false
        }
    }

    var errorMessage: String? {
        if case .failed(let message, _) = phase { return message }
        return nil
    }

    /// Runs the sources. The sheet calls it when it shows.
    func collect() async {
        phase = .collecting
        let configuration = await makeConfiguration()
        let exporter = DiagnosticsExporter(configuration: configuration, sources: sources)
        let report = await Task.detached(priority: .userInitiated) { await exporter.collect() }.value
        phase = .ready(report)
    }

    /// Saves what the sheet shows to `destination`. Returns where it went, or nil when it failed
    /// (the sheet then shows why).
    @discardableResult
    func save(to destination: URL) async -> URL? {
        guard let report else { return nil }
        phase = .saving(report)
        do {
            let saved = try await Task.detached(priority: .userInitiated) { try report.write(to: destination) }.value
            phase = .ready(report)
            return saved
        } catch {
            phase = .failed("The file could not be saved: \(error.localizedDescription)", report)
            return nil
        }
    }

    /// A file's size as Finder writes it.
    static func sizeText(_ bytes: Int) -> String {
        bytes.formatted(.byteCount(style: .file))
    }
}
