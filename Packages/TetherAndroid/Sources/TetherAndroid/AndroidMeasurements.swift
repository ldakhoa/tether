import CoreGraphics
import Foundation
import Synchronization
import TetherCore

/// Measures the ways of getting frames from and input into an emulator, so the choice between
/// them rests on numbers. `tether-android measure` prints these.
public struct AndroidMeasurements: Sendable {
    let session: AndroidSession

    public init(session: AndroidSession) {
        self.session = session
    }

    public struct Rate: Sendable, CustomStringConvertible {
        public var name: String
        public var frames: Int
        public var seconds: Double
        public var megabytesPerSecond: Double?
        public var note: String?

        public var framesPerSecond: Double { seconds > 0 ? Double(frames) / seconds : 0 }

        public var description: String {
            var text = "\(name): \(String(format: "%.1f", framesPerSecond)) frames/s (\(frames) in \(String(format: "%.1f", seconds)) s)"
            if let megabytesPerSecond { text += ", \(String(format: "%.0f", megabytesPerSecond)) MB/s" }
            if let note { text += ", \(note)" }
            return text
        }
    }

    public struct Latency: Sendable, CustomStringConvertible {
        public var name: String
        public var samples: [Double]

        public var description: String {
            guard !samples.isEmpty else { return "\(name): no samples" }
            let sorted = samples.sorted()
            let median = sorted[sorted.count / 2]
            return "\(name): median \(String(format: "%.1f", median * 1000)) ms, min \(String(format: "%.1f", sorted.first! * 1000)) ms, max \(String(format: "%.1f", sorted.last! * 1000)) ms (n=\(samples.count))"
        }
    }

    // MARK: Motion

    /// Keeps the screen moving: drags a finger up and down the middle of the screen, which
    /// scrolls whatever list is showing. Every drawn frame differs.
    public func withMotion<T: Sendable>(_ body: @Sendable () async throws -> T) async throws -> T {
        let size = CGSize(width: session.pixelSize.width / session.scale, height: session.pixelSize.height / session.scale)
        let mover = Task {
            var down = true
            while !Task.isCancelled {
                let top = CGPoint(x: size.width / 2, y: size.height * 0.3)
                let bottom = CGPoint(x: size.width / 2, y: size.height * 0.7)
                try? await session.swipe(from: down ? top : bottom, to: down ? bottom : top, duration: .milliseconds(600))
                down.toggle()
            }
        }
        defer { mover.cancel() }
        try await Task.sleep(for: .milliseconds(300))
        return try await body()
    }

    // MARK: Frames

    /// Frames from the session's gRPC stream over `duration`.
    public func grpcStream(duration: Duration) async throws -> Rate {
        guard let display = session.streamingDisplay else { throw DeviceError.unsupported("gRPC frames") }
        display.resetStatistics()
        try await Task.sleep(for: duration)
        let statistics = display.statistics()
        let bytes = Double(statistics.frames) * session.pixelSize.width * session.pixelSize.height * 4
        return Rate(
            name: "gRPC streamScreenshot RGBA", frames: statistics.frames,
            seconds: statistics.duration.seconds,
            megabytesPerSecond: bytes / statistics.duration.seconds / 1e6,
            note: statistics.meanDelay.map { "mean delay emulator→IOSurface \(String(format: "%.1f", $0.seconds * 1000)) ms" })
    }

