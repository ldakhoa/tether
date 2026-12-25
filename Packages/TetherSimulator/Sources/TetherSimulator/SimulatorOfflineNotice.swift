import Foundation
import TetherCore

/// The files through which the Mac tells the offline notice in an app (`OfflineNoticeLibrary`)
/// whether it is offline, in the simulator's own data folder: `<data>/tmp/dev.tether.offline/`.
/// A missing state file means online, so removing it (or the simulator's reboot clearing `tmp`)
/// can never leave the app offline.
struct SimulatorOfflineNotice: Sendable {
    /// What the app last confirmed, and which groups of the notice work in it.
    struct Acknowledgement: Equatable, Sendable {
        var processID: Int32
        var generation: Int
        var offline: Bool
        var parts: Set<OfflineNoticePart>
    }

    static let stateVariable = "TETHER_OFFLINE_STATE"
    static let bundleVariable = "TETHER_OFFLINE_BUNDLE_ID"
    static let checkVariable = "TETHER_OFFLINE_CHECK"

    let folder: URL

    init(dataPath: URL) {
        folder = dataPath.appending(path: "tmp/dev.tether.offline", directoryHint: .isDirectory)
    }

    var stateURL: URL { folder.appending(path: "state") }
    var acknowledgementURL: URL { folder.appending(path: "state.ack") }

    /// The launch environment: `inserted` (what the simulator's launchd already inserts into every
    /// app, such as the network capture library, which a launch variable would otherwise replace)
    /// followed by `libraries`, and the notice's variables.
    static func launchEnvironment(
        inserted: String?, libraries: [URL], state: URL, bundleID: String, check: URL?
    ) -> [String: String] {
        let ours = libraries.map(\.path)
        let existing = (inserted ?? "").split(separator: ":").map(String.init).filter { !$0.isEmpty && !ours.contains($0) }
        var environment = ["DYLD_INSERT_LIBRARIES": (existing + ours).joined(separator: ":")]
        environment[stateVariable] = state.path
        environment[bundleVariable] = bundleID
        if let check { environment[checkVariable] = check.path }
        return environment
    }

    /// The state file's text for a state, its generation and the Tether process that wrote it:
    /// once that process is gone the app is online again, since nobody is left to bring it back.
    static func stateText(offline: Bool, generation: Int, host: Int32 = getpid()) -> String {
        "\(offline ? "offline" : "online") \(generation) \(host)\n"
    }

    /// Reads "<pid> <generation> offline|online <parts>", where `<parts>` is "none" or names
    /// separated by commas; nil for anything else. Names this Mac does not know are left out.
    static func acknowledgement(from text: String) -> Acknowledgement? {
        let words = text.split(whereSeparator: \.isWhitespace)
        guard words.count == 4, let pid = Int32(words[0]), pid > 0, let generation = Int(words[1]), generation >= 0,
              words[2] == "offline" || words[2] == "online" else { return nil }
        let parts = words[3] == "none" ? [] : Set(words[3].split(separator: ",").compactMap { OfflineNoticePart(rawValue: String($0)) })
        return Acknowledgement(processID: pid, generation: generation, offline: words[2] == "offline", parts: parts)
    }

    /// Starts over: no state (online) and no acknowledgement from an earlier app.
    func reset() throws {
        clear()
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
    }

    func write(offline: Bool, generation: Int, host: Int32 = getpid()) throws {
        try Data(Self.stateText(offline: offline, generation: generation, host: host).utf8).write(to: stateURL, options: .atomic)
    }

    func acknowledged() -> Acknowledgement? {
        guard let data = try? Data(contentsOf: acknowledgementURL, options: .uncached), data.count < 128 else { return nil }
        return Self.acknowledgement(from: String(decoding: data, as: UTF8.self))
    }

    /// Removes the state (online) and the acknowledgement.
    func clear() {
        try? FileManager.default.removeItem(at: stateURL)
        try? FileManager.default.removeItem(at: acknowledgementURL)
    }
}

/// Which app on a simulator carries the offline notice, and the last state given to it.
final class OfflineNoticeState: @unchecked Sendable {
    private let lock = NSLock()
    private var app: (bundleID: String, processID: Int32)?
    private var generation = 0

