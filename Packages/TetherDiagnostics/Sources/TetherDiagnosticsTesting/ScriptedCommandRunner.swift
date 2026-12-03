import Foundation
import Synchronization
public import TetherDiagnostics

/// A `CommandRunner` that answers from a script instead of running anything, and records what it
/// was asked. A command nobody scripted cannot start.
public final class ScriptedCommandRunner: CommandRunner {
    public enum Reply: Sendable {
        case output(String)
        /// Exits with a status other than 0.
        case failure(status: Int32, standardError: String)
        /// The runner stopped the command for taking too long.
        case timedOut
        case cannotStart(String)
        /// Never answers (until the task is cancelled), for a source that must be cut off.
        case hang
    }

    private struct State {
        var exact: [String: @Sendable (Command) -> Reply] = [:]
        var prefixes: [(String, @Sendable (Command) -> Reply)] = []
        var calls: [Command] = []
    }

    private let state = Mutex(State())

    public init() {}

    /// Answers a command written as `Command.display` shows it: `xcrun simctl list runtimes -j`.
    public func on(_ display: String, _ reply: Reply) {
        state.withLock { $0.exact[display] = { _ in reply } }
    }

    /// Answers every command that starts with `prefix`, deciding by the command itself.
    public func on(prefix: String, _ handler: @escaping @Sendable (Command) -> Reply) {
        state.withLock { $0.prefixes.append((prefix, handler)) }
    }

    public func on(prefix: String, _ reply: Reply) {
        on(prefix: prefix) { _ in reply }
    }

    /// Every command asked so far.
    public var calls: [Command] { state.withLock { $0.calls } }

    /// The displays of `calls`.
    public var displays: [String] { calls.map(\.display) }

    public func run(_ command: Command) async -> CommandResult {
        let display = command.display
        let handler = state.withLock { state -> (@Sendable (Command) -> Reply)? in
            state.calls.append(command)
            return state.exact[display] ?? state.prefixes.first { display.hasPrefix($0.0) }?.1
        }
        guard let handler else { return CommandResult(exitStatus: nil, launchError: "no scripted reply for \(display)") }
        switch handler(command) {
        case .output(let text): return CommandResult(standardOutput: text)
        case .failure(let status, let standardError): return CommandResult(exitStatus: status, standardError: standardError)
        case .timedOut: return CommandResult(exitStatus: nil, timedOut: true)
        case .cannotStart(let reason): return CommandResult(exitStatus: nil, launchError: reason)
        case .hang:
            try? await Task.sleep(for: .seconds(3600))
            return CommandResult(exitStatus: nil, timedOut: true)
        }
    }
}
