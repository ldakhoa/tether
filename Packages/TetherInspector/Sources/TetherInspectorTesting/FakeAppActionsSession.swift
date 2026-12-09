import Foundation
import Synchronization
import TetherCore
import TetherCoreTesting

/// Wraps a `FakeSession` and adds the app actions, recording every call with its arguments.
/// Actions can be made to fail or take time, and `appActions` can leave some out.
public final class FakeAppActionsSession: AppActionsSession {
    /// A call the App Actions tab made, with its arguments.
    public enum Call: Hashable, Sendable {
        case sendPush(payload: Data, bundleID: String)
        case changePermission(PermissionChange, PrivacyService, bundleID: String?)
        case readStatusBar
        case setStatusBar(StatusBarOverride?)
        case resetKeychain
        case launchApp(bundleID: String, options: AppLaunchOptions)
        case openURL(URL)
        case readUserDefaults(bundleID: String, domain: String?)
        case setUserDefault(DefaultsValue, key: String, domain: String?, bundleID: String)
        case removeUserDefault(key: String, domain: String?, bundleID: String)
    }

    public enum Operation: Hashable, Sendable {
        case sendPush, changePermission, readStatusBar, setStatusBar, resetKeychain, launchApp, openURL
        case readUserDefaults, setUserDefault, removeUserDefault
        case installedApps
    }

    private struct State {
        var calls: [Call] = []
        var failures: [Operation: String] = [:]
        var delays: [Operation: Duration] = [:]
        var statusBar: StatusBarOverride?
        var permissions: [AppPermissionEntry] = []
        var defaults: [String: [DefaultsDomainContents]] = [:]
    }

    public let base: FakeSession
    public let capabilities: DeviceCapabilities
    public let appActions: AppActionKinds
    private let state = Mutex(State())

    /// `capabilities` defaults to everything `base` can do.
    public init(base: FakeSession, appActions: AppActionKinds = .all, capabilities: DeviceCapabilities? = nil) {
        self.base = base
        self.appActions = appActions
        self.capabilities = capabilities ?? base.capabilities
    }

    public var device: DeviceDescriptor { base.device }
    public var display: (any DeviceDisplay)? { base.display }

    // MARK: Control

    /// Every call so far, oldest first.
    public var calls: [Call] { state.withLock { $0.calls } }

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

    /// What `statusBarOverride()` reports.
    public var statusBar: StatusBarOverride? {
        get { state.withLock { $0.statusBar } }
        set { state.withLock { $0.statusBar = newValue } }
    }

    /// What `userDefaults(of:in:)` reports for `bundleID`: its own domain first, then its app groups.
    public func setUserDefaults(_ contents: [DefaultsDomainContents], for bundleID: String) {
        state.withLock { $0.defaults[bundleID] = contents }
    }

    /// The saved values of one domain of `bundleID` now, by key.
    public func savedDefaults(of bundleID: String, in domain: String) -> [String: DefaultsValue] {
        state.withLock { state in
            let entries = state.defaults[bundleID]?.first { $0.domain.name == domain }?.entries ?? []
            return Dictionary(uniqueKeysWithValues: entries.map { ($0.key, $0.value) })
        }
    }

    private func check(_ operation: Operation, record call: Call? = nil) async throws {
        let delay = state.withLock { $0.delays[operation] }
        if let delay { try await Task.sleep(for: delay) }
        try state.withLock { state in
            if let call { state.calls.append(call) }
            if let message = state.failures[operation] { throw DeviceError.operationFailed(message) }
        }
    }

    private func require(_ kind: AppActionKinds, _ name: String) throws {
        guard appActions.isSuperset(of: kind) else { throw DeviceError.unsupported(name) }
    }

    // MARK: DeviceSession

    public func installedApps() async throws -> [AppInfo] {
        try await check(.installedApps)
        return try await base.installedApps()
    }

    public func foregroundApp() async throws -> AppInfo? {
        try await base.foregroundApp()
    }

    @discardableResult
    public func launchApp(bundleID: String, options: AppLaunchOptions) async throws -> Int32? {
        try await check(.launchApp, record: .launchApp(bundleID: bundleID, options: options))
        return try await base.launchApp(bundleID: bundleID, options: options)
    }

    public func terminateApp(bundleID: String) async throws {
        try await base.terminateApp(bundleID: bundleID)
    }

    public func openURL(_ url: URL) async throws {
        try await check(.openURL, record: .openURL(url))
        try await base.openURL(url)
    }