    func launched(bundleID: String, processID: Int32) {
        lock.withLock { app = (bundleID, processID); generation = 0 }
    }

    /// The next generation and the process that must confirm it, or nil when no app carries the
    /// notice.
    func next() -> (generation: Int, processID: Int32)? {
        lock.withLock {
            guard let app else { return nil }
            generation += 1
            return (generation, app.processID)
        }
    }

    var processID: Int32? { lock.withLock { app?.processID } }

    func forget() {
        lock.withLock { app = nil }
    }
}

extension SimulatorSession: OfflineNoticeSimulation {
    var offlineNotice: SimulatorOfflineNotice? {
        guard let path = bridgeDevice.info().dataPath, !path.isEmpty else { return nil }
        return SimulatorOfflineNotice(dataPath: URL(filePath: path, directoryHint: .isDirectory))
    }

    public func launchAppWithOfflineNotice(bundleID: String) async throws {
        try await launchAppWithOfflineNotice(bundleID: bundleID, arguments: [])
    }

    /// The same, with launch arguments for the app (the live test's probe takes its peer).
    func launchAppWithOfflineNotice(bundleID: String, arguments: [String]) async throws {
        try checkOpen()
        guard device.platform == .iOS || device.platform == .iPadOS else {
            throw DeviceError.operationFailed("Only iPhone and iPad simulators can tell an app that it is offline.")
        }
        guard let notice = offlineNotice else { throw DeviceError.operationFailed("Simulator data unavailable.") }
        let developerDirectory = simctl.developerDirectory
        let library = try await OfflineNoticeLibrary.ensureBuilt(in: networkRouteDirectory, developerDirectory: developerDirectory)
        let check = try await OfflineNoticeCheck.ensureBuilt(in: networkRouteDirectory, developerDirectory: developerDirectory)
        // Optional: without it the app is still told through the C functions.
        let swift = try? await OfflineNoticeSwiftLibrary.ensureBuilt(in: networkRouteDirectory, developerDirectory: developerDirectory)
        // A launch variable replaces the simulator's own, so what it inserts is kept.
        let read = try await simctl.run(["spawn", device.id.rawValue, "launchctl", "getenv", "DYLD_INSERT_LIBRARIES"], timeout: .seconds(30))
        let inserted = read.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard read.succeeded else {
            throw DeviceError.operationFailed("The simulator's own app libraries could not be read, so the app was not restarted.")
        }
        try refuseLinks(notice.folder.path)
        offlineNoticeState.forget()
        try notice.reset()
        var options = AppLaunchOptions(arguments: arguments)
        options.environment = SimulatorOfflineNotice.launchEnvironment(
            inserted: inserted.isEmpty ? nil : inserted, libraries: [library] + (swift.map { [$0] } ?? []),
            state: notice.stateURL, bundleID: bundleID, check: check)
        // The library only takes effect in a new process.
        options.terminateRunning = true
        guard let pid = try await launchApp(bundleID: bundleID, options: options) else {
            throw DeviceError.operationFailed("The app did not report its process after launch.")
        }
        offlineNoticeState.launched(bundleID: bundleID, processID: pid)
    }

    public func setOfflineNotice(offline: Bool, timeout: Duration) async -> OfflineNoticeConfirmation? {
        guard let notice = offlineNotice, let (generation, pid) = offlineNoticeState.next() else { return nil }
        do {
            try refuseLinks(notice.folder.path)
            try notice.write(offline: offline, generation: generation)
        } catch { return nil }
        let deadline = ContinuousClock.now + timeout
        while ContinuousClock.now < deadline {
            if let ack = notice.acknowledged(), ack.processID == pid, ack.generation == generation, ack.offline == offline {
                return OfflineNoticeConfirmation(parts: ack.parts)
            }
            do { try await Task.sleep(for: .milliseconds(50)) } catch { return nil }
        }
        return nil
    }

    public func offlineNoticeAppRuns() -> Bool {
        guard let pid = offlineNoticeState.processID else { return false }
        return kill(pid, 0) == 0 || errno == EPERM
    }

    public func clearOfflineNotice() {
        offlineNoticeState.forget()
        offlineNotice?.clear()
    }
}
