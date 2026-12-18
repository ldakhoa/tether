import Foundation
package import TetherCoreFFI

/// The `run_goal` setting: an agent names a goal in words, and Tether drives the device toward it
/// with a small model of that same agent, run through the agent's own command-line program and
/// the subscription it is signed in with. Off by default, and offered only to Claude Code, Codex
/// and Gemini in Antigravity.
public enum RunGoalSetting {
    /// The setting's title in Settings ▸ Agents and on the browser page.
    public static var title: String { runGoalSettingTitle() }
    /// The line under it: what it does and where the screen text goes.
    public static var description: String { runGoalSettingDescription() }
    /// The key `get_tether_settings` and `set_tether_setting` know it by; agents cannot change it.
    public static let key = "run_goal"
}

/// How `run_goal` would run for one agent now.
public struct RunGoalSource: Sendable, Equatable, Identifiable {
    /// `claude_code`, `codex` or `antigravity`.
    public let id: String
    /// "Claude Code", "Codex" or "Antigravity".
    public let title: String
    /// The program found, or nil when it was not.
    public let program: String?
    public let model: String
    public let effort: String?
    /// Why this agent's goals cannot run, for the person. Nil when they can.
    public let problem: String?

    /// A status made up for a demo or a test; the server's own come from ``TetherAgentServer/runGoalSources()``.
    public init(id: String, title: String, program: String?, model: String, effort: String?, problem: String?) {
        self.id = id
        self.title = title
        self.program = program
        self.model = model
        self.effort = effort
        self.problem = problem
    }

    package init(_ source: FfiRunGoalSource) {
        id = source.key
        title = source.title
        program = source.program
        model = source.model
        effort = source.effort
        problem = source.problem
    }
}

extension TetherAgentServer {
    /// Whether `run_goal` is offered now.
    public var runGoalEnabled: Bool { core.runGoalEnabled() }

    /// Turns `run_goal` on or off. Agents see the change at their next `tools/list`; a goal
    /// already running finishes.
    public func setRunGoalEnabled(_ enabled: Bool) {
        core.setRunGoalEnabled(enabled: enabled)
    }

    /// The overrides file in use (`TETHER_RUN_GOAL_CONFIG` first), whether or not it exists.
    public var runGoalConfigURL: URL? {
        core.runGoalConfigPath().map { URL(filePath: $0) }
    }

    /// How each agent's goals would run now. It looks for the programs each time it is called.
    public func runGoalSources() -> [RunGoalSource] {
        core.runGoalSources().map(RunGoalSource.init)
    }
}
