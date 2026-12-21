import Foundation

/// Reads the hinge angle reported by CoreMotion inside one booted iPhone Duo simulator.
public final class FoldableAngleWatcher: Sendable {
    private static let fileName = "TetherDuoAngleWatcher"
    private static let pathVariable = "TETHER_DUO_ANGLE_WATCHER"
    #if DEBUG
    private static let developmentURL = URL(filePath: #filePath)
        .deletingLastPathComponent() // TetherSimulator sources
        .deletingLastPathComponent() // Sources
        .deletingLastPathComponent() // TetherSimulator package
        .appending(path: "DuoAngleWatcher/build/\(fileName)")
    #else
    private static let developmentURL: URL? = nil
    #endif

    /// Locates the helper in the environment, app resources, beside the executable, or in the
    /// source checkout's build folder, in that order.
    public static func binaryURL(
        environment: [String: String] = ProcessInfo.processInfo.environment,
        bundle: Bundle = .main,
        executableURL: URL? = nil
    ) -> URL? {
        binaryURL(environment: environment, bundle: bundle, executableURL: executableURL, developmentURL: developmentURL)
    }

    static func binaryURL(
        environment: [String: String],
        bundle: Bundle,
        executableURL: URL?,
        developmentURL: URL?
    ) -> URL? {
        var candidates: [URL] = []
        if let path = environment[pathVariable], !path.isEmpty { candidates.append(URL(filePath: path)) }
        if let resources = bundle.resourceURL { candidates.append(resources.appending(path: fileName)) }
        if let executable = executableURL ?? bundle.executableURL {
            candidates.append(executable.deletingLastPathComponent().appending(path: fileName))
        }
        if let developmentURL { candidates.append(developmentURL) }
        return candidates.first { candidate in
            var isDirectory: ObjCBool = false
            return FileManager.default.fileExists(atPath: candidate.path, isDirectory: &isDirectory) && !isDirectory.boolValue
        }
    }

    /// Parses one complete line of the helper's decimal output.
    public static func parseAngle(line: String) -> Double? {
        let prefix = "angle "
        guard line.hasPrefix(prefix) else { return nil }
        let value = line.dropFirst(prefix.count)
        guard value.utf8.allSatisfy({ (48...57).contains($0) || $0 == UInt8(ascii: ".") }),
              let angle = Double(value), angle.isFinite, (0...180).contains(angle)
        else { return nil }
        return angle
    }

    struct Child: Sendable {
        let stdout: AsyncStream<Data>
        let closeInput: @Sendable () -> Void
    }

    typealias Runner = @Sendable (URL, [String], [String: String]) throws -> Child

    private let input: Locked<(@Sendable () -> Void)?>
    private let reader: Task<Void, Never>

    /// Starts one watch. Keep the returned watcher alive while readings are needed. The callback
    /// receives complete readings serially and may run on any thread. The watch ends when the
    /// helper exits, including when it reports that hinge readings are unavailable (status 2).
    public static func start(
        udid: String,
        developerDirectory: URL,
        deviceSetPath: String? = nil,
        binaryURL: URL,
        onAngle: @escaping @Sendable (Double) -> Void
    ) throws -> FoldableAngleWatcher {
        try start(udid: udid, developerDirectory: developerDirectory, deviceSetPath: deviceSetPath,
                  binaryURL: binaryURL, runner: runProcess, onAngle: onAngle)
    }

    static func start(
        udid: String,
        developerDirectory: URL,
        deviceSetPath: String?,
        binaryURL: URL,
        runner: Runner,
        onAngle: @escaping @Sendable (Double) -> Void
    ) throws -> FoldableAngleWatcher {
        var arguments = ["simctl"]
        if let deviceSetPath { arguments += ["--set", deviceSetPath] }
        arguments += ["spawn", udid, binaryURL.path]
        let child = try runner(URL(filePath: "/usr/bin/xcrun"), arguments, ["DEVELOPER_DIR": developerDirectory.path])
        return FoldableAngleWatcher(child: child, onAngle: onAngle)
    }

    private init(child: Child, onAngle: @escaping @Sendable (Double) -> Void) {
        let input = Locked<(@Sendable () -> Void)?>(child.closeInput)
        self.input = input
        reader = Task {
            defer { input.withLock { $0.take() }?() }
            var pending = Data()
            for await chunk in child.stdout {
                pending.append(chunk)
                while let newline = pending.firstIndex(of: UInt8(ascii: "\n")) {
                    guard !Task.isCancelled else { return }
                    let line = String(decoding: pending[..<newline], as: UTF8.self)
                    pending.removeSubrange(...newline)
                    if let angle = Self.parseAngle(line: line) { onAngle(angle) }
                }
            }
        }
    }

    /// Cancels angle delivery and closes stdin so the guest can stop its updates and exit.
    public func stop() {
        reader.cancel()
        input.withLock { $0.take() }?()
    }

    deinit { stop() }

    static func runProcess(_ executable: URL, _ arguments: [String], _ environment: [String: String]) throws -> Child {
        let process = Process()
        process.executableURL = executable
        process.arguments = arguments
        process.environment = ProcessInfo.processInfo.environment.merging(environment) { _, new in new }
        let stdin = Pipe()
        let stdout = Pipe()
        process.standardInput = stdin
        process.standardOutput = stdout
        try process.run()

        let (stream, continuation) = AsyncStream<Data>.makeStream()
        // Drain stdout all the way to EOF even if the reader was cancelled during stop().
        stdout.fileHandleForReading.readabilityHandler = { handle in
            let data = handle.availableData
            if data.isEmpty {
                handle.readabilityHandler = nil
                continuation.finish()
            } else {
                continuation.yield(data)
            }
        }
        return Child(stdout: stream, closeInput: { [writer = stdin.fileHandleForWriting] in
            try? writer.close()
        })
    }
}
