import Foundation
import Synchronization
import TetherCore
import TetherCoreTesting
import TetherInspector

/// Wraps a `FakeSession` and makes chosen operations fail or take time, or hides capabilities
/// and settings, so the inspector's error paths can be tested and looked at.
public final class ScriptedSession: DeviceSession {
    public enum Operation: Hashable, Sendable {
        case installedApps, launchApp, terminateApp, installApp, uninstallApp, downloadAppData
        case replaceAppData, appIcon
        case diagnosticReports, readDiagnosticReport, deleteDiagnosticReport, recentLogs
        case settings, apply, setSimulatedLocation, playRoute
    }

    private struct State {
        var failures: [Operation: String] = [:]
        var delays: [Operation: Duration] = [:]
        var hiddenSettings: Set<DeviceSettingsModel.SettingField> = []
        var applyCallCount = 0
        var iconless: Set<String> = []
        var iconRequests: [String: Int] = [:]
        var runningIconRequests = 0
        var maxRunningIconRequests = 0
    }

    public let base: FakeSession
    public let capabilities: DeviceCapabilities
    private let state = Mutex(State())

    /// `capabilities` defaults to everything `base` can do.
    public init(base: FakeSession, capabilities: DeviceCapabilities? = nil) {
        self.base = base
        self.capabilities = capabilities ?? base.capabilities
    }

    public var device: DeviceDescriptor { base.device }
    public var display: (any DeviceDisplay)? { base.display }

    // MARK: Control

    /// Makes `operation` throw `DeviceError.operationFailed(message)`.
    public func fail(_ operation: Operation, message: String = "The device refused.") {
        state.withLock { $0.failures[operation] = message }
    }

    public func succeed(_ operation: Operation) {
        state.withLock { _ = $0.failures.removeValue(forKey: operation) }
    }

    /// Makes `operation` wait `delay` before it runs.
    public func delay(_ operation: Operation, by delay: Duration) {
        state.withLock { $0.delays[operation] = delay }
    }

    /// Reports these settings as nil, as a device that cannot change them would.
    public func hideSettings(_ fields: Set<DeviceSettingsModel.SettingField>) {
        state.withLock { $0.hiddenSettings = fields }
    }

    public var applyCallCount: Int { state.withLock { $0.applyCallCount } }

    /// Makes `appIcon` return nil for these bundle identifiers, as a device without their icons would.
    public func withoutIcons(for bundleIDs: Set<String>) {
        state.withLock { $0.iconless = bundleIDs }
    }

    /// How many times `appIcon` was asked for `bundleID`.
    public func iconRequestCount(for bundleID: String) -> Int {
        state.withLock { $0.iconRequests[bundleID, default: 0] }
    }

    /// The total number of `appIcon` calls.
    public var totalIconRequests: Int {
        state.withLock { $0.iconRequests.values.reduce(0, +) }
    }

    /// The most `appIcon` calls that were in flight at the same time.
    public var maxConcurrentIconRequests: Int {
        state.withLock { $0.maxRunningIconRequests }
    }

    private func check(_ operation: Operation) async throws {
        let (failure, delay) = state.withLock { ($0.failures[operation], $0.delays[operation]) }
        if let delay { try await Task.sleep(for: delay) }
        if let failure { throw DeviceError.operationFailed(failure) }
    }

    // MARK: Apps

    public func installedApps() async throws -> [AppInfo] {
        try await check(.installedApps)
        return try await base.installedApps()
    }

    public func foregroundApp() async throws -> AppInfo? { try await base.foregroundApp() }

    @discardableResult
    public func launchApp(bundleID: String, options: AppLaunchOptions) async throws -> Int32? {
        try await check(.launchApp)
        return try await base.launchApp(bundleID: bundleID, options: options)
    }

    public func terminateApp(bundleID: String) async throws {
        try await check(.terminateApp)
        try await base.terminateApp(bundleID: bundleID)
    }

