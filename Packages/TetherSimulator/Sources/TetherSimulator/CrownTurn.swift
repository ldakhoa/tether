/// How one crown turn is cut into the scroll steps the guest receives.
///
/// The guest integrates crown steps over time: a single step barely registers, steps under about
/// 0.5 units are dropped, and steps 8–16 ms apart move furthest (measured on watchOS 10.2; see
/// .reference/watch/README.md). So a turn becomes as many steps as fit `duration` at 16 ms, but
/// none smaller than one unit, spread evenly from the first to the last.
struct CrownTurn: Equatable {
    static let stepInterval: Duration = .milliseconds(16)
    static let minimumStep = 1.0

    let steps: Int
    /// Crown units per step; the sign is the direction.
    let step: Double
    /// Time between one step and the next.
    let interval: Duration

    /// Nil for a turn of nothing.
    init?(amount: Double, duration: Duration) {
        guard amount != 0, amount.isFinite else { return nil }
        let byTime = max(1, Int(max(duration, .zero) / Self.stepInterval))
        let byMagnitude = max(1, Int(abs(amount) / Self.minimumStep))
        steps = min(byTime, byMagnitude)
        step = amount / Double(steps)
        interval = steps > 1 ? duration / (steps - 1) : .zero
    }
}
