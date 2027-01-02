import AppKit
import Foundation
import TetherCore

/// What happened when the app tried to connect an agent.
enum AgentConnectionResult: Equatable, Sendable {
    /// The client's settings now point at the helper.
    case connected
    /// The client opened and asks the person to confirm the server there.
    case handedOff
    /// Nothing changed; one sentence on why.
    case failed(String)
}

/// Connects agents to Tether's MCP server for the person: runs a client's CLI, opens its install
/// link or edits its settings file (`AgentSetup.installation(for:executableURL:)`).
/// `LiveAgentConnectionService` in the app, a fake in the demo and under tests, which never touch
/// other tools' settings.
protocol AgentConnectionService: Sendable {
    /// Whether the client is on this Mac, so Connect can work.
    func isAvailable(_ client: AgentSetup.Client) async -> Bool
    /// Points the client at `executableURL`.
    func connect(_ client: AgentSetup.Client, executableURL: URL) async -> AgentConnectionResult
}

// MARK: Processes

/// One process to run, with its arguments as an array (never a shell command line).
struct ProcessRequest: Equatable, Sendable {
    var executable: URL
    var arguments: [String]
    /// Added to the app's own environment.
    var environment: [String: String] = [:]
    var timeout: Duration = .seconds(30)
    /// Local Canvas commands must never pick up a remote URL, selector or secret from the app.
    var inheritEnvironment = true
}

struct ProcessOutcome: Equatable, Sendable {
    var status: Int32
    var standardOutput: String = ""
    var standardError: String = ""
    var timedOut = false

    var succeeded: Bool { status == 0 && !timedOut }
}

/// Runs processes for the live service; tests pass a fake.
typealias ProcessRunner = @Sendable (ProcessRequest) async -> ProcessOutcome

enum ProcessRunning {
    /// Runs the process to the end, or stops it at the timeout. A process that cannot start
    /// reports status -1 with the reason as its standard error.
    @Sendable static func run(_ request: ProcessRequest) async -> ProcessOutcome {
        await withCheckedContinuation { continuation in
            let process = Process()
            process.executableURL = request.executable
            process.arguments = request.arguments
            process.environment = request.inheritEnvironment
                ? ProcessInfo.processInfo.environment.merging(request.environment) { $1 }
                : request.environment
            process.standardInput = FileHandle.nullDevice
            let outputPipe = Pipe()
            let errorPipe = Pipe()
            process.standardOutput = outputPipe
            process.standardError = errorPipe

            // Read both pipes while the process runs, so a chatty process never blocks on a full pipe.
            let group = DispatchGroup()
            let collected = CollectedOutput()
            for (pipe, isError) in [(outputPipe, false), (errorPipe, true)] {
                group.enter()
                DispatchQueue.global().async {
                    let handle = pipe.fileHandleForReading
                    while true {
                        let chunk = handle.availableData
                        if chunk.isEmpty { break }
                        collected.append(chunk, isError: isError)
                    }
                    group.leave()
                }
            }
            process.terminationHandler = { process in
                DispatchQueue.global().async {
                    // A background process the tool left running (a login shell's profile can
                    // start one) may hold the pipes open for good, so wait only a moment for the
                    // rest of the output.
                    _ = group.wait(timeout: .now() + .seconds(1))
                    continuation.resume(returning: ProcessOutcome(
                        status: process.terminationStatus,
                        standardOutput: collected.output,
                        standardError: collected.error,
                        timedOut: collected.timedOut
                    ))
                }
            }
            do {
                try process.run()
            } catch {
                process.terminationHandler = nil
                try? outputPipe.fileHandleForWriting.close()
                try? errorPipe.fileHandleForWriting.close()
                let reason = error.localizedDescription
                group.notify(queue: .global()) {
                    continuation.resume(returning: ProcessOutcome(status: -1, standardError: reason))
                }
                return
            }
            // The parent's copies of the write ends must close, or the reads never see the end.
            try? outputPipe.fileHandleForWriting.close()
            try? errorPipe.fileHandleForWriting.close()
            let components = request.timeout.components
            let seconds = Double(components.seconds) + Double(components.attoseconds) / 1e18
            DispatchQueue.global().asyncAfter(deadline: .now() + seconds) {
                guard process.isRunning else { return }
                collected.markTimedOut()
                process.terminate()
            }
        }
    }