    public func installApp(at url: URL) async throws {
        try await check(.installApp)
        try await base.installApp(at: url)
    }

    public func uninstallApp(bundleID: String) async throws {
        try await check(.uninstallApp)
        try await base.uninstallApp(bundleID: bundleID)
    }

    public func downloadAppData(bundleID: String, to directory: URL) async throws -> URL {
        try await check(.downloadAppData)
        return try await base.downloadAppData(bundleID: bundleID, to: directory)
    }

    public func replaceAppData(bundleID: String, with package: URL) async throws {
        try await check(.replaceAppData)
        try await base.replaceAppData(bundleID: bundleID, with: package)
    }

    public func appIcon(bundleID: String) async throws -> Data? {
        let iconless = state.withLock { state in
            state.iconRequests[bundleID, default: 0] += 1
            state.runningIconRequests += 1
            state.maxRunningIconRequests = max(state.maxRunningIconRequests, state.runningIconRequests)
            return state.iconless.contains(bundleID)
        }
        defer { state.withLock { $0.runningIconRequests -= 1 } }
        try await check(.appIcon)
        return iconless ? nil : try await base.appIcon(bundleID: bundleID)
    }

    // MARK: Diagnostics

    public func diagnosticReports() async throws -> [DiagnosticReport] {
        try await check(.diagnosticReports)
        return try await base.diagnosticReports()
    }

    public func readDiagnosticReport(_ id: DiagnosticReport.ID) async throws -> Data {
        try await check(.readDiagnosticReport)
        return try await base.readDiagnosticReport(id)
    }

    public func deleteDiagnosticReport(_ id: DiagnosticReport.ID) async throws {
        try await check(.deleteDiagnosticReport)
        try await base.deleteDiagnosticReport(id)
    }

    public func logStream(matching filter: LogFilter) -> AsyncThrowingStream<LogEntry, any Error> {
        base.logStream(matching: filter)
    }

    public func recentLogs(matching filter: LogFilter, last interval: Duration, limit: Int) async throws -> [LogEntry] {
        try await check(.recentLogs)
        return try await base.recentLogs(matching: filter, last: interval, limit: limit)
    }

    // MARK: Settings

    public func settings() async throws -> DeviceSettingsState {
        try await check(.settings)
        var settings = try await base.settings()
        let hidden = state.withLock { $0.hiddenSettings }
        if hidden.contains(.appearance) { settings.appearance = nil }
        if hidden.contains(.contentSize) { settings.contentSize = nil }
        if hidden.contains(.increaseContrast) { settings.increaseContrast = nil }
        if hidden.contains(.reduceMotion) { settings.reduceMotion = nil }
        if hidden.contains(.showBorders) { settings.showBorders = nil }
        if hidden.contains(.reduceTransparency) { settings.reduceTransparency = nil }
        if hidden.contains(.voiceOver) { settings.voiceOver = nil }
        if hidden.contains(.slowAnimations) { settings.slowAnimations = nil }
        if hidden.contains(.colorFilter) { settings.colorFilter = nil }
        if hidden.contains(.liquidGlass) { settings.liquidGlass = nil }
        if hidden.contains(.volume) { settings.volume = nil }
        if hidden.contains(.audioOutput) { settings.audioOutput = nil }
        if hidden.contains(.audioInput) { settings.audioInput = nil }
        return settings
    }

    public func apply(_ setting: DeviceSetting) async throws {
        state.withLock { $0.applyCallCount += 1 }
        try await check(.apply)
        try await base.apply(setting)
    }

    public func setSimulatedLocation(_ location: GeoLocation?) async throws {
        try await check(.setSimulatedLocation)
        try await base.setSimulatedLocation(location)
    }

    public func playRoute(_ route: [GeoLocation], speed: Double) async throws {
        try await check(.playRoute)
        try await base.playRoute(route, speed: speed)
    }

    public func invalidate() async { await base.invalidate() }
}
