import Foundation
import Synchronization
import TetherCore

/// The test runner's Xcode project, which the app carries in its Resources (`DriverProject`,
/// copied there at build time, with `Driver/TetherDriver.xcodeproj` and the one shared source it
/// reaches in `Sources/`) and builds from a copy in a folder it owns:
/// `~/Library/Application Support/dev.tether.Tether/DriverProject` (the release's). xcodebuild writes next to a
/// project, and an app bundle must stay unchanged, so it never builds in place. The copy is made
/// again when the app's version changes.
struct DriverProjectCopy: Sendable {
    /// The `DriverProject` folder in the app.
    let source: URL
    /// The folder Tether copies it to.
    let destination: URL
    /// The app's version and build; a different one replaces the copy.
    let version: String

    /// The project, relative to the folder.
    static let projectName = "Driver/TetherDriver.xcodeproj"
    static let stampName = ".tether-version"

    /// The app's copy, or nil when the bundle carries no project (a test host, the demo).
    static func live(bundle: Bundle = .main) -> DriverProjectCopy? {
        guard let resources = bundle.resourceURL else { return nil }
        let source = resources.appending(path: "DriverProject", directoryHint: .isDirectory)
        guard FileManager.default.fileExists(atPath: source.appending(path: projectName).path) else { return nil }
        let short = bundle.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0"
        let build = bundle.object(forInfoDictionaryKey: "CFBundleVersion") as? String ?? "0"
        return DriverProjectCopy(
            source: source,
            destination: destination(for: Tether.identity),
            // A development build keeps its version while the runner's sources change, so the
            // sources' sizes and dates count too.
            version: "\(short) (\(build)) \(fingerprint(of: source))"
        )
    }

    /// The folder the project is copied to.
    static func destination(for identity: TetherIdentity, support: URL = .applicationSupportDirectory) -> URL {
        identity.bundleSupportDirectory(base: support).appending(path: "DriverProject", directoryHint: .isDirectory)
    }

    /// The number of files, their total size and the newest modification date under `folder`.
    static func fingerprint(of folder: URL) -> String {
        let keys: [URLResourceKey] = [.fileSizeKey, .contentModificationDateKey, .isRegularFileKey]
        var count = 0
        var bytes = 0
        var newest = Date.distantPast
        let files = FileManager.default.enumerator(at: folder, includingPropertiesForKeys: keys)
        while let url = files?.nextObject() as? URL {
            guard let values = try? url.resourceValues(forKeys: Set(keys)), values.isRegularFile == true else { continue }
            count += 1
            bytes += values.fileSize ?? 0
            newest = max(newest, values.contentModificationDate ?? .distantPast)
        }
        return "\(count)-\(bytes)-\(Int(newest.timeIntervalSince1970))"
    }

    /// The copy's `Driver/TetherDriver.xcodeproj`, copying first when it is missing or from
    /// another version of the app.
    func prepare() throws -> URL {
        try Self.lock.withLock { _ in
            let project = destination.appending(path: Self.projectName, directoryHint: .isDirectory)
            if isCurrent { return project }
            let manager = FileManager.default
            let parent = destination.deletingLastPathComponent()
            try manager.createDirectory(at: parent, withIntermediateDirectories: true)
            // Copy beside the old one and swap, so a failed copy leaves no half project.
            let staging = parent.appending(path: ".DriverProject-\(UUID().uuidString)", directoryHint: .isDirectory)
            defer { try? manager.removeItem(at: staging) }
            try manager.copyItem(at: source, to: staging)
            try Data(version.utf8).write(to: staging.appending(path: Self.stampName))
            if manager.fileExists(atPath: destination.path) {
                try manager.removeItem(at: destination)
            }
            try manager.moveItem(at: staging, to: destination)
            return project
        }
    }

    /// Whether the copy exists and was made by this version.
    var isCurrent: Bool {
        let stamp = destination.appending(path: Self.stampName)
        guard
            FileManager.default.fileExists(atPath: destination.appending(path: Self.projectName).path),
            let data = try? Data(contentsOf: stamp)
        else { return false }
        return String(decoding: data, as: UTF8.self) == version
    }

    /// Sessions for two devices may open at once.
    private static let lock = Mutex(())
}
