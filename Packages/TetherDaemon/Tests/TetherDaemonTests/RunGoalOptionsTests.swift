import Testing
@testable import TetherDaemonCore

/// `run_goal` in the standalone daemon: offered only with `--run-goal`, and never over the demo's
/// pictures.
@Suite("run_goal in the daemon")
struct RunGoalOptionsTests {
    @Test func runGoalIsOffOnlyUnlessAskedForAndNeverInTheDemo() throws {
        #expect(try !DaemonOptions.parse([], environment: [:]).runGoal)
        #expect(try DaemonOptions.parse(["--run-goal"], environment: [:]).runGoal)
        #expect(try !DaemonOptions.parse(["--run-goal", "--demo"], environment: [:]).runGoal)
        #expect(try !DaemonOptions.parse(["--demo", "--run-goal"], environment: [:]).runGoal)
    }
}