    private final class CollectedOutput: @unchecked Sendable {
        private let lock = NSLock()
        private var values = (output: Data(), error: Data(), timedOut: false)

        var output: String { lock.withLock { String(decoding: values.output, as: UTF8.self) } }
        var error: String { lock.withLock { String(decoding: values.error, as: UTF8.self) } }
        var timedOut: Bool { lock.withLock { values.timedOut } }

        func append(_ data: Data, isError: Bool) {
            lock.withLock { if isError { values.error.append(data) } else { values.output.append(data) } }
        }

        func markTimedOut() { lock.withLock { values.timedOut = true } }
    }
}

// MARK: Finding tools

/// Finds command-line tools the way the person's Terminal would. An app started from the Finder
/// gets a minimal PATH, and an npm-installed `claude` or `codex` also needs `node` on it, so the
/// search uses the login shell's PATH plus the usual install folders, and the tools run with it.
actor ToolSearchPath {
    private let home: URL
    private let shell: String?
    private let run: ProcessRunner
    private var lookup: Task<String, Never>?

    init(home: URL, shell: String? = ProcessInfo.processInfo.environment["SHELL"], run: @escaping ProcessRunner) {
        self.home = home
        self.shell = shell
        self.run = run
    }

    /// The PATH to search and to run tools with. Asks the login shell once, also when several
    /// callers ask at the same time.
    func value() async -> String {
        if let lookup { return await lookup.value }
        let (home, shell, run) = (home, shell, run)
        let task = Task<String, Never> {
            var loginPath: String?
            if let shell, !shell.isEmpty {
                // `printenv` works the same in zsh, bash and fish.
                let outcome = await run(ProcessRequest(
                    executable: URL(filePath: shell),
                    arguments: ["-l", "-c", "printenv PATH"],
                    timeout: .seconds(3)
                ))
                if outcome.succeeded {
                    loginPath = outcome.standardOutput.split(whereSeparator: \.isNewline).last.map(String.init)
                }
            }
            return Self.combined(loginShellPath: loginPath, home: home)
        }
        lookup = task
        return await task.value
    }

    /// The login shell's PATH, then the usual folders it may lack, without repeats.
    static func combined(loginShellPath: String?, home: URL) -> String {
        let homePath = home.path(percentEncoded: false)
        let usual = [
            "\(homePath)/.local/bin",
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "\(homePath)/.npm-global/bin",
            "\(homePath)/.volta/bin",
            "\(homePath)/.bun/bin",
            "/usr/bin",
            "/bin",
            "/usr/sbin",
            "/sbin",
        ]
        var seen = Set<String>()
        var folders: [String] = []
        for folder in (loginShellPath ?? "").split(separator: ":").map(String.init) + usual
        where !folder.isEmpty && seen.insert(folder).inserted {
            folders.append(folder)
        }
        return folders.joined(separator: ":")
    }

    /// The first executable called `tool` in `path`'s folders.
    static func find(_ tool: String, in path: String) -> URL? {
        guard !tool.isEmpty, !tool.contains("/") else { return nil }
        for folder in path.split(separator: ":") {
            let candidate = URL(filePath: String(folder), directoryHint: .isDirectory).appending(path: tool)
            if FileManager.default.isExecutableFile(atPath: candidate.path(percentEncoded: false)) {
                return candidate
            }
        }
        return nil
    }
}

// MARK: Live

/// Connects agents on this Mac. Everything with side effects comes in through `init`, so tests
/// can use a temporary home folder and fakes.
struct LiveAgentConnectionService: AgentConnectionService {
    let home: URL
    let searchPath: @Sendable () async -> String
    let run: ProcessRunner
    /// Opens a link in the app that handles it; false when none does.
    let openURL: @Sendable (URL) async -> Bool
    /// Whether an app handles links with this scheme (`"cursor"`).
    let handlesScheme: @Sendable (String) -> Bool
    /// Whether an app with this bundle identifier is installed.
    let hasApp: @Sendable (String) -> Bool

