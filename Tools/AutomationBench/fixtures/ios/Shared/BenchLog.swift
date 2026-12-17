import Foundation

/// The fixture's own record of what happened, one JSON object per line in
/// `Documents/bench.events`. The runner reads it as the ground truth for what an automation
/// server really did, independent of anything the server reports.
///
/// Events: `launch`, `tap` (a control's action fired, with how many times that control has fired),
/// `state` (what a control or the screen shows after the action) and `screen` (which screen is
/// visible). Every event carries a sequence number and the monotonic clock in nanoseconds.
enum BenchLog {
    private static let lock = NSLock()
    private static var sequence = 0
    private static var counts: [String: Int] = [:]
    private static let url = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
        .appendingPathComponent("bench.events")

    private static func write(_ fields: [String: Any]) {
        lock.lock()
        defer { lock.unlock() }
        sequence += 1
        var line = fields
        line["seq"] = sequence
        line["t"] = DispatchTime.now().uptimeNanoseconds
        guard var data = try? JSONSerialization.data(withJSONObject: line, options: [.sortedKeys]) else { return }
        data.append(10)
        if !FileManager.default.fileExists(atPath: url.path) {
            FileManager.default.createFile(atPath: url.path, contents: nil)
        }
        if let file = try? FileHandle(forWritingTo: url) {
            defer { try? file.close() }
            _ = try? file.seekToEnd()
            try? file.write(contentsOf: data)
        }
    }

    static func launch() {
        write(["event": "launch"])
    }

    /// Records that a control's action fired and returns how many times it has now fired.
    @discardableResult
    static func tap(_ control: String) -> Int {
        lock.lock()
        counts[control, default: 0] += 1
        let n = counts[control] ?? 1
        lock.unlock()
        write(["event": "tap", "control": control, "n": n])
        return n
    }

    static func state(_ control: String, _ fields: [String: Any] = [:]) {
        write(fields.merging(["event": "state", "control": control]) { a, _ in a })
    }

    static func screen(_ name: String) {
        write(["event": "screen", "name": name])
    }
}

/// The strings and sizes every fixture shows, so the same workload verifies each of them.
enum Bench {
    static let rowCount = 200
    static let names = ["Alpha", "Bravo", "Charlie", "Delta", "Echo"]
    static let delayedUpdate = 0.45

    static func now(_ n: Int) -> String { "Now \(n)" }
    static func later(_ n: Int) -> String { "Later \(n)" }
    static func flag(_ on: Bool) -> String { on ? "Flag on" : "Flag off" }
    static func moved(_ n: Int) -> String { "Moved \(n)" }
    static func row(_ i: Int) -> String { "Row \(i)" }
    static func pickedRow(_ i: Int) -> String { "Picked row \(i)" }
    static func edited(_ k: Int) -> String { "Edited \(k)" }
    static func picked(_ name: String) -> String { "Picked \(name)" }
    static func note(_ text: String) -> String { "Note: \(text)" }
    static func typed(_ text: String) -> String { "Typed: \(text)" }
}
