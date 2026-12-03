import Foundation
import Synchronization

/// Runs `operation` and returns its value, or nil when it has not finished by `timeout` (or the
/// caller is cancelled). The operation is cancelled, but a one that ignores cancellation is
/// left behind instead of waited for, so the caller is never held up by it.
func withTimeout<Value: Sendable>(
    _ timeout: Duration, _ operation: @escaping @Sendable () async -> Value
) async -> Value? {
    let race = Race<Value>()
    return await withTaskCancellationHandler {
        await withCheckedContinuation { (continuation: CheckedContinuation<Value?, Never>) in
            race.start(continuation)
            let work = Task {
                let value = await operation()
                race.finish(value)
            }
            let timer = Task {
                try? await Task.sleep(for: timeout)
                race.finish(nil)
            }
            race.register([work, timer])
        }
    } onCancel: {
        race.finish(nil)
    }
}

private final class Race<Value: Sendable>: Sendable {
    private struct State {
        var continuation: CheckedContinuation<Value?, Never>?
        var finished = false
        var result: Value?
        var tasks: [Task<Void, Never>] = []
    }
    private let state = Mutex(State())

    func start(_ continuation: CheckedContinuation<Value?, Never>) {
        let resumeNow = state.withLock { state -> Bool in
            if state.finished { return true }
            state.continuation = continuation
            return false
        }
        if resumeNow { continuation.resume(returning: state.withLock { $0.result }) }
    }

    func register(_ tasks: [Task<Void, Never>]) {
        let cancelNow = state.withLock { state -> Bool in
            if state.finished { return true }
            state.tasks = tasks
            return false
        }
        if cancelNow { tasks.forEach { $0.cancel() } }
    }

    func finish(_ value: Value?) {
        let (continuation, tasks) = state.withLock { state -> (CheckedContinuation<Value?, Never>?, [Task<Void, Never>]) in
            if state.finished { return (nil, []) }
            state.finished = true
            state.result = value
            defer {
                state.continuation = nil
                state.tasks = []
            }
            return (state.continuation, state.tasks)
        }
        tasks.forEach { $0.cancel() }
        continuation?.resume(returning: value)
    }
}
