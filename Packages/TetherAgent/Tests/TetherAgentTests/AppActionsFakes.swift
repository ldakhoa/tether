import Foundation
import Synchronization
import TetherCore
import TetherCoreTesting

/// What an `AppActionsFakeSession` was asked to do, in order.
enum AppActionCall: Hashable, Sendable {
    case push(payload: String, bundleID: String)
    case permission(PermissionChange, PrivacyService, bundleID: String?)
    case statusBar(StatusBarOverride?)
    case keychainReset
    case launch(bundleID: String, options: AppLaunchOptions)
    case readDefaults(bundleID: String, domain: String?)
    case setDefault(DefaultsValue, key: String, domain: String?, bundleID: String)
    case removeDefault(key: String, domain: String?, bundleID: String)
}

/// A booted simulator that supports the app actions, records every call, and fails with a chosen
/// error when told to. It is its own fake rather than a `FakeSession`, which is not an
/// `AppActionsSession`.
final class AppActionsFakeSession: AppActionsSession {
    private struct State {
        var calls: [AppActionCall] = []
        var failure: (any Error)?
        var statusBar: StatusBarOverride?
        /// What each app has saved: its own domain first, then its app groups.
        var preferences: [String: [DefaultsDomainContents]] = [:]
    }

    let device: DeviceDescriptor
    let appActions: AppActionKinds
    var capabilities: DeviceCapabilities { [] }
    private let state = Mutex(State())

    init(device: DeviceDescriptor, supporting appActions: AppActionKinds = .all) {
        self.device = device
        self.appActions = appActions
    }

    var calls: [AppActionCall] { state.withLock { $0.calls } }

    /// The next call (and every one after it) throws `error`; nil stops that.
    func fail(with error: (any Error)?) { state.withLock { $0.failure = error } }

    private func record(_ call: AppActionCall) throws {
        try state.withLock {
            $0.calls.append(call)
            if let failure = $0.failure { throw failure }
        }
    }

    func sendPushNotification(_ payload: Data, to bundleID: String) async throws {
        if let problem = PushPayload.problem(in: payload) { throw problem }
        try record(.push(payload: String(decoding: payload, as: UTF8.self), bundleID: bundleID))
    }

    func changePermission(_ change: PermissionChange, of service: PrivacyService, for bundleID: String?) async throws {
        try record(.permission(change, service, bundleID: bundleID))
    }

    func statusBarOverride() async throws -> StatusBarOverride? { state.withLock { $0.statusBar } }

    func setStatusBarOverride(_ override: StatusBarOverride?) async throws {
        try record(.statusBar(override))
        state.withLock { $0.statusBar = override?.isEmpty == true ? nil : override }
    }

    func resetKeychain() async throws { try record(.keychainReset) }

    func launchApp(bundleID: String, options: AppLaunchOptions) async throws -> Int32? {
        try record(.launch(bundleID: bundleID, options: options))
        return 4242
    }

    // MARK: Preferences

    /// Gives `bundleID` these domains (its own first).
    func setPreferences(_ domains: [DefaultsDomainContents], for bundleID: String) {
        state.withLock { $0.preferences[bundleID] = domains }
    }

    /// What `key` holds in `domain` of `bundleID` now; the app's own domain for nil.
    func savedPreference(_ key: String, in domain: String? = nil, of bundleID: String) -> DefaultsValue? {
        state.withLock { state in
            let domains = state.preferences[bundleID] ?? []
            let found = domain == nil ? domains.first : domains.first { $0.domain.name == domain }
            return found?.entries.first { $0.key == key }?.value
        }
    }

    func userDefaults(of bundleID: String, in domain: String?) async throws -> [DefaultsDomainContents] {
        try record(.readDefaults(bundleID: bundleID, domain: domain))
        return try state.withLock { state in
            guard let domains = state.preferences[bundleID] else {
                throw DeviceError.operationFailed("\(bundleID) is not installed on \(device.name).")
            }
            guard let domain else { return domains }
            guard let found = domains.first(where: { $0.domain.name == domain }) else {
                throw UserDefaultsProblem.unknownDomain(name: domain, known: domains.map(\.domain.name))
            }
            return [found]
        }
    }

    func setUserDefault(_ value: DefaultsValue, forKey key: String, in domain: String?, of bundleID: String) async throws {
        try record(.setDefault(value, key: key, domain: domain, bundleID: bundleID))
        try change(bundleID, domain) { entries in
            entries.removeAll { $0.key == key }
            entries.append(DefaultsEntry(key: key, value: value))
        }
    }

    func removeUserDefault(forKey key: String, in domain: String?, of bundleID: String) async throws -> Bool {
        try record(.removeDefault(key: key, domain: domain, bundleID: bundleID))
        var existed = false
        try change(bundleID, domain) { entries in
            existed = entries.contains { $0.key == key }
            entries.removeAll { $0.key == key }
        }
        return existed
    }

    private func change(_ bundleID: String, _ domain: String?, _ edit: (inout [DefaultsEntry]) -> Void) throws {
        try state.withLock { state in
            guard var domains = state.preferences[bundleID] else {
                throw DeviceError.operationFailed("\(bundleID) is not installed on \(device.name).")
            }
            guard let index = domain == nil ? domains.indices.first : domains.firstIndex(where: { $0.domain.name == domain }) else {
                throw UserDefaultsProblem.unknownDomain(name: domain ?? "", known: domains.map(\.domain.name))
            }
            var entries = domains[index].entries
            edit(&entries)
            domains[index] = DefaultsDomainContents(domain: domains[index].domain, entries: entries)
            state.preferences[bundleID] = domains
        }
    }
}

/// The fake backend, with the booted iPhone replaced by an `AppActionsFakeSession`.
final class AppActionsBackend: DeviceBackend {
    let inner: FakeBackend
    let session: AppActionsFakeSession

    init(_ inner: FakeBackend, supporting appActions: AppActionKinds = .all) {
        self.inner = inner
        session = AppActionsFakeSession(
            device: FakeBackend.sampleDevices(backendID: inner.id)[0], supporting: appActions)
    }

    var id: String { inner.id }
    var displayName: String { inner.displayName }
    func devices() async throws -> [DeviceDescriptor] { try await inner.devices() }
    func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { inner.deviceChanges() }
    func openSession(for id: DeviceID) async throws -> any DeviceSession {
        id == session.device.id ? session : try await inner.openSession(for: id)
    }
}
