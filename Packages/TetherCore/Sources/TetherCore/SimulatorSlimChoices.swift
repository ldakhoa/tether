import Foundation

/// How the person chose each simulator to start, with Restart as Slim (or Full) Simulator in the
/// Mac app or the browser page: slim (true) or full. A simulator not in it starts as the host's
/// own setting says. The simulator backend reads it at every boot, so the choice holds whoever
/// starts the simulator next, and the Info tab says so.
public final class SimulatorSlimChoices: @unchecked Sendable {
    /// The preferences key. The Mac app kept its choices under it before the backend did.
    public static let key = "SimulatorSlimChoices"

    /// The process's own preferences: the app's, or the standalone host's.
    public static let standard = SimulatorSlimChoices(store: .standard)

    // UserDefaults is thread-safe; the lock keeps two changes from losing one another.
    private let store: UserDefaults?
    private let lock = NSLock()

    /// `store` nil keeps nothing, for a demo or a test.
    public init(store: UserDefaults?) {
        self.store = store
    }

    /// The person's choice for the simulator, or nil when they made none.
    public func choice(for id: DeviceID) -> Bool? {
        (store?.dictionary(forKey: Self.key) as? [String: Bool])?[id.rawValue]
    }

    /// Every choice made, by simulator.
    public var all: [DeviceID: Bool] {
        let stored = store?.dictionary(forKey: Self.key) as? [String: Bool] ?? [:]
        return Dictionary(uniqueKeysWithValues: stored.map { (DeviceID(rawValue: $0.key), $0.value) })
    }

    /// Keeps `slim` as the simulator's choice; nil forgets it.
    public func set(_ slim: Bool?, for id: DeviceID) {
        guard let store else { return }
        lock.lock()
        defer { lock.unlock() }
        var choices = store.dictionary(forKey: Self.key) as? [String: Bool] ?? [:]
        choices[id.rawValue] = slim
        store.set(choices, forKey: Self.key)
    }
}
