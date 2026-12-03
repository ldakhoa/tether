import Darwin
import Foundation
import TetherDiagnostics
import TetherDiagnosticsTesting

/// A synthetic person: a home folder that exists, a user name, a full name and a Mac's names.
struct SyntheticPerson {
    let root: URL
    let home: URL
    let identity: HostIdentity

    static let userName = "pexample"
    static let fullName = "Pat Example"
    static let computerName = "Pat’s Test Mac"
    static let localHostName = "Pats-Test-Mac"
    static let hostName = "Pats-Test-Mac.local"

    init() throws {
        root = FileManager.default.temporaryDirectory.appending(path: "tether-diagnostics-test-\(UUID().uuidString)", directoryHint: .isDirectory)
        home = root.appending(path: "Users/\(Self.userName)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: home, withIntermediateDirectories: true)
        identity = HostIdentity(
            homePath: home.filePath, userName: Self.userName, fullName: Self.fullName,
            computerName: Self.computerName, localHostName: Self.localHostName, hostName: Self.hostName)
    }

    func remove() { try? FileManager.default.removeItem(at: root) }

    func folder(_ relative: String) throws -> URL {
        let url = home.appending(path: relative, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    @discardableResult
    func file(_ relative: String, _ text: String, modified: Date? = nil) throws -> URL {
        let url = home.appending(path: relative)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try text.write(to: url, atomically: true, encoding: .utf8)
        if let modified { try FileManager.default.setAttributes([.modificationDate: modified], ofItemAtPath: url.filePath) }
        return url
    }

    /// A configuration for this person that runs nothing for real.
    func configuration(runner: some CommandRunner, now: Date = Date(timeIntervalSince1970: 1_764_800_000)) -> DiagnosticsConfiguration {
        var configuration = DiagnosticsConfiguration(
            identity: identity, environment: [:], runner: runner, logStore: FakeLogStore(.success([])), now: { now })
        configuration.logStore = FakeLogStore(.success([]))
        return configuration
    }
}

struct FakeLogStore: LogStoreReader {
    var result: Result<[String], any Error>
    init(_ result: Result<[String], any Error>) { self.result = result }

    func lines(since: Date, subsystemPrefix: String, processNames: [String]) async throws -> [String] {
        try result.get()
    }
}

struct SomeError: Error, LocalizedError {
    var message: String
    var errorDescription: String? { message }
}

/// Runs a tool to completion and returns its status and standard output.
func runTool(_ path: String, _ arguments: [String]) throws -> (status: Int32, output: String) {
    let process = Process()
    process.executableURL = URL(filePath: path)
    process.arguments = arguments
    let pipe = Pipe()
    process.standardOutput = pipe
    process.standardError = pipe
    try process.run()
    let data = pipe.fileHandleForReading.readDataToEndOfFile()
    process.waitUntilExit()
    return (process.terminationStatus, String(decoding: data, as: UTF8.self))
}

func text(_ file: DiagnosticFile?) -> String { file.map { String(decoding: $0.data, as: UTF8.self) } ?? "" }

extension DiagnosticsReport {
    func section(_ id: String) -> DiagnosticSection? { sections.first { $0.id == id } }
    func file(_ path: String) -> DiagnosticFile? { (overview + sections.flatMap(\.files)).first { $0.path == path } }
}

/// Runs one source and returns its output.
func collect(_ source: some DiagnosticSource, _ configuration: DiagnosticsConfiguration, timeout: Duration = .seconds(5)) async throws -> SourceOutput {
    try await source.collect(SourceContext(configuration: configuration, timeout: timeout))
}

func joined(_ output: SourceOutput) -> String { output.files.map(\.text).joined(separator: "\n") }

extension URL {
    /// The path without a trailing slash, as a home folder is written.
    var filePath: String {
        let path = path(percentEncoded: false)
        return path.count > 1 && path.hasSuffix("/") ? String(path.dropLast()) : path
    }
}
