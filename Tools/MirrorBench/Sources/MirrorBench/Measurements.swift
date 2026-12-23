import Darwin
import Foundation
import IOKit

/// Median, 95th and 99th percentile, worst and mean of some values, in milliseconds.
struct Spread: Codable {
    var median = 0.0
    var p95 = 0.0
    var p99 = 0.0
    var worst = 0.0
    var mean = 0.0

    init(seconds values: [Double]) {
        guard !values.isEmpty else { return }
        let sorted = values.sorted()
        func at(_ share: Double) -> Double { sorted[min(sorted.count - 1, Int(Double(sorted.count) * share))] * 1000 }
        median = at(0.5)
        p95 = at(0.95)
        p99 = at(0.99)
        worst = sorted[sorted.count - 1] * 1000
        mean = values.reduce(0, +) / Double(values.count) * 1000
    }
}

/// What one run of one path came to. The README says how each is counted.
struct Measurements: Codable {
    var path: String
    var trace: String
    var seed: UInt64
    /// When in the display's refresh the first frame arrived, as a share of it.
    var phase: Double
    var frames: Int
    var seconds: Double
    /// Frames that were never given to the system because a newer one was due with them.
    var skipped: Double
    /// Per 1,200 frames, over 64 places of a 60 Hz display's refreshes: their mean and the worst.
    var modelledMisses: Double
    var modelledMissesWorst: Double
    /// How far each hand-over is from the device's rhythm, and each step from the device's own.
    var jitter: Spread
    var stepJitter: Spread
    /// From arrival to the hand-over's end: of every frame, and of the first after each pause.
    var latency: Spread
    var answerLatency: Spread?
    /// The hand-over call itself, and how late it came after the time it was due.
    var cost: Spread
    var lateness: Spread
    /// What the display showed, as the window server's use of the pictures tells it, and as a capture does.
    var display: OnDisplay?
    var glass: OnDisplay?
    var resources: Resources
    var load: Double
    /// Which mirror this was, from 1, of how many at once. The resources are those of all together.
    var mirror: Int?
    var mirrors: Int?
    /// The same for each minute, of a run of several.
    var minutes: [Measurements]?

    struct OnDisplay: Codable {
        /// Per 1,200 frames: those of the counted ones that no refresh showed, and refreshes for which one
        /// stayed although the next was drawn long enough before them.
        var dropped: Double
        var repeated: Double
        var jitter: Spread
        var stepJitter: Spread
        /// From arrival to the refresh that showed it: the same two.
        var latency: Spread
        var answerLatency: Spread?
    }

    struct Resources: Codable {
        var cpuPercent: Double
        var milliwatts: Double
        var footprintMegabytes: Double
        var windowServerPercent: Double
        /// Of everything that runs on this Mac.
        var gpuPercent: Double?
    }
}

enum Metrics {
    /// Hand-overs put on the refreshes of an ideal 60 Hz display: of those that fall on the same
    /// refresh only the last is seen.
    static func modelledMisses(_ times: [TimeInterval], interval: TimeInterval = 1.0 / 60) -> (mean: Double, worst: Double) {
        guard !times.isEmpty else { return (0, 0) }
        let phases = 64
        let counts = (0..<phases).map { phase -> Double in
            var last = -Double.infinity
            var misses = 0
            for time in times {
                let refresh = ((time - Double(phase) / Double(phases) * interval) / interval).rounded(.up)
                if refresh == last { misses += 1 }
                last = refresh
            }
            return Double(misses) * 1_200 / Double(times.count)
        }
        return (counts.reduce(0, +) / Double(phases), counts.max() ?? 0)
    }

    /// How far each time is from the straight line through all of them against the source's times:
    /// a steady delay and clocks of different rates are not unevenness.
    static func deviations(_ times: [TimeInterval], from source: [TimeInterval]) -> [Double] {
        let delays = zip(times, source).map { $0 - $1 }
        let count = Double(delays.count)
        guard count > 2 else { return [] }
        let meanSource = source.reduce(0, +) / count
        let meanDelay = delays.reduce(0, +) / count
        var product = 0.0
        var square = 0.0
        for (source, delay) in zip(source, delays) {
            product += (source - meanSource) * (delay - meanDelay)
            square += (source - meanSource) * (source - meanSource)
        }
        let slope = square > 0 ? product / square : 0
        return zip(source, delays).map { abs($1 - meanDelay - slope * ($0 - meanSource)) }
    }

    /// How much each step from one shown frame to the next differs from the device's own.
    static func stepDeviations(_ times: [TimeInterval], from source: [TimeInterval]) -> [Double] {
        zip(times.indices.dropLast(), times.indices.dropFirst()).map { before, after in
            abs((times[after] - times[before]) - (source[after] - source[before]))
        }
    }

