import Foundation

struct ResultFile: Codable {
    var label: String
    var runs: [Measurements]
}

enum Summary {
    static func line(_ run: Measurements) -> String {
        let name = run.path + (run.mirror.map { " \($0)/\(run.mirrors ?? $0)" } ?? "")
        var line = String(
            format: "%@ %@ seed %d: missed %.2f (worst place %.1f), skipped %.2f, jitter %.3f/%.3f/%.3f ms, step %.3f/%.3f, latency %.2f/%.2f, cost %.3f/%.3f/%.3f, late %.3f/%.3f, CPU %.1f%% %.0f mW, WS %.1f%%, GPU %.0f%%, load %.1f",
            name.padding(toLength: 13, withPad: " ", startingAt: 0), run.trace, Int(run.seed), run.modelledMisses, run.modelledMissesWorst, run.skipped,
            run.jitter.median, run.jitter.p95, run.jitter.p99, run.stepJitter.median, run.stepJitter.p95, run.latency.median, run.latency.p95,
            run.cost.median, run.cost.p99, run.cost.worst, run.lateness.median, run.lateness.p99,
            run.resources.cpuPercent, run.resources.milliwatts, run.resources.windowServerPercent, run.resources.gpuPercent ?? .nan, run.load
        )
        if let glass = run.glass {
            line += String(format: " | glass: dropped %.2f repeated %.2f, jitter %.2f/%.2f, step %.3f/%.2f, latency %.2f/%.2f",
                           glass.dropped, glass.repeated, glass.jitter.median, glass.jitter.p95, glass.stepJitter.median, glass.stepJitter.p99,
                           glass.latency.median, glass.latency.p95)
        }
        if let answers = run.answerLatency {
            line += String(format: " | first after a pause: %.2f/%.2f", answers.median, answers.p95)
            if let glass = run.glass?.answerLatency { line += String(format: ", on glass %.2f/%.2f", glass.median, glass.p95) }
        }
        if let note = run.note { line += " | " + note }
        return line
    }

    /// What each minute of a long run came to, for seeing whether anything grows.
    static func minutes(of run: Measurements) -> [String] {
        (run.minutes ?? []).enumerated().map { minute, part in
            var line = String(
                format: "  minute %d: footprint %.1f MB, CPU %.1f%%, jitter %.3f/%.3f/%.3f ms, latency %.2f/%.2f, late %.3f/%.3f, missed %.2f, skipped %.2f",
                minute + 1, part.resources.footprintMegabytes, part.resources.cpuPercent, part.jitter.median, part.jitter.p95, part.jitter.p99,
                part.latency.median, part.latency.p95, part.lateness.median, part.lateness.p99, part.modelledMisses, part.skipped
            )
            if let glass = part.glass {
                line += String(format: " | glass: dropped %.2f repeated %.2f, latency %.2f/%.2f", glass.dropped, glass.repeated, glass.latency.median, glass.latency.p95)
            }
            return line
        }
    }

    /// The median run of each path, and in brackets the lowest and highest. Of several mirrors at
    /// once, each is a run.
    static func print(of files: [URL]) throws {
        let all = try files.flatMap { try JSONDecoder().decode(ResultFile.self, from: Data(contentsOf: $0)).runs }
        let runs = all.map { run in
            var run = run
            if let mirrors = run.mirrors { run.path += " ×\(mirrors)" }
            return run
        }
        var order: [String] = []
        for run in runs where !order.contains(run.path) { order.append(run.path) }
        let rows: [(String, (Measurements) -> Double?)] = [
            ("missed per 1,200 at 60 Hz (modelled)", { $0.modelledMisses }),
            ("  at the worst place", { $0.modelledMissesWorst }),
            ("skipped per 1,200", { $0.skipped }),
            ("jitter, median (ms)", { $0.jitter.median }),
            ("jitter, p95", { $0.jitter.p95 }),
            ("jitter, p99", { $0.jitter.p99 }),
            ("jitter, worst", { $0.jitter.worst }),
            ("step jitter, median (ms)", { $0.stepJitter.median }),
            ("step jitter, p99", { $0.stepJitter.p99 }),
            ("arrival to hand-over, mean (ms)", { $0.latency.mean }),
            ("arrival to hand-over, median", { $0.latency.median }),
            ("arrival to hand-over, p95", { $0.latency.p95 }),
            ("arrival to hand-over, p99", { $0.latency.p99 }),
            ("arrival to hand-over, worst", { $0.latency.worst }),
            ("  first after a pause, mean (ms)", { $0.answerLatency?.mean }),
            ("  first after a pause, p95", { $0.answerLatency?.p95 }),
            ("  first after a pause, worst", { $0.answerLatency?.worst }),
            ("hand-over call, median (ms)", { $0.cost.median }),
            ("hand-over call, p99", { $0.cost.p99 }),
            ("hand-over call, worst", { $0.cost.worst }),
            ("on glass: dropped per 1,200", { $0.glass?.dropped }),
            ("on glass: repeated per 1,200", { $0.glass?.repeated }),
            ("on glass: step jitter, median (ms)", { $0.glass?.stepJitter.median }),
            ("on glass: step jitter, p99", { $0.glass?.stepJitter.p99 }),
            ("on glass: arrival to glass, mean (ms)", { $0.glass?.latency.mean }),
            ("on glass: arrival to glass, p95", { $0.glass?.latency.p95 }),
            ("  first after a pause, mean (ms)", { $0.glass?.answerLatency?.mean }),
            ("  first after a pause, p95", { $0.glass?.answerLatency?.p95 }),
            ("own CPU (% of a core)", { $0.resources.cpuPercent }),
            ("own energy (mW)", { $0.resources.milliwatts }),
            ("footprint (MB)", { $0.resources.footprintMegabytes }),
            ("window server CPU (%)", { $0.resources.windowServerPercent }),
            ("GPU, whole Mac (%)", { $0.resources.gpuPercent }),
        ]
        func cell(_ text: String, _ width: Int) -> String { text.count >= width ? text + " " : text.padding(toLength: width, withPad: " ", startingAt: 0) }
        Swift.print(cell("", 40) + order.map { path in cell("\(path) (\(runs.filter { $0.path == path }.count) runs)", 28) }.joined())
        for (title, value) in rows {
            let cells = order.map { path -> String in
                let values = runs.filter { $0.path == path }.compactMap(value).sorted()
                guard let low = values.first, let high = values.last else { return "" }
                return String(format: "%.3f [%.3f, %.3f]", values[values.count / 2], low, high)
            }
            guard cells.contains(where: { !$0.isEmpty }) else { continue }
            Swift.print(cell(title, 40) + cells.map { cell($0, 28) }.joined())
        }
    }
}
