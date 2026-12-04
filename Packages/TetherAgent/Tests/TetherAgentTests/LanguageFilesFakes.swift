import Foundation
import Synchronization
import TetherCore
import TetherCoreTesting

/// What a `LanguageFilesFakeSession` was asked to do, in order.
enum LanguageFilesCall: Hashable, Sendable {
    case readLocale
    case setLocale(DeviceLocale)
    case list(bundleID: String, group: String?, path: String)
    case info(bundleID: String, group: String?, path: String)
    case pull(bundleID: String, group: String?, path: String, limit: UInt64?)
    case push(bundleID: String, group: String?, path: String)
}

/// A booted simulator that can change its language and look into app containers. Its containers
/// are real folders on this Mac, handled by `LocalAppContainer`, so a write really replaces a
/// file and the test can read the result back.
final class LanguageFilesFakeSession: LocaleSession, AppFilesSession {
    private struct State {
        var calls: [LanguageFilesCall] = []
        var locale = DeviceLocale(language: "en", region: "VN")
        var change = LocaleChange(restarted: ["the home screen"], runningAppsFollow: false)
        var failure: (any Error)?
    }

    let device: DeviceDescriptor
    var capabilities: DeviceCapabilities { [] }
    private let state = Mutex(State())
    private let containers: [String: LocalAppContainer]

    /// `containers` maps `"<bundle id>"` (data) and `"<bundle id>#<group id>"` (app group) to folders.
    init(device: DeviceDescriptor, containers: [String: URL]) {
        self.device = device
        self.containers = containers.mapValues { LocalAppContainer(root: $0) }
    }

    var calls: [LanguageFilesCall] { state.withLock { $0.calls } }
    var locale: DeviceLocale { state.withLock { $0.locale } }

    func set(change: LocaleChange) { state.withLock { $0.change = change } }
    func fail(with error: (any Error)?) { state.withLock { $0.failure = error } }

    private func record(_ call: LanguageFilesCall) throws {
        try state.withLock {
            $0.calls.append(call)
            if let failure = $0.failure { throw failure }
        }
    }

    private func container(_ bundleID: String, _ group: String?) throws -> LocalAppContainer {
        let key = group.map { "\(bundleID)#\($0)" } ?? bundleID
        guard let container = containers[key] else {
            throw DeviceError.operationFailed(
                group == nil
                    ? "\(bundleID) is not installed on \(device.name)." : "\(bundleID) has no app group \(group ?? "") on \(device.name).")
        }
        return container
    }

    // MARK: Language

    func deviceLocale() async throws -> DeviceLocale {
        try record(.readLocale)
        return locale
    }

    func setDeviceLocale(_ locale: DeviceLocale) async throws -> LocaleChange {
        try record(.setLocale(locale))
        return state.withLock {
            $0.locale = locale
            return $0.change
        }
    }

    // MARK: Files

    func listAppFiles(of bundleID: String, group: String?, path: String) async throws -> [AppFileEntry] {
        try record(.list(bundleID: bundleID, group: group, path: path))
        return try container(bundleID, group).list(path: path)
    }

    func appFileInfo(of bundleID: String, group: String?, path: String) async throws -> AppFileEntry? {
        try record(.info(bundleID: bundleID, group: group, path: path))
        return try container(bundleID, group).info(path: path)
    }

    func pullAppFile(of bundleID: String, group: String?, path: String, to destination: URL, limit: UInt64?) async throws -> UInt64 {
        try record(.pull(bundleID: bundleID, group: group, path: path, limit: limit))
        return try container(bundleID, group).pull(path: path, to: destination, limit: limit)
    }

    func pushAppFile(of bundleID: String, group: String?, path: String, from source: URL) async throws {
        try record(.push(bundleID: bundleID, group: group, path: path))
        try container(bundleID, group).push(path: path, from: source)
    }
}

/// The fake backend, with the booted iPhone replaced by a `LanguageFilesFakeSession`.
final class LanguageFilesBackend: DeviceBackend {
    let inner: FakeBackend
    let session: LanguageFilesFakeSession

    init(_ inner: FakeBackend, containers: [String: URL]) {
        self.inner = inner
        session = LanguageFilesFakeSession(device: FakeBackend.sampleDevices(backendID: inner.id)[0], containers: containers)
    }

    var id: String { inner.id }
    var displayName: String { inner.displayName }
    func devices() async throws -> [DeviceDescriptor] { try await inner.devices() }
    func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { inner.deviceChanges() }
    func openSession(for id: DeviceID) async throws -> any DeviceSession {
        id == session.device.id ? session : try await inner.openSession(for: id)
    }
}
