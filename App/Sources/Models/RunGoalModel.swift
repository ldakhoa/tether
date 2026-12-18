import Foundation
import Observation
import TetherAgent

/// What Settings ▸ Agents needs from the agent server for `run_goal`: turning it on and off while
/// the server runs, and how each agent's goals would run now.
protocol RunGoalControl: Sendable {
    func setRunGoalEnabled(_ enabled: Bool)
    /// Looks for each agent's program, so it is called off the main thread.
    func runGoalSources() -> [RunGoalSource]
}

extension TetherAgentServer: RunGoalControl {}

/// The demo's control: the three agents as a Mac with Claude Code and Codex would list them, and
/// a switch that changes nothing, because the demo's devices are pictures.
struct DemoRunGoalControl: RunGoalControl {
    func setRunGoalEnabled(_ enabled: Bool) {}

    func runGoalSources() -> [RunGoalSource] {
        [
            RunGoalSource(
                id: "claude_code", title: "Claude Code", program: "/Users/someone/.local/bin/claude",
                model: "haiku", effort: "medium", problem: nil
            ),
            RunGoalSource(
                id: "codex", title: "Codex", program: "/opt/homebrew/bin/codex",
                model: "small", effort: "medium", problem: nil
            ),
            RunGoalSource(
                id: "antigravity", title: "Antigravity", program: nil, model: "small", effort: nil,
                problem: "\"antigravity\" was not found in /Users/someone/.local/bin, /opt/homebrew/bin or on the PATH; name it in the run_goal overrides file"
            ),
        ]
    }
}

/// Settings ▸ Agents ▸ Goals: the `run_goal` switch, kept in the preferences and applied to the
/// running server, and whether each agent's program is ready.
///
/// The server reads the preference once, when it is made (`Options.runGoal`); a change goes to it
/// through ``RunGoalControl/setRunGoalEnabled(_:)``. An agent sees the change in its next tool
/// list, and the instructions that mention the tool when it next connects. In the demo the switch
/// stays off and is disabled.
@MainActor
@Observable
final class RunGoalModel {
    private(set) var isEnabled: Bool
    /// Nil until the first ``refresh()``.
    private(set) var sources: [RunGoalSource]?
    /// False in the demo: the switch is shown off and cannot be changed.
    let canChange: Bool

    @ObservationIgnored private let control: any RunGoalControl
    @ObservationIgnored private let store: UserDefaults?

    /// - Parameters:
    ///   - control: the running server's switch, or the demo's.
    ///   - store: where the switch is kept; nil in the demo and the test host, which keep nothing.
    ///   - canChange: false in the demo.
    init(control: any RunGoalControl, store: UserDefaults?, canChange: Bool) {
        self.control = control
        self.store = store
        self.canChange = canChange
        isEnabled = canChange && Preferences.runsGoals(in: store)
    }

    func setEnabled(_ enabled: Bool) {
        guard canChange, enabled != isEnabled else { return }
        isEnabled = enabled
        store?.set(enabled, forKey: Preferences.runGoalEnabled)
        control.setRunGoalEnabled(enabled)
    }

    /// Looks for each agent's program again. Called when the pane shows.
    func refresh() async {
        let control = control
        sources = await Task.detached { control.runGoalSources() }.value
    }
}
