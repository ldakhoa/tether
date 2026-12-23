import AppKit
import QuartzCore
import TetherCore
import TetherPresentation

/// A window that stays where it is put, also with its top edge under the menu bar.
private final class FreeWindow: NSWindow {
    override func constrainFrameRect(_ frameRect: NSRect, to screen: NSScreen?) -> NSRect { frameRect }
}

/// How evenly, how soon and at what cost the frames of a mirror reach the display, for each way of
/// getting them there. See the README next to this package.
@main
@MainActor
enum MirrorBench {
    struct Options {
        var paths = ["main", "arrival", "paced"]
        var profile = "uneven"
        var recording: URL?
        var framesPerSecond = 60.0
        var seconds = 20.0
        var warmUp = 3.0
        var rounds = 1
        var mirrors = 1
        var firstSeed: UInt64 = 1
        var phase: Double?
        var usesBuiltInDisplay = false
        var origin = CGPoint(x: 300, y: 300)
        var size = CGSize(width: 440, height: 956)
        var pixels = CGSize(width: 1320, height: 2868)
        var watchesDisplay = false
        var readsGlass = false
        var isTouched = false
        var saysWhenDrawn = true
        var mainThreadLoad = MainThreadLoad.Kind.none
        var output: URL?
        var label = ""
    }

    static func main() async {
        do {
            if CommandLine.arguments.contains("--help") {
                print(help)
                return
            }
            if CommandLine.arguments.dropFirst().first == "summarize" {
                try Summary.print(of: CommandLine.arguments.dropFirst(2).map { URL(fileURLWithPath: $0) })
                return
            }
            try await run(parse(Array(CommandLine.arguments.dropFirst())))
        } catch {
            FileHandle.standardError.write(Data("mirror-bench: \(error)\n".utf8))
            exit(1)
        }
    }

    static var help: String {
        func list(_ items: [(name: String, summary: String)]) -> String {
            items.map { "    " + $0.name.padding(toLength: 14, withPad: " ", startingAt: 0) + $0.summary }.joined(separator: "\n")
        }
        return """
        usage: MirrorBench [options]
               MirrorBench summarize <result.json>...

          --paths a,b       what to measure, one after the other with the same frames (main,arrival,paced)
        \(list(Paths.all))
          --profile name    how frames arrive (uneven)
        \(list(Trace.profiles))
          --recording file  frame times recorded from a device instead: "source time,arrival time" a line
          --fps n           frames a second (60)
          --seconds n       measured part of a run (20)
          --warmup n        seconds before it (3)
          --rounds n        how often to go through the paths, with a new seed each time (1)
          --mirrors n       show so many devices next to each other, each with frames of its own (1)
          --seed n          the first round's seed (1)
          --phase n         when in the display's refresh frames arrive, 0 to 1 (evenly over the rounds)
          --display         find out which refresh first showed each frame, without a capture
          --glass           read it from a capture of the display too, as a check
          --touched         tell the presenter all the time that someone touches the device
          --unstamped       do not say when the frames were drawn, as a simulator cannot
          --main-load kind  keep the main thread busy: none, commits, stalls (none)
          --built-in        use the Mac's own display instead of the main one
          --at x,y          where the window goes on it, in points from the bottom left (300,300)
          --out file        write every run's measurements, and each frame's times next to it
          --label text      a name for these results
        """
    }