    /// Encoded frames from `screenrecord --output-format=h264` over `duration` (counted as
    /// H.264 slice NAL units; decoding would add a few milliseconds per frame).
    public func screenrecord(duration: Duration) async throws -> Rate {
        let counter = NALCounter()
        let start = ContinuousClock.now
        let stream = try await session.adb.open(
            "exec:screenrecord --output-format=h264 --bit-rate 20000000 -",
            onData: { counter.consume($0) }, onClose: { _ in })
        // The encoder needs a moment to start; count from the first frame.
        let firstDeadline = ContinuousClock.now + .seconds(5)
        while counter.frames == 0 && ContinuousClock.now < firstDeadline { try await Task.sleep(for: .milliseconds(20)) }
        let startup = ContinuousClock.now - start
        counter.reset()
        try await Task.sleep(for: duration)
        let (frames, bytes) = (counter.frames, counter.bytes)
        stream.close()
        if frames == 0 {
            // Say why: screenrecord writes its errors to standard error.
            let probe = try? await session.adb.shell("screenrecord --time-limit 1 --output-format=h264 - >/dev/null", timeout: .seconds(10))
            let reason = (probe.map { $0.errorText + $0.output } ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            return Rate(
                name: "adb screenrecord H.264", frames: 0, seconds: duration.seconds,
                note: "no frames; screenrecord says: \(reason.isEmpty ? "nothing" : reason)")
        }
        return Rate(
            name: "adb screenrecord H.264", frames: frames, seconds: duration.seconds,
            megabytesPerSecond: Double(bytes) / duration.seconds / 1e6,
            note: "first frame after \(String(format: "%.0f", startup.seconds * 1000)) ms, 3-minute limit per run")
    }

    /// Back-to-back `screencap` over adb.
    public func screencap(duration: Duration) async throws -> Rate {
        let capture = await session.resolveScreencap()
        let deadline = ContinuousClock.now + duration
        let start = ContinuousClock.now
        var frames = 0
        var bytes = 0
        while ContinuousClock.now < deadline {
            bytes += try await capture.read(over: session.adb, png: false).count
            frames += 1
        }
        let seconds = (ContinuousClock.now - start).seconds
        return Rate(name: "adb screencap raw", frames: frames, seconds: seconds, megabytesPerSecond: Double(bytes) / seconds / 1e6)
    }

    // MARK: Input

    /// How long the call that sends one input event takes to return.
    public func callLatencies(samples: Int = 30) async throws -> [Latency] {
        var results: [Latency] = []
        let point = CGPoint(x: 5, y: session.pixelSize.height / session.scale / 2)
        if let controller = session.controller {
            var times: [Double] = []
            for _ in 0..<samples {
                let start = ContinuousClock.now
                _ = try await controller.sendTouches([EmulatorController.Touch(x: 2, y: Int(point.y * session.scale), identifier: 99, pressure: 1)])
                times.append((ContinuousClock.now - start).seconds)
                _ = try await controller.sendTouches([EmulatorController.Touch(x: 2, y: Int(point.y * session.scale), identifier: 99, pressure: 0)])
            }
            results.append(Latency(name: "gRPC sendTouch call", samples: times))
        }
        if let console = session.console {
            var times: [Double] = []
            for _ in 0..<samples {
                let start = ContinuousClock.now
                _ = try await console.commandAsync("event send EV_SYN:0:0")
                times.append((ContinuousClock.now - start).seconds)
            }
            results.append(Latency(name: "console event send call", samples: times))
        }
        var times: [Double] = []
        for _ in 0..<min(samples, 8) {
            let start = ContinuousClock.now
            try await session.adb.check("input keyevent 0", operation: "measuring")
            times.append((ContinuousClock.now - start).seconds)
        }
        results.append(Latency(name: "adb shell input call", samples: times))
        return results
    }

    /// Time from sending a key that changes the screen (volume up or down: the volume panel
    /// appears or its slider moves) to the next frame arriving here, per input path. The
    /// screen is left still between samples.
    public func inputToFrame(samples: Int = 8) async throws -> [Latency] {
        guard let display = session.streamingDisplay, let controller = session.controller else {
            throw DeviceError.unsupported("measuring without gRPC frames")
        }
        var paths: [(String, @Sendable (Bool) async throws -> Void)] = [
            ("gRPC sendKey → gRPC frame", { up in try await controller.sendKey(named: up ? "AudioVolumeUp" : "AudioVolumeDown") }),
            ("adb input keyevent → gRPC frame", { up in try await session.adb.check("input keyevent \(up ? 24 : 25)", operation: "measuring") }),
        ]
        if let console = session.console {
            paths.append(
                ("console event send → gRPC frame", { up in
                    let key = up ? "KEY_VOLUMEUP" : "KEY_VOLUMEDOWN"
                    _ = try await console.commandAsync("event send EV_KEY:\(key):1 EV_SYN:0:0 EV_KEY:\(key):0 EV_SYN:0:0")
                }))
        }
        var results: [Latency] = []
        for (name, send) in paths {
            var times: [Double] = []
            for index in 0..<samples {
                guard let sample = try await frameDelay(display: display, send: { try await send(index % 2 == 0) }) else { continue }
                times.append(sample)
            }
            results.append(Latency(name: name, samples: times))
        }
        return results
    }

    private func frameDelay(display: AndroidDisplay, send: @Sendable () async throws -> Void) async throws -> Double? {
        // Wait for the screen to settle: no frame for 400 ms.
        let settleDeadline = ContinuousClock.now + .seconds(6)
        while let last = display.lastFrameTime, ContinuousClock.now - last < .milliseconds(400), ContinuousClock.now < settleDeadline {
            try await Task.sleep(for: .milliseconds(50))
        }
        let before = display.lastFrameTime
        let start = ContinuousClock.now
        try await send()
        let deadline = start + .seconds(2)
        while ContinuousClock.now < deadline {
            if let last = display.lastFrameTime, last != before, last > start { return (last - start).seconds }
            try await Task.sleep(for: .milliseconds(1))
        }
        return nil
    }

    /// Time from sending a key to the next H.264 frame from `screenrecord`.
    public func inputToScreenrecordFrame(samples: Int = 6) async throws -> Latency {
        guard let controller = session.controller else { throw DeviceError.unsupported("measuring without gRPC") }
        let counter = NALCounter()
        let stream = try await session.adb.open(
            "exec:screenrecord --output-format=h264 --bit-rate 20000000 -", onData: { counter.consume($0) }, onClose: { _ in })
        defer { stream.close() }
        try await Task.sleep(for: .seconds(1))
        var times: [Double] = []
        for index in 0..<samples {
            // Let the panel animation end and the stream go quiet.
            let settleDeadline = ContinuousClock.now + .seconds(6)
            while let last = counter.lastFrameTime, ContinuousClock.now - last < .milliseconds(400), ContinuousClock.now < settleDeadline {
                try await Task.sleep(for: .milliseconds(50))
            }
            let before = counter.lastFrameTime
            let start = ContinuousClock.now
            try await controller.sendKey(named: index % 2 == 0 ? "AudioVolumeUp" : "AudioVolumeDown")
            let deadline = start + .seconds(2)
            while ContinuousClock.now < deadline {
                if let last = counter.lastFrameTime, last != before, last > start {
                    times.append((last - start).seconds)
                    break
                }
                try await Task.sleep(for: .milliseconds(1))
            }
        }
        return Latency(name: "gRPC sendKey → screenrecord H.264 frame (before decoding)", samples: times)
    }
}

/// Counts H.264 slice NAL units (one per frame from Android's encoder) in an Annex B stream.
final class NALCounter: Sendable {
    private struct State {
        var frames = 0
        var bytes = 0
        var zeros = 0
        var expectHeader = false
        var lastFrameTime: ContinuousClock.Instant?
    }

    private let state = Mutex(State())

    var frames: Int { state.withLock { $0.frames } }
    var bytes: Int { state.withLock { $0.bytes } }
    var lastFrameTime: ContinuousClock.Instant? { state.withLock { $0.lastFrameTime } }

    func reset() {
        state.withLock { state in
            state.frames = 0
            state.bytes = 0
        }
    }

    func consume(_ data: Data) {
        state.withLock { state in
            state.bytes += data.count
            for byte in data {
                if state.expectHeader {
                    state.expectHeader = false
                    let type = byte & 0x1F
                    if type == 1 || type == 5 {
                        state.frames += 1
                        state.lastFrameTime = .now
                    }
                }
                if byte == 0 {
                    state.zeros += 1
                } else {
                    if byte == 1 && state.zeros >= 2 { state.expectHeader = true }
                    state.zeros = 0
                }
            }
        }
    }
}