    /// - Parameters:
    ///   - display: The frames that the display showed and the first refresh that did, by what is told
    ///     without a capture. Nil when that was not asked for.
    ///   - glass: The same from a capture.
    ///   - times: The frames that count: those that arrived in this part of the trace.
    static func measure(
        path: String, trace: Trace, seed: UInt64, phase: Double, delivered: [TimeInterval], handOvers: [HandOvers.Entry],
        display: [HandOvers.Shown]?, glass: [HandOvers.Shown]?,
        times: Range<TimeInterval>, refresh: TimeInterval, resources: Measurements.Resources
    ) -> Measurements {
        let counted = trace.counted(times)
        let shown = handOvers.filter { counted.contains($0.frame) }
        let source = shown.map { trace.frames[$0.frame].source }
        let ends = shown.map(\.end)
        let misses = modelledMisses(ends)
        let frames = counted.count
        let per1200 = 1_200 / Double(max(frames, 1))
        var result = Measurements(
            path: path, trace: trace.name, seed: seed, phase: phase, frames: frames,
            seconds: counted.isEmpty ? 0 : trace.frames[counted.upperBound - 1].arrival - trace.frames[counted.lowerBound].arrival,
            skipped: Double(frames - Set(shown.map(\.frame)).count) * per1200,
            modelledMisses: misses.mean, modelledMissesWorst: misses.worst,
            jitter: Spread(seconds: deviations(ends, from: source)),
            stepJitter: Spread(seconds: stepDeviations(ends, from: source)),
            latency: Spread(seconds: shown.map { $0.end - delivered[$0.frame] }),
            cost: Spread(seconds: shown.map { $0.end - $0.start }),
            lateness: Spread(seconds: shown.map { $0.start - $0.due }),
            resources: resources, load: 0
        )
        let answers = shown.filter { trace.answersTap($0.frame) }
        if !answers.isEmpty { result.answerLatency = Spread(seconds: answers.map { $0.end - delivered[$0.frame] }) }
        func onDisplay(_ seen: [HandOvers.Shown]) -> Measurements.OnDisplay {
            self.onDisplay(seen, counted: counted, trace: trace, delivered: delivered, refresh: refresh, per1200: per1200)
        }
        result.display = display.map(onDisplay)
        result.glass = glass.map(onDisplay)
        return result
    }

    /// The frames meant by numbers modulo 65,536: each is the last one delivered before that refresh.
    static func numbered(_ numbers: [(number: Int, time: TimeInterval)], delivered: [TimeInterval]) -> [HandOvers.Shown] {
        var seen: [HandOvers.Shown] = []
        for (number, time) in numbers {
            let from = seen.last.map { $0.frame - 40 } ?? 0
            guard let frame = (0...(delivered.count / 65_536)).map({ number + $0 * 65_536 }).first(where: { $0 >= from }),
                  delivered.indices.contains(frame), delivered[frame] < time
            else { continue }
            seen.append((frame, time))
        }
        return seen
    }

    /// How many refreshes too many a frame was on the display for, when the device drew the next one `step`
    /// seconds after it. A step that is not a whole number of refreshes takes one more now and then. How
    /// long a picture stays that stands still says nothing.
    static func overstay(from start: TimeInterval, to end: TimeInterval, step: TimeInterval, refresh: TimeInterval) -> Double {
        guard step <= Trace.pause else { return 0 }
        // The device's clock and the display's differ a little.
        let usual = max(1, (step / refresh - 0.05).rounded(.up))
        return max(0, ((end - start) / refresh).rounded() - usual)
    }

    /// - Parameter seen: What the display showed in the whole run, in order. A picture that froze shows only in
    ///   what was seen before and after it, and in what should have been.
    private static func onDisplay(
        _ seen: [HandOvers.Shown], counted: Range<Int>, trace: Trace, delivered: [TimeInterval], refresh: TimeInterval, per1200: Double
    ) -> Measurements.OnDisplay {
        // One that nothing followed was there for as long as there were frames to count.
        let end = counted.last { !delivered[$0].isNaN }.map { delivered[$0] } ?? 0
        let repeated = seen.indices.filter { counted.contains(seen[$0].frame) }.reduce(0) { sum, index in
            let (frame, time) = seen[index]
            let next = seen.indices.contains(index + 1) ? seen[index + 1].time : max(time, end)
            return sum + overstay(from: time, to: next, step: trace.step(after: frame), refresh: refresh)
        }
        let seen = seen.filter { counted.contains($0.frame) }
        let source = seen.map { trace.frames[$0.frame].source }
        let times = seen.map(\.time)
        var result = Measurements.OnDisplay(
            dropped: Double(counted.count - Set(seen.map(\.frame)).count) * per1200,
            repeated: repeated * per1200,
            jitter: Spread(seconds: deviations(times, from: source)),
            stepJitter: Spread(seconds: stepDeviations(times, from: source)),
            latency: Spread(seconds: seen.map { $0.time - delivered[$0.frame] })
        )
        let answers = seen.filter { trace.answersTap($0.frame) }
        if !answers.isEmpty { result.answerLatency = Spread(seconds: answers.map { $0.time - delivered[$0.frame] }) }
        return result
    }
}