    public func appIcon(bundleID: String) async throws -> Data? {
        try await base.appIcon(bundleID: bundleID)
    }

    public func screenshot() async throws -> Screenshot {
        try await base.screenshot()
    }

    // MARK: AppActionsSession

    public func sendPushNotification(_ payload: Data, to bundleID: String) async throws {
        try require(.pushNotifications, "push notifications")
        if let problem = PushPayload.problem(in: payload) { throw problem }
        try await check(.sendPush, record: .sendPush(payload: payload, bundleID: bundleID))
    }

    public func changePermission(_ change: PermissionChange, of service: PrivacyService, for bundleID: String?) async throws {
        try require(.permissions, "changing permissions")
        try await check(.changePermission, record: .changePermission(change, service, bundleID: bundleID))
        state.withLock { state in
            state.permissions.removeAll {
                (bundleID == nil || $0.bundleID == bundleID) && (service == .all || $0.service == service)
            }
            guard let bundleID, change != .reset else { return }
            state.permissions.append(AppPermissionEntry(
                bundleID: bundleID, service: service, authorization: change == .grant ? "granted" : "denied"
            ))
        }
    }

    public func listPermissions(for bundleID: String?) async throws -> AppPermissionsSnapshot {
        try require(.permissions, "listing permissions")
        return state.withLock { state in
            AppPermissionsSnapshot(entries: state.permissions.filter { bundleID == nil || $0.bundleID == bundleID })
        }
    }

    public func statusBarOverride() async throws -> StatusBarOverride? {
        try require(.statusBar, "overriding the status bar")
        try await check(.readStatusBar, record: .readStatusBar)
        return statusBar
    }

    public func setStatusBarOverride(_ override: StatusBarOverride?) async throws {
        try require(.statusBar, "overriding the status bar")
        try await check(.setStatusBar, record: .setStatusBar(override))
        statusBar = (override?.isEmpty ?? true) ? nil : override
    }

    public func resetKeychain() async throws {
        try require(.keychainReset, "resetting the keychain")
        try await check(.resetKeychain, record: .resetKeychain)
    }

    // MARK: User defaults

    public func userDefaults(of bundleID: String, in domain: String?) async throws -> [DefaultsDomainContents] {
        try require(.userDefaults, "reading an app's preferences")
        try await check(.readUserDefaults, record: .readUserDefaults(bundleID: bundleID, domain: domain))
        let all = state.withLock { $0.defaults[bundleID] ?? [] }
        guard let domain else { return all }
        guard let found = all.first(where: { $0.domain.name == domain }) else {
            throw UserDefaultsProblem.unknownDomain(name: domain, known: all.map(\.domain.name))
        }
        return [found]
    }

    public func setUserDefault(_ value: DefaultsValue, forKey key: String, in domain: String?, of bundleID: String) async throws {
        try require(.userDefaults, "changing an app's preferences")
        try await check(.setUserDefault, record: .setUserDefault(value, key: key, domain: domain, bundleID: bundleID))
        guard !key.isEmpty else { throw UserDefaultsProblem.emptyKey }
        try changeDefaults(of: bundleID, in: domain) { entries in
            entries.removeAll { $0.key == key }
            entries.append(DefaultsEntry(key: key, value: value))
        }
    }

    @discardableResult
    public func removeUserDefault(forKey key: String, in domain: String?, of bundleID: String) async throws -> Bool {
        try require(.userDefaults, "changing an app's preferences")
        try await check(.removeUserDefault, record: .removeUserDefault(key: key, domain: domain, bundleID: bundleID))
        var existed = false
        try changeDefaults(of: bundleID, in: domain) { entries in
            existed = entries.contains { $0.key == key }
            entries.removeAll { $0.key == key }
        }
        return existed
    }

    private func changeDefaults(of bundleID: String, in domain: String?, _ change: (inout [DefaultsEntry]) -> Void) throws {
        try state.withLock { state in
            var all = state.defaults[bundleID] ?? []
            guard !all.isEmpty else { throw DeviceError.operationFailed("\(bundleID) has no preferences.") }
            let index: Int
            if let domain {
                guard let found = all.firstIndex(where: { $0.domain.name == domain }) else {
                    throw UserDefaultsProblem.unknownDomain(name: domain, known: all.map(\.domain.name))
                }
                index = found
            } else {
                index = 0
            }
            var entries = all[index].entries
            change(&entries)
            all[index] = DefaultsDomainContents(domain: all[index].domain, entries: entries)
            state.defaults[bundleID] = all
        }
    }
}
