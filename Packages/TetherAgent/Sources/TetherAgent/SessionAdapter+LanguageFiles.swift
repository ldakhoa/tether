import Foundation
import TetherCore
internal import TetherCoreFFI

// The language and app-files half of `FfiSessionHost`: `TetherCore.LocaleSession`'s language and
// region, and `TetherCore.AppFilesSession`'s look into an app's storage. A session that does not
// adopt a protocol throws the `unsupported` error a missing capability does, and the core words
// it for the kind of device (a real iPhone, an emulator that cannot).
//
// Paths cross as the core wrote them: relative to a container, already free of `..`. The
// session checks them again against the real location.

extension SessionAdapter {
    // MARK: Language and region

    func locale() async throws -> FfiDeviceLocale {
        let session = try localeSession("reading the language and region")
        let locale = try await bridging { try await session.deviceLocale() }
        return FfiDeviceLocale(language: locale.language, region: locale.region)
    }

    func setLocale(locale: FfiDeviceLocale) async throws -> FfiLocaleChange {
        let session = try localeSession("changing the language and region")
        let change = try await bridging {
            try await session.setDeviceLocale(DeviceLocale(language: locale.language, region: locale.region))
        }
        return FfiLocaleChange(restarted: change.restarted, runningAppsFollow: change.runningAppsFollow)
    }

    private func localeSession(_ operation: String) throws -> any LocaleSession {
        guard let session = session as? any LocaleSession else { throw FfiDeviceError.Unsupported(operation: operation) }
        return session
    }

    // MARK: App files

    func listAppFiles(bundleId: String, group: String?, path: String) async throws -> [FfiAppFileEntry] {
        let files = try filesSession("listing an app's files")
        return try await bridging { try await files.listAppFiles(of: bundleId, group: group, path: path) }.map(FfiAppFileEntry.init)
    }

    func appFileInfo(bundleId: String, group: String?, path: String) async throws -> FfiAppFileEntry? {
        let files = try filesSession("looking at an app's files")
        return try await bridging { try await files.appFileInfo(of: bundleId, group: group, path: path) }.map(FfiAppFileEntry.init)
    }

    func pullAppFile(bundleId: String, group: String?, path: String, destination: String, limit: UInt64?) async throws -> UInt64 {
        let files = try filesSession("reading an app's files")
        return try await bridging {
            try await files.pullAppFile(of: bundleId, group: group, path: path, to: URL(filePath: destination), limit: limit)
        }
    }

    func pushAppFile(bundleId: String, group: String?, path: String, source: String) async throws {
        let files = try filesSession("writing an app's files")
        try await bridging { try await files.pushAppFile(of: bundleId, group: group, path: path, from: URL(filePath: source)) }
    }

    private func filesSession(_ operation: String) throws -> any AppFilesSession {
        guard let session = session as? any AppFilesSession else { throw FfiDeviceError.Unsupported(operation: operation) }
        return session
    }
}

extension FfiAppFileEntry {
    init(_ entry: AppFileEntry) {
        self.init(name: entry.name, kind: entry.kind.rawValue, size: entry.size, modified: entry.modified)
    }
}