/// What a run uses from the end of its warm-up on.
struct UsageWatch {
    private let windowServer = Usage.windowServerProcess()
    /// One at the end of the warm-up, and one after every minute from then on.
    private let looks: Task<[Usage], Never>
    private let gpu: Task<Double?, Never>

    init(after warmUp: TimeInterval) {
        let windowServer = windowServer
        looks = Task.detached {
            try? await Task.sleep(for: .seconds(warmUp))
            let start = ContinuousClock.now
            var looks = [Usage.now(windowServer: windowServer)]
            while (try? await Task.sleep(until: start + .seconds(60 * looks.count), clock: .continuous)) != nil {
                looks.append(Usage.now(windowServer: windowServer))
            }
            return looks
        }
        gpu = Task.detached {
            try? await Task.sleep(for: .seconds(warmUp))
            var looks: [Double] = []
            while !Task.isCancelled {
                if let busy = Usage.gpuPercent() { looks.append(busy) }
                try? await Task.sleep(for: .milliseconds(500))
            }
            return looks.isEmpty ? nil : looks.reduce(0, +) / Double(looks.count)
        }
    }

    /// What the whole run used, and what each full minute of it did.
    func end() async -> (all: Measurements.Resources, minutes: [Measurements.Resources]) {
        let last = Usage.now(windowServer: windowServer)
        looks.cancel()
        gpu.cancel()
        let looks = await looks.value
        var all = last.resources(since: looks[0])
        all.gpuPercent = await gpu.value
        return (all, zip(looks, looks.dropFirst()).map { $1.resources(since: $0) })
    }
}

/// What a process has used so far.
struct Usage {
    var cpu = 0.0
    var energy = 0.0
    var footprint = 0.0
    var windowServer = 0.0
    var time = ProcessInfo.processInfo.systemUptime

    static func now(windowServer pid: pid_t?) -> Usage {
        var usage = Usage()
        var info = rusage_info_v6()
        let result = withUnsafeMutablePointer(to: &info) { pointer in
            pointer.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) { proc_pid_rusage(getpid(), RUSAGE_INFO_V6, $0) }
        }
        if result == 0 {
            usage.cpu = Double(info.ri_user_time + info.ri_system_time) / ticksPerSecond
            usage.energy = Double(info.ri_energy_nj) / 1_000_000_000
            usage.footprint = Double(info.ri_phys_footprint) / 1_048_576
        }
        if let pid { usage.windowServer = processorTime(of: pid) }
        return usage
    }

    /// `ps` may read the window server's time; other ways need an administrator.
    private static func processorTime(of pid: pid_t) -> Double {
        output("/bin/ps", ["-o", "time=", "-p", String(pid)]).split(separator: ":").reduce(0) { $0 * 60 + (Double($1.trimmingCharacters(in: .whitespacesAndNewlines)) ?? 0) }
    }

    /// How busy the GPU has been over about the last second, as its driver counts it.
    static func gpuPercent() -> Double? {
        let service = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("IOAccelerator"))
        guard service != 0 else { return nil }
        defer { IOObjectRelease(service) }
        let statistics = IORegistryEntryCreateCFProperty(service, "PerformanceStatistics" as CFString, nil, 0)?.takeRetainedValue()
        return ((statistics as? [String: Any])?["Device Utilization %"] as? NSNumber)?.doubleValue
    }

    static func windowServerProcess() -> pid_t? {
        output("/usr/bin/pgrep", ["-x", "WindowServer"]).split(whereSeparator: \.isNewline).first.flatMap { pid_t($0) }
    }

    private static func output(_ path: String, _ arguments: [String]) -> String {
        let process = Process()
        let pipe = Pipe()
        process.executableURL = URL(fileURLWithPath: path)
        process.arguments = arguments
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        guard (try? process.run()) != nil else { return "" }
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        return String(decoding: data, as: UTF8.self)
    }

    func resources(since start: Usage) -> Measurements.Resources {
        let seconds = max(time - start.time, 0.001)
        return Measurements.Resources(
            cpuPercent: (cpu - start.cpu) / seconds * 100, milliwatts: (energy - start.energy) / seconds * 1000,
            footprintMegabytes: footprint, windowServerPercent: (windowServer - start.windowServer) / seconds * 100
        )
    }
}
