import CryptoKit
import Foundation
import TetherCore

protocol NetworkRouteBinary {
    static var fileName: String { get }
    static var compilerArguments: [String] { get }
    static var source: String { get }
    /// The source file's extension: "m" unless a binary says otherwise.
    static var sourceExtension: String { get }
    /// A shell script that builds the binary in place of `xcrun <compilerArguments>`, for a
    /// binary that takes more than one step. It gets the source, the output and a scratch folder
    /// as `$1`, `$2` and `$3`.
    static var buildScript: String? { get }
}

extension NetworkRouteBinary {
    static var sourceExtension: String { "m" }
    static var buildScript: String? { nil }

    /// Where built binaries live: `~/Library/Application Support/dev.tether.Tether/NetworkRouting`
    /// for the release; a Debug build has its own.
    /// Not in Caches: if the file vanished while a simulator still pointed at it, apps launched
    /// there could fail to start.
    static var defaultDirectory: URL {
        let support = (try? FileManager.default.url(for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: false))
            ?? FileManager.default.homeDirectoryForCurrentUser.appending(path: "Library/Application Support")
        return directory(for: Tether.identity, support: support)
    }

    static func directory(for identity: TetherIdentity, support: URL) -> URL {
        identity.bundleSupportDirectory(base: support).appending(path: "NetworkRouting", directoryHint: .isDirectory)
    }

    /// The folder name of one version of the binary: a hash of what goes into it, so changing the
    /// source builds a new file and never replaces one a simulator may be loading.
    static func versionName(source: String = Self.source) -> String {
        let digest = SHA256.hash(data: Data((source + compilerArguments.joined(separator: " ") + (buildScript ?? "")).utf8))
        return digest.prefix(8).map { String(format: "%02x", $0) }.joined()
    }

    /// Where the binary for `source` lives in `directory`, built or not.
    static func binaryURL(in directory: URL, source: String = Self.source) -> URL {
        directory.appending(path: versionName(source: source), directoryHint: .isDirectory).appending(path: fileName)
    }

    /// The binary's path, building it first when it is not there. Safe to call from several
    /// tasks and processes: each builds in a folder of its own and moves the result into place.
    static func ensureBuilt(in directory: URL = defaultDirectory, developerDirectory: URL? = nil, source: String = Self.source) async throws -> URL {
        let destination = binaryURL(in: directory, source: source)
        if isUsable(destination) { return destination }

        let fileManager = FileManager.default
        let versionDirectory = destination.deletingLastPathComponent()
        let scratch = versionDirectory.appending(path: ".build-\(UUID().uuidString)", directoryHint: .isDirectory)
        do {
            try fileManager.createDirectory(at: scratch, withIntermediateDirectories: true)
        } catch {
            throw DeviceError.operationFailed("Could not create \(scratch.path) to build \(fileName): \(error.localizedDescription)")
        }
        defer { try? fileManager.removeItem(at: scratch) }

        let sourceURL = scratch.appending(path: "\(fileName).\(sourceExtension)")
        let output = scratch.appending(path: fileName)
        do {
            try Data(source.utf8).write(to: sourceURL)
        } catch {
            throw DeviceError.operationFailed("Could not write the source for \(fileName): \(error.localizedDescription)")
        }
        let environment = developerDirectory.map { ["DEVELOPER_DIR": $0.path] }

        let compile = if let buildScript {
            try await Subprocess.run(
                URL(filePath: "/bin/sh"),
                arguments: ["-c", buildScript, "build", sourceURL.path, output.path, scratch.path],
                environment: environment,
                timeout: .seconds(300)
            )
        } else {
            try await Subprocess.run(
                URL(filePath: "/usr/bin/xcrun"),
                arguments: compilerArguments + [sourceURL.path, "-o", output.path],
                environment: environment,
                timeout: .seconds(120)
            )
        }
        guard compile.succeeded else {
            throw DeviceError.operationFailed("Could not build \(fileName). Check that Xcode and its iOS Simulator SDK are installed. \(compile.failureMessage)")
        }
        let sign = try await Subprocess.run(URL(filePath: "/usr/bin/codesign"), arguments: ["--force", "--sign", "-", output.path], timeout: .seconds(30))
        guard sign.succeeded else {
            throw DeviceError.operationFailed("Could not sign \(fileName): \(sign.failureMessage)")
        }

        do {
            try fileManager.moveItem(at: output, to: destination)
        } catch {
            // Another build finished first: its file is as good as ours.
            if isUsable(destination) { return destination }
            throw DeviceError.operationFailed("Could not save \(fileName) to \(destination.path): \(error.localizedDescription)")
        }
        return destination
    }

    private static func isUsable(_ url: URL) -> Bool {
        let size = (try? FileManager.default.attributesOfItem(atPath: url.path)[.size] as? Int) ?? 0
        return size > 0 && FileManager.default.isExecutableFile(atPath: url.path)
    }
}
