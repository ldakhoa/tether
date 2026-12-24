import Synchronization

/// Lets one piece of typing at a time onto a device's lock screen, in the order they were asked
/// for: the mirror's keypad, a browser, an agent and Automation all type into the same passcode
/// field, and mixed digits make a wrong passcode.
final class LockScreenTurn: Sendable {
    private let last = Mutex<Task<Void, Never>?>(nil)

    /// Runs `body` after everything asked for before it. Cancelling the call reaches `body`, which
    /// does not start when its turn comes later.
    func run<Value: Sendable>(_ body: @escaping @Sendable () async throws -> Value) async throws -> Value {
        let task = last.withLock { last in
            let task = Task { [previous = last] in
                await previous?.value
                try Task.checkCancellation()
                return try await body()
            }
            last = Task { _ = await task.result }
            return task
        }
        return try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() }
    }
}
