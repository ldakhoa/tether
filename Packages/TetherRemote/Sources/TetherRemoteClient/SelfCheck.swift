import Foundation
import Synchronization

/// One step of the app's self-check (the live check that needs no UI test runner). The app builds
/// the steps; `SelfCheckRunner` runs them in order and reports each as one line.
public struct SelfCheckStep: Sendable {
    public let name: String
    /// How long the step may take before it counts as failed. A dead link ends here, not in a hang.
    public let timeout: Duration
    /// How long to wait after the step's line was printed, so whoever watches the other end
    /// (the script looking at the simulator) has time to look before the next step acts.
    public let pauseAfter: Duration
    /// The step. Returns the detail of its `ok` line, or throws; a `SelfCheckFailure`'s reason is
    /// used as it is, any other error is described.
    public let run: @Sendable () async throws -> String
    /// Added to the reason when the step times out, for causes the step can read off the app's
    /// state, such as local network access not being allowed.
    public let timeoutHint: (@Sendable () async -> String?)?

    public init(
        _ name: String,
        timeout: Duration,
        pauseAfter: Duration = .zero,
        timeoutHint: (@Sendable () async -> String?)? = nil,
        run: @escaping @Sendable () async throws -> String
    ) {
        self.name = name
        self.timeout = timeout
        self.pauseAfter = pauseAfter
        self.timeoutHint = timeoutHint
        self.run = run
    }
}

/// A step's own explanation of why it failed.
public struct SelfCheckFailure: Error, LocalizedError, Equatable, Sendable {
    public let reason: String
    public init(_ reason: String) { self.reason = reason }
    public var errorDescription: String? { reason }
}

/// The lines the self-check prints, in the form `Scripts/live-check-ios.sh` greps:
///
///     TETHER-CHECK <step> ok <detail>
///     TETHER-CHECK <step> failed <reason>
///     TETHER-CHECK done passed
///     TETHER-CHECK done failed
public enum SelfCheckLine {
    public static let prefix = "TETHER-CHECK"

    public static func ok(_ step: String, _ detail: String) -> String {
        line(step, "ok", detail)
    }

    public static func failed(_ step: String, _ reason: String) -> String {
        line(step, "failed", reason)
    }

    public static func done(passed: Bool) -> String {
        "\(prefix) done \(passed ? "passed" : "failed")"
    }

    /// One line, whatever the detail holds.
    private static func line(_ step: String, _ outcome: String, _ detail: String) -> String {
        let flat = detail.split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
            .joined(separator: " ")
        return flat.isEmpty ? "\(prefix) \(step) \(outcome)" : "\(prefix) \(step) \(outcome) \(flat)"
    }

    /// The reason to give when the network may be refusing the app, or nil when nothing points
    /// at that. `browserProblem` is what `RemoteBrowser` reported (it says so in words when the
    /// system denied discovery); `error` is how a connection attempt failed.
    public static func networkRefusal(browserProblem: String?, error: String? = nil) -> String? {
        let advice = "Local network access may not be allowed for Tether: on the device open Settings › Privacy & Security › Local Network and turn Tether on, or tap Allow on the prompt at the first launch (a person has to do that; the Mac cannot)."
        if browserProblem != nil { return advice }
        guard let error = error?.lowercased() else { return nil }
        let signs = ["policy", "no route to host", "operation not permitted", "not permitted", "host is down"]
        return signs.contains { error.contains($0) } ? advice : nil
    }
}

/// Runs the steps one after the other, printing one line each. The first failure, including a
/// timeout, stops the run: the steps after it are skipped, and the last line says `failed`.
public struct SelfCheckRunner: Sendable {
    public let steps: [SelfCheckStep]
    private let emit: @Sendable (String) -> Void
    private let pause: @Sendable (Duration) async -> Void

    /// `emit` gets each line (the app prints it and flushes). `pause` is how the runner waits
    /// between steps; tests replace it.
    public init(
        steps: [SelfCheckStep],
        emit: @escaping @Sendable (String) -> Void,
        pause: @escaping @Sendable (Duration) async -> Void = { try? await Task.sleep(for: $0) }
    ) {
        self.steps = steps
        self.emit = emit
        self.pause = pause
    }

    /// True when every step passed.
    public func run() async -> Bool {
        for step in steps {
            switch await Self.race(timeout: step.timeout, step.run) {
            case .finished(let detail):
                emit(SelfCheckLine.ok(step.name, detail))
            case .threw(let error):
                emit(SelfCheckLine.failed(step.name, (error as? SelfCheckFailure)?.reason ?? error.localizedDescription))
                return finish(passed: false)
            case .timedOut:
                var reason = "timed out after \(Self.seconds(step.timeout))"
                if let hint = await step.timeoutHint?() { reason += ". " + hint }
                emit(SelfCheckLine.failed(step.name, reason))
                return finish(passed: false)
            }
            if step.pauseAfter > .zero { await pause(step.pauseAfter) }
        }
        return finish(passed: true)
    }

    private func finish(passed: Bool) -> Bool {
        emit(SelfCheckLine.done(passed: passed))
        return passed
    }

    private static func seconds(_ duration: Duration) -> String {
        let value = Double(duration.components.seconds) + Double(duration.components.attoseconds) / 1e18
        return value >= 10 || value == value.rounded() ? String(format: "%.0f s", value) : String(format: "%.1f s", value)
    }

    // MARK: Deadline

    private enum Outcome: Sendable {
        case finished(String)
        case threw(any Error)
        case timedOut
    }

    /// Runs `operation` against a deadline. A step that ignores cancellation and never returns is
    /// left behind: the result is `timedOut` all the same.
    private static func race(timeout: Duration, _ operation: @escaping @Sendable () async throws -> String) async -> Outcome {
        await withCheckedContinuation { (continuation: CheckedContinuation<Outcome, Never>) in
            let race = Race(continuation)
            let work = Task {
                do { race.finish(.finished(try await operation())) } catch { race.finish(.threw(error)) }
            }
            let timer = Task {
                try? await Task.sleep(for: timeout)
                race.finish(.timedOut)
            }
            race.attach(work, timer)
        }
    }

    /// Resumes the continuation once, for whichever of the work and the timer ends first.
    private final class Race: Sendable {
        private struct State {
            var continuation: CheckedContinuation<Outcome, Never>?
            var tasks: [Task<Void, Never>] = []
            var done = false
        }

        private let state: Mutex<State>

        init(_ continuation: CheckedContinuation<Outcome, Never>) {
            state = Mutex(State(continuation: continuation))
        }

        func attach(_ work: Task<Void, Never>, _ timer: Task<Void, Never>) {
            let stopNow = state.withLock { state -> Bool in
                state.tasks = [work, timer]
                return state.done
            }
            if stopNow { work.cancel(); timer.cancel() }
        }

        func finish(_ outcome: Outcome) {
            let (continuation, tasks) = state.withLock { state -> (CheckedContinuation<Outcome, Never>?, [Task<Void, Never>]) in
                guard !state.done else { return (nil, []) }
                state.done = true
                defer { state.continuation = nil }
                return (state.continuation, state.tasks)
            }
            tasks.forEach { $0.cancel() }
            continuation?.resume(returning: outcome)
        }
    }
}
