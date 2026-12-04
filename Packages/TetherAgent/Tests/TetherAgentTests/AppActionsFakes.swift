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
}

/// A booted simulator that supports the app actions, records every call, and fails with a chosen
/// error when told to. It is its own fake rather than a `FakeSession`, which is not an
/// `AppActionsSession`.
final class AppActionsFakeSession: AppActionsSession {
    private struct State {
        var calls: [AppActionCall] = []
        var failure: (any Error)?
        var statusBar: StatusBarOverride?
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