    private static func parse(_ arguments: [String]) throws -> Options {
        var options = Options()
        var rest = arguments[...]
        func value(_ name: String) throws -> String {
            guard let value = rest.popFirst() else { throw Failure("\(name) needs a value.") }
            return value
        }
        func number(_ name: String) throws -> Double {
            let text = try value(name)
            guard let number = Double(text) else { throw Failure("\(name) needs a number, not “\(text)”.") }
            return number
        }
        func pair(_ name: String) throws -> (Double, Double) {
            let numbers = try value(name).split(separator: ",").compactMap { Double($0) }
            guard numbers.count == 2 else { throw Failure("\(name) needs two numbers.") }
            return (numbers[0], numbers[1])
        }
        while let argument = rest.popFirst() {
            switch argument {
            case "--paths": options.paths = try value(argument).split(separator: ",").map(String.init)
            case "--profile": options.profile = try value(argument)
            case "--recording": options.recording = try URL(fileURLWithPath: value(argument))
            case "--fps": options.framesPerSecond = try number(argument)
            case "--seconds": options.seconds = try number(argument)
            case "--warmup": options.warmUp = try number(argument)
            case "--rounds": options.rounds = try Int(number(argument))
            case "--mirrors": options.mirrors = try max(1, Int(number(argument)))
            case "--seed": options.firstSeed = try UInt64(number(argument))
            case "--phase": options.phase = try number(argument)
            case "--display": options.watchesDisplay = true
            case "--glass": options.readsGlass = true
            case "--touched": options.isTouched = true
            case "--unstamped": options.saysWhenDrawn = false
            case "--built-in": options.usesBuiltInDisplay = true
            case "--at":
                let (x, y) = try pair(argument)
                options.origin = CGPoint(x: x, y: y)
            case "--main-load":
                let name = try value(argument)
                guard let kind = MainThreadLoad.Kind(rawValue: name) else { throw Failure("There is no load “\(name)”.") }
                options.mainThreadLoad = kind
            case "--out": options.output = try URL(fileURLWithPath: value(argument))
            case "--label": options.label = try value(argument)
            default: throw Failure("Unknown option “\(argument)”. --help lists them.")
            }
        }
        return options
    }

    private static func run(_ options: Options) async throws {
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        app.finishLaunching()
        guard let screen = NSScreen.screens.first(where: { $0.isBuiltIn == options.usesBuiltInDisplay }) else {
            throw Failure(options.usesBuiltInDisplay ? "This Mac has no built-in display." : "There is no external display; use --built-in.")
        }
        let activity = ProcessInfo.processInfo.beginActivity(options: [.userInitiated, .latencyCritical], reason: "Timing frames")
        defer { ProcessInfo.processInfo.endActivity(activity) }
        let pictures = (0..<options.mirrors).map { _ in
            NumberedPictures(width: Int(options.pixels.width), height: Int(options.pixels.height))
        }
        var results: [Measurements] = []
        for round in 0..<options.rounds {
            let seed = options.firstSeed + UInt64(round)
            // Where in the display's refresh frames arrive decides much of what is seen of them, and
            // takes minutes to change by itself. So the rounds go through all of it, and every path
            // of a round gets the same.
            let phase = options.phase ?? (Double(round) + 0.5) / Double(options.rounds)
            let traces = try (0..<UInt64(options.mirrors)).map { mirror in
                try options.recording.map(Trace.init(recording:)) ?? Trace(
                    profile: options.profile, framesPerSecond: options.framesPerSecond, seconds: options.warmUp + options.seconds,
                    seed: seed + 1_000 * mirror
                )
            }
            guard traces.allSatisfy({ !$0.counted(options.warmUp..<TimeInterval.infinity).isEmpty }) else {
                throw Failure("The frames end before the measured part begins. Shorten the warm-up with --warmup.")
            }
            for path in options.paths {
                let measured = try await measure(
                    path, traces: traces, seed: seed, phase: phase, pictures: pictures, screen: screen, options: options
                )
                results += measured
                for result in measured {
                    print(Summary.line(result))
                    for line in Summary.minutes(of: result) { print(line) }
                }
                if let output = options.output {
                    let encoder = JSONEncoder()
                    encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
                    try encoder.encode(ResultFile(label: options.label, runs: results)).write(to: output)
                }
            }
        }
    }