    static let antigravityBundleIdentifier = "com.google.antigravity"

    init(
        home: URL,
        searchPath: @escaping @Sendable () async -> String,
        run: @escaping ProcessRunner,
        openURL: @escaping @Sendable (URL) async -> Bool,
        handlesScheme: @escaping @Sendable (String) -> Bool,
        hasApp: @escaping @Sendable (String) -> Bool
    ) {
        self.home = home
        self.searchPath = searchPath
        self.run = run
        self.openURL = openURL
        self.handlesScheme = handlesScheme
        self.hasApp = hasApp
    }

    /// The service the shipping app uses.
    static func live() -> LiveAgentConnectionService {
        let home = FileManager.default.homeDirectoryForCurrentUser
        let path = ToolSearchPath(home: home, run: ProcessRunning.run)
        return LiveAgentConnectionService(
            home: home,
            searchPath: { await path.value() },
            run: ProcessRunning.run,
            openURL: { url in
                await MainActor.run {
                    guard NSWorkspace.shared.urlForApplication(toOpen: url) != nil else { return false }
                    return NSWorkspace.shared.open(url)
                }
            },
            handlesScheme: { scheme in
                guard let url = URL(string: "\(scheme)://") else { return false }
                return NSWorkspace.shared.urlForApplication(toOpen: url) != nil
            },
            hasApp: { NSWorkspace.shared.urlForApplication(withBundleIdentifier: $0) != nil }
        )
    }

    func isAvailable(_ client: AgentSetup.Client) async -> Bool {
        switch client {
        case .claudeCode: return ToolSearchPath.find("claude", in: await searchPath()) != nil
        case .codex: return ToolSearchPath.find("codex", in: await searchPath()) != nil
        case .cursor: return handlesScheme("cursor")
        case .vsCode: return handlesScheme("vscode")
        case .antigravity:
            if hasApp(Self.antigravityBundleIdentifier) { return true }
            var isFolder: ObjCBool = false
            let folder = home.appending(path: ".gemini/config", directoryHint: .isDirectory)
            return FileManager.default.fileExists(atPath: folder.path(percentEncoded: false), isDirectory: &isFolder)
                && isFolder.boolValue
        case .manual: return true
        }
    }

    func connect(_ client: AgentSetup.Client, executableURL: URL) async -> AgentConnectionResult {
        switch AgentSetup.installation(for: client, executableURL: executableURL) {
        case .commands(let commands): return await runCommands(commands)
        case .link(let url):
            return await openURL(url)
                ? .handedOff
                : .failed("No app on this Mac opens \(url.scheme ?? "these") links.")
        case .configFile(let relativePath): return mergeConfig(at: home.appending(path: relativePath), executableURL: executableURL)
        case nil: return .failed("\(client.displayName) has no automatic setup; copy its settings instead.")
        }
    }

    private func runCommands(_ commands: [AgentSetup.Command]) async -> AgentConnectionResult {
        let path = await searchPath()
        for command in commands {
            guard let tool = ToolSearchPath.find(command.tool, in: path) else {
                return .failed("Couldn’t find the \(command.tool) command on this Mac.")
            }
            let outcome = await run(ProcessRequest(
                executable: tool,
                arguments: command.arguments,
                environment: ["PATH": path]
            ))
            if outcome.succeeded || command.ignoresFailure { continue }
            return .failed(Self.reason(for: outcome, tool: command.tool))
        }
        return .connected
    }

    /// One sentence from a failed command: the first line of its error output, or its status.
    static func reason(for outcome: ProcessOutcome, tool: String) -> String {
        if outcome.timedOut { return "\(tool) didn’t finish in time." }
        let line = (outcome.standardError + "\n" + outcome.standardOutput)
            .split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .first { !$0.isEmpty }
        guard let line else { return "\(tool) failed with status \(outcome.status)." }
        let short = line.count > 160 ? String(line.prefix(159)) + "…" : line
        return "\(tool): \(short)"
    }

