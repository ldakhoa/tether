/// Notices a boot, or another step of a device's life, that takes much longer than usual while it
/// is still going on.
public enum BootWatch {
    /// How long a whole boot usually takes at most. A boot may go on after it: each step has its
    /// own, longer limit.
    public static let usual: Duration = .seconds(120)
    /// The same for making a device, or a copy of one.
    public static let usualCreation: Duration = .seconds(60)
    /// The same for cleaning a device after its session, its shutdown included.
    public static let usualCleanup: Duration = .seconds(120)

    /// Runs `boot` and calls `stalled` once if it is not over after `limit`. A boot that ends
    /// earlier, well or not, is never called stalled.
    public static func run<Value>(
        limit: Duration = usual, isolation: isolated (any Actor)? = #isolation,
        stalled: @escaping @Sendable () -> Void, boot: () async throws -> Value
    ) async rethrows -> Value {
        let watch = Task.detached {
            do {
                try await Task.sleep(for: limit)
            } catch {
                return
            }
            stalled()
        }
        defer { watch.cancel() }
        return try await boot()
    }
}