    /// Plays each trace to a mirror of its own, all at once, and measures every one of them.
    private static func measure(
        _ name: String, traces: [Trace], seed: UInt64, phase: Double, pictures: [NumberedPictures], screen: NSScreen, options: Options
    ) async throws -> [Measurements] {
        // Behind all other windows and deaf to the mouse: whoever uses this Mac is not disturbed.
        let origin = CGPoint(x: screen.frame.minX + options.origin.x, y: screen.frame.minY + options.origin.y)
        let places = traces.indices.map { CGRect(origin: CGPoint(x: CGFloat($0) * (options.size.width + 20), y: 0), size: options.size) }
        let size = CGSize(width: places[places.count - 1].maxX, height: options.size.height)
        let window = FreeWindow(contentRect: CGRect(origin: origin, size: size), styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.ignoresMouseEvents = true
        window.hasShadow = false
        window.collectionBehavior = [.stationary, .ignoresCycle]
        let view = NSView(frame: CGRect(origin: .zero, size: size))
        view.wantsLayer = true
        window.contentView = view
        window.orderBack(nil)
        defer { window.close() }
        let hosts = places.map { place in
            let host = CALayer()
            host.frame = place
            host.contentsScale = screen.backingScaleFactor
            view.layer?.addSublayer(host)
            return host
        }

        let glass = options.readsGlass ? Glass(places: places.map { $0.minX..<$0.maxX }, frames: traces[0].frames.count) : nil
        try await glass?.start(window: window, screen: screen)
        let handOvers = traces.map { HandOvers(frames: $0.frames.count) }
        let paths = try zip(hosts, handOvers).map { try Paths.make(name, in: $0, screen: screen, handOvers: $1) }
        let load = MainThreadLoad(options.mainThreadLoad, in: view)
        let touches = options.isTouched ? Task { @MainActor in
            while !Task.isCancelled {
                for path in paths { path.touched() }
                try? await Task.sleep(for: .milliseconds(100))
            }
        } : nil
        defer { touches?.cancel() }
        try await Task.sleep(for: .milliseconds(500))

        let watch = options.watchesDisplay && paths.allSatisfy(\.showsSurfaces) ? DisplayWatch(frames: traces.map(\.frames.count)) : nil
        let refreshes = RefreshLog(of: screen)
        let soon = HostClock.now + 0.1
        let feeds = traces.indices.map { mirror -> Feed in
            // Devices do not draw in step with each other.
            let start = screen.time(after: soon, phase: phase + Double(mirror) / Double(traces.count)) - Trace.travel
            return Feed(trace: traces[mirror], pictures: pictures[mirror], start: start, saysWhenDrawn: options.saysWhenDrawn) {
                watch?.add($0, frame: $1, mirror: mirror)
            }
        }
        let usage = UsageWatch(after: options.warmUp)
        await withTaskGroup(of: Void.self) { group in
            for (feed, path) in zip(feeds, paths) {
                let deliver = path.deliver
                group.addTask { await feed.play(to: deliver) }
            }
        }
        let resources = await usage.end()
        try await Task.sleep(for: .milliseconds(200))
        for path in paths { path.stop() }
        refreshes.stop()
        watch?.stop()
        load.stop()
        await glass?.stop()
        if let error = glass?.error { throw Failure("The capture stopped: \(error)") }

        var averages = [0.0, 0, 0]
        getloadavg(&averages, 3)
        return try traces.indices.map { mirror in
            let trace = traces[mirror]
            let delivered = feeds[mirror].delivered
            var shown = watch?.shown(handOvers[mirror].all, mirror: mirror, refreshes: refreshes.all)
            if let shown, shown.isEmpty {
                throw Failure("The window server did not draw this tool's window: others cover it. Find a free place for it with --at.")
            }
            // A path whose surfaces cannot be watched is told what was shown, or nobody knows.
            if options.watchesDisplay, watch == nil, !handOvers[mirror].shown.isEmpty { shown = handOvers[mirror].shown }
            let handOvers = handOvers[mirror].all
            let seen = glass.map { Metrics.numbered($0.seen[mirror], delivered: delivered) }
            func measured(_ times: Range<TimeInterval>, _ resources: Measurements.Resources) -> Measurements {
                Metrics.measure(
                    path: name, trace: trace, seed: seed, phase: phase, delivered: delivered, handOvers: handOvers, display: shown,
                    glass: seen, times: times, refresh: screen.minimumRefreshInterval, resources: resources
                )
            }
            var measurements = measured(options.warmUp..<TimeInterval.infinity, resources.all)
            measurements.load = averages[0]
            if resources.minutes.count > 1 {
                measurements.minutes = resources.minutes.enumerated().map { minute, resources in
                    let start = options.warmUp + 60 * Double(minute)
                    return measured(start..<start + 60, resources)
                }
            }
            if traces.count > 1 { (measurements.mirror, measurements.mirrors) = (mirror + 1, traces.count) }
            if let output = options.output {
                let run = "\(name)-\(seed)" + (traces.count > 1 ? "-\(mirror + 1)" : "")
                try frameTimes(trace: trace, delivered: delivered, handOvers: handOvers, display: shown, glass: seen)
                    .write(to: output.deletingPathExtension().appendingPathExtension("\(run).csv"), atomically: true, encoding: .utf8)
            }
            return measurements
        }
    }

    /// One line for each frame, for looking at a run in detail.
    static func frameTimes(
        trace: Trace, delivered: [TimeInterval], handOvers: [HandOvers.Entry], display: [HandOvers.Shown]?, glass: [HandOvers.Shown]?
    ) -> String {
        let shown = Dictionary(handOvers.map { ($0.frame, $0) }) { first, _ in first }
        let displayed = Dictionary((display ?? []).map { ($0.frame, $0.time) }) { first, _ in first }
        let seen = Dictionary((glass ?? []).map { ($0.frame, $0.time) }) { first, _ in first }
        func text(_ time: TimeInterval?) -> String { time.map { String(format: "%.6f", $0) } ?? "" }
        var lines = ["frame,source,arrival,due,start,end,display,glass"]
        for (number, frame) in trace.frames.enumerated() {
            let entry = shown[number]
            lines.append([String(number), text(frame.source), text(delivered[number]), text(entry?.due), text(entry?.start), text(entry?.end),
                          text(displayed[number]), text(seen[number])].joined(separator: ","))
        }
        return lines.joined(separator: "\n") + "\n"
    }
}

extension NSScreen {
    var isBuiltIn: Bool {
        (deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? CGDirectDisplayID).map { CGDisplayIsBuiltin($0) != 0 } ?? false
    }