    /// Sets Tether's entry in another tool's JSON settings file: only that entry changes, the
    /// file is replaced atomically and keeps its permissions, and a file that is not a JSON
    /// object is left alone.
    private func mergeConfig(at location: URL, executableURL: URL) -> AgentConnectionResult {
        let manager = FileManager.default
        let shown = Self.abbreviated(location.path(percentEncoded: false), home: home)
        // A settings file kept elsewhere and linked here (a dotfiles folder) stays a link: the
        // write goes to the file it points at.
        let file = location.resolvingSymlinksInPath()
        let path = file.path(percentEncoded: false)
        let existing: Data?
        if manager.fileExists(atPath: path) {
            do {
                existing = try Data(contentsOf: file)
            } catch {
                return .failed("Couldn’t read \(shown).")
            }
        } else {
            existing = nil
        }
        let merged: Data
        do {
            merged = try AgentSetup.mergingServer(into: existing, executableURL: executableURL)
        } catch AgentSetup.ConfigFileError.serversNotAnObject {
            return .failed("“mcpServers” in \(shown) isn’t a JSON object, so Tether left it unchanged.")
        } catch {
            return .failed("\(shown) isn’t a JSON object, so Tether left it unchanged.")
        }
        let permissions = (try? manager.attributesOfItem(atPath: path))?[.posixPermissions]
        do {
            try manager.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
            try merged.write(to: file, options: .atomic)
            if let permissions {
                try manager.setAttributes([.posixPermissions: permissions], ofItemAtPath: path)
            }
        } catch {
            return .failed("Couldn’t write \(shown).")
        }
        return .connected
    }

    private static func abbreviated(_ path: String, home: URL) -> String {
        let homePath = home.path(percentEncoded: false)
        let prefix = homePath.hasSuffix("/") ? homePath : homePath + "/"
        return path.hasPrefix(prefix) ? "~/" + path.dropFirst(prefix.count) : path
    }
}

// MARK: Fake

/// The demo's and the tests' service: fixed availability and results, and a record of what it
/// was asked to connect. Touches nothing on the Mac.
final class FakeAgentConnectionService: AgentConnectionService, @unchecked Sendable {
    private let lock = NSLock()
    private var available: Set<AgentSetup.Client>
    private var results: [AgentSetup.Client: AgentConnectionResult]
    private var connected: [(AgentSetup.Client, URL)] = []
    private let delay: Duration

    init(
        available: Set<AgentSetup.Client> = Set(AgentSetup.Client.allCases),
        results: [AgentSetup.Client: AgentConnectionResult] = [:],
        delay: Duration = .zero
    ) {
        self.available = available
        self.results = results
        self.delay = delay
    }

    /// The demo: everything but VS Code is installed.
    static func demo() -> FakeAgentConnectionService {
        FakeAgentConnectionService(
            available: [.claudeCode, .codex, .cursor, .antigravity, .manual],
            delay: .milliseconds(600)
        )
    }

    var connectCalls: [(client: AgentSetup.Client, executableURL: URL)] {
        lock.withLock { connected.map { (client: $0.0, executableURL: $0.1) } }
    }

    func setAvailable(_ clients: Set<AgentSetup.Client>) { lock.withLock { available = clients } }
    func setResult(_ result: AgentConnectionResult, for client: AgentSetup.Client) { lock.withLock { results[client] = result } }

    func isAvailable(_ client: AgentSetup.Client) async -> Bool {
        lock.withLock { available.contains(client) }
    }

    func connect(_ client: AgentSetup.Client, executableURL: URL) async -> AgentConnectionResult {
        lock.withLock { connected.append((client, executableURL)) }
        if delay > .zero { try? await Task.sleep(for: delay) }
        return lock.withLock { results[client] } ?? Self.defaultResult(for: client)
    }

    private static func defaultResult(for client: AgentSetup.Client) -> AgentConnectionResult {
        switch client {
        case .cursor, .vsCode: .handedOff
        case .manual: .failed("\(client.displayName) has no automatic setup; copy its settings instead.")
        default: .connected
        }
    }
}
