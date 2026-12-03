// Serves TetherCoreTesting's fake devices to agents through the Rust core, without the app.
//
//   swift run tether-agent-demo --socket /tmp/tether-demo/mcp.sock \
//       --approvals deny,allow-once --handoff done
//
// Point the helper at it with TETHER_MCP_SOCKET=/tmp/tether-demo/mcp.sock. Activity goes to
// stderr. Stops on SIGINT or SIGTERM.

import Foundation
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting

struct Arguments {
    var socket: URL?
    var approvals: [ApprovalDecision] = [.deny]
    var handoff: [HandoffOutcome] = [.done]
    var output: URL?

    static let usage = """
        usage: tether-agent-demo --socket PATH [--approvals LIST] [--handoff LIST] [--output DIR]

          --socket PATH      Unix socket to listen on (at most 103 bytes).
          --approvals LIST   Answers to approval requests, in order; the last repeats.
                             Each is allow-once, allow-for-session, allow-always or deny. Default: deny.
          --handoff LIST     Answers to request_user, in order; the last repeats.
                             Each is done, declined or cancelled. Default: done.
          --output DIR       Folder for screenshots, downloads and recordings. Default: a temporary folder.
        """

    static func parse(_ arguments: [String]) throws -> Arguments {
        var result = Arguments()
        var iterator = arguments.makeIterator()
        func value(_ flag: String) throws -> String {
            guard let value = iterator.next() else { throw UsageError("\(flag) needs a value.") }
            return value
        }
        while let flag = iterator.next() {
            switch flag {
            case "--socket":
                result.socket = URL(filePath: try value(flag))
            case "--approvals":
                result.approvals = try list(try value(flag)) { word in
                    switch word {
                    case "allow-once": .allowOnce
                    case "allow-for-session": .allowForSession
                    case "allow-always": .allowAlways
                    case "deny": .deny
                    default: nil
                    }
                }
            case "--handoff":
                result.handoff = try list(try value(flag)) { HandoffOutcome(rawValue: $0) }
            case "--output":
                result.output = URL(filePath: try value(flag), directoryHint: .isDirectory)
            case "-h", "--help":
                throw UsageError(nil)
            default:
                throw UsageError("Unknown option \(flag).")
            }
        }
        guard result.socket != nil else { throw UsageError("--socket is required.") }
        return result
    }

    private static func list<T>(_ text: String, _ parse: (String) -> T?) throws -> [T] {
        let items = try text.split(separator: ",").map { word in
            guard let item = parse(String(word)) else { throw UsageError("Unknown answer \(word).") }
            return item
        }
        guard !items.isEmpty else { throw UsageError("An answer list cannot be empty.") }
        return items
    }
}

struct UsageError: Error {
    var message: String?
    init(_ message: String?) { self.message = message }
}

func log(_ line: String) {
    FileHandle.standardError.write(Data((line + "\n").utf8))
}

func describe(_ activity: AgentActivity) -> String {
    let outcome =
        switch activity.outcome {
        case .running: "…"
        case .succeeded: "ok"
        case .failed(let message): "failed: \(message)"
        case .denied: "denied"
        }
    return "[\(activity.client.name)] \(activity.tool): \(activity.summary) (\(outcome))"
}

let arguments: Arguments
do {
    arguments = try Arguments.parse(Array(CommandLine.arguments.dropFirst()))
} catch let error as UsageError {
    if let message = error.message { log("error: \(message)") }
    log(Arguments.usage)
    exit(error.message == nil ? 0 : 64)
}

let output =
    arguments.output
    ?? FileManager.default.temporaryDirectory.appending(path: "tether-agent-demo-\(getpid())", directoryHint: .isDirectory)
try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)

let backend = FakeBackend()
let registry = DeviceRegistry(backends: [backend])
let server = TetherAgentServer(
    registry: registry,
    approvals: ScriptedApprovals(arguments.approvals.map(ScriptedApprovals.Answer.decide)),
    handoff: ScriptedHandoff(arguments.handoff.map(ScriptedHandoff.Answer.outcome)),
    recording: FakeRecordingService(folder: output.appending(path: "Recordings")),
    socketURL: arguments.socket!,
    serverVersion: "demo",
    options: .init(
        approvalTimeout: .seconds(30),
        screenshotsFolder: output.appending(path: "Screenshots"),
        downloadsFolder: output.appending(path: "Downloads")
    )
)

Task {
    for await activity in server.activity() { log(describe(activity)) }
}
Task {
    for await status in server.statusUpdates() { log("status: \(status)") }
}

signal(SIGINT, SIG_IGN)
signal(SIGTERM, SIG_IGN)
let signals = [SIGINT, SIGTERM].map { number in
    let source = DispatchSource.makeSignalSource(signal: number, queue: .main)
    source.setEventHandler {
        Task {
            await server.stop()
            log("stopped")
            exit(0)
        }
    }
    source.resume()
    return source
}

do {
    _ = await registry.refresh()
    try await server.start()
    log("listening on \(arguments.socket!.path(percentEncoded: false))")
} catch {
    log("error: \(error.localizedDescription)")
    exit(1)
}

// Run until a signal handler exits.
while true {
    try? await Task.sleep(for: .seconds(3600))
    withExtendedLifetime(signals) {}
}