    /// The first time after `time` that is this share of a refresh after one.
    func time(after time: TimeInterval, phase: Double) -> TimeInterval {
        let interval = minimumRefreshInterval
        let ahead = (lastDisplayUpdateTimestamp + phase * interval - time).truncatingRemainder(dividingBy: interval)
        return time + (ahead < 0 ? ahead + interval : ahead)
    }
}

/// Work on the main thread of the kind an app does while a mirror runs in it.
@MainActor
final class MainThreadLoad {
    enum Kind: String {
        case none
        /// A long list that changes with every refresh.
        case commits
        /// 30 ms without a break every 200 ms, with a change to the layer around the picture pending.
        case stalls
    }

    private var timer: Timer?

    init(_ kind: Kind, in view: NSView) {
        switch kind {
        case .none:
            break
        case .commits:
            nonisolated(unsafe) let rows = (0..<400).map { row -> CATextLayer in
                let layer = CATextLayer()
                layer.fontSize = 9
                layer.frame = CGRect(x: 4, y: CGFloat(row * 11 % 900), width: 120, height: 11)
                layer.zPosition = -1
                view.layer?.insertSublayer(layer, at: 0)
                return layer
            }
            nonisolated(unsafe) var turn = 0
            timer = Timer.scheduledTimer(withTimeInterval: 1.0 / 60, repeats: true) { _ in
                turn += 1
                CATransaction.begin()
                CATransaction.setDisableActions(true)
                for (row, layer) in rows.enumerated() { layer.string = "Row \(row) at \(turn)" }
                CATransaction.commit()
            }
        case .stalls:
            nonisolated(unsafe) let layer = view.layer
            timer = Timer.scheduledTimer(withTimeInterval: 0.2, repeats: true) { _ in
                layer?.opacity = Float.random(in: 0.999...1)
                let end = HostClock.now + 0.03
                while HostClock.now < end {}
            }
        }
        timer?.tolerance = 0
    }

    func stop() { timer?.invalidate() }
}
