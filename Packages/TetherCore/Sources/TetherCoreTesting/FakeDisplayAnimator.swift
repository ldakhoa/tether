import CoreGraphics
import Darwin
import Dispatch
import Foundation
import IOSurface
import Synchronization
import TetherCore

/// What an animated `FakeDisplay` has done since `startAnimating`.
public struct FakeDisplayAnimationStatistics: Sendable, Equatable {
    /// Frames published, the first one (drawn when the animation starts) included.
    public var frames = 0
    /// Timer ticks that were not served on their own: the timer was late and merged two or more
    /// into one, so the picture skipped that many frames. Zero while the source holds its rate.
    public var missedTicks = 0
    /// The longest time drawing one frame took, in microseconds.
    public var slowestDrawMicros = 0
    /// The longest a frame was held back on purpose before it was published (see `jitterMilliseconds`
    /// in `startAnimating`), in microseconds.
    public var longestDelayMicros = 0
    /// Frames held back in bursts (see `burstFrames` in `startAnimating`).
    public var burstFrames = 0
}

extension FakeDisplay {
    /// Pixels the bar moves right every frame (and wraps at the right edge).
    public static let animationBarStep = 8
    /// Pixels the rows scroll up every frame (and wrap after `animationRowPeriod` points).
    public static let animationScrollStep = 6
    /// Points between the starts of two rows of the scrolling pattern.
    public static let animationRowPeriod = 70
    /// The bar's width in points.
    public static let animationBarWidth = 24
    /// The bar's colour, as a BGRA pixel that nothing else on the animated picture uses.
    public static let animationBarPixel: UInt32 = 0xFFFF_9F0A

    /// Whether the picture is moving (see `startAnimating`).
    public var isAnimating: Bool { animator.withLock { $0 != nil } }

    /// Makes the picture move at `framesPerSecond`, publishing every frame as a real display
    /// does: an orange bar advances `animationBarStep` pixels a frame across the screen and
    /// rows scroll up `animationScrollStep` pixels a frame, so each frame differs from the last
    /// by the same amount whatever the rate. Frame `n` (counting from 0 at this call) has the bar
    /// at `n * animationBarStep` pixels from the left, wrapped at the display's width, and the
    /// rows scrolled `n * animationScrollStep` pixels, wrapped at their period.
    ///
    /// A display that shows pictures (see `show(_:)`) keeps its picture still under the bar: the
    /// picture of an app does not scroll on its own, and the bar alone tells the frames apart.
    ///
    /// Drawing is a copy of a prepared picture and a few filled spans, not a CoreGraphics
    /// redraw, and a frame goes into a surface that nobody has a picture in, so a consumer that
    /// keeps one is never drawn over by another. A strict timer paces them, anchored at the start
    /// so that it does not drift.
    /// `render(touch:)` then only moves the touch indicator. Calling this again restarts the
    /// animation at the new rate.
    ///
    /// `jitterMilliseconds` makes delivery uneven, as a real device's is: each frame is drawn on
    /// time and then published up to that many milliseconds late, by an amount drawn from a
    /// generator seeded with `seed`, so a run can be repeated. The picture still advances one step
    /// a frame. The delay is kept below the frame interval, so frames stay in order and none is
    /// skipped.
    ///
    /// `burstFrames` withholds that many consecutive frames once in every `burstEveryFrames` (at a
    /// place in each such stretch drawn from the same generator) and delivers them together, right
    /// before the frame after them, as a Wi-Fi link does when it stalls for a moment. At most 4.
    ///
    /// With `stampsFrames`, each frame carries the time it was drawn at as its `sourceTime`, as the
    /// video of a real device does. Without it the display cannot tell, as a simulator's cannot.
    /// With `grain`, the picture is fine noise at a new place every frame instead of rows: it takes
    /// all the bits an encoder is given, so a stream of it fills its target bitrate.
    public func startAnimating(
        framesPerSecond: Double = 60, jitterMilliseconds: Double = 0, seed: UInt64 = 1, stampsFrames: Bool = false,
        burstFrames: Int = 0, burstEveryFrames: Int = 30, grain: Bool = false
    ) {
        let rate = min(max(framesPerSecond.isFinite ? framesPerSecond : 60, 1), 1000)
        let jitter = min(max(jitterMilliseconds.isFinite ? jitterMilliseconds : 0, 0), 0.8 * 1000 / rate)
        let animator = FakeDisplayAnimator(
            width: Int(info.pixelSize.width), height: Int(info.pixelSize.height), scale: info.scale,
            framesPerSecond: rate, jitterMicroseconds: Int(jitter * 1000), seed: seed,
            burstFrames: burstFrames, burstEveryFrames: burstEveryFrames, grain: grain, still: pictureImage()
        ) { [weak self] surface, drawnAt in
            guard let self else { return }
            let next = sequence.withLock { value -> UInt64 in
                value += 1
                return value
            }
            broadcaster.send(DisplayFrame(surface: surface, sequence: next, sourceTime: stampsFrames ? drawnAt : nil, info: info))
        }
        let previous = self.animator.withLock { current -> FakeDisplayAnimator? in
            defer { current = animator }
            return current
        }
        previous?.stop()
        animator.start()
    }

    /// Stops the animation; the last frame stays the latest.
    public func stopAnimating() {
        animator.withLock { current -> FakeDisplayAnimator? in
            defer { current = nil }
            return current
        }?.stop()
    }

    /// What the animation has done so far; nil when the display is not animating.
    public var animationStatistics: FakeDisplayAnimationStatistics? {
        animator.withLock { $0 }?.statistics
    }
}

/// Draws and publishes the frames of an animated `FakeDisplay` (see `startAnimating`).
final class FakeDisplayAnimator: @unchecked Sendable {
    private static let ringSize = 6

    private let width: Int
    private let height: Int
    private let scale: Double
    private let intervalNanoseconds: Int
    private let jitterMicroseconds: Int
    private let burstFrames: Int
    private let burstEveryFrames: Int
    private let grain: Bool
    /// Rows of noise beyond a picture's height: how many places a grain picture can start at.
    private static let grainRows = 1024
    private let patternExtraRows: Int
    private var grainPlaces = SplitMix64(seed: 11)
    /// The frame number the current stretch's burst starts at.
    private var burstStart = -1
    /// Frames withheld by the current burst, oldest first.
    private var withheld: [(hold: SurfaceHold, drawnAt: TimeInterval, drawnUptime: UInt64)] = []
    private var random: SplitMix64
    /// Takes a frame and when it was due, on `HostClock`.
    private let publish: @Sendable (IOSurface, TimeInterval) -> Void
    private let queue = DispatchQueue(label: "dev.tether.fake-display-animation", qos: .userInteractive)
    private var timer: DispatchSourceTimer?
    // The animation queue tallies the raw tick counts from the timer.
    private var timerTicks = 0
    private var deliveries = 0
    /// When frame 0 was drawn: frame times are counted from it.
    private var startedAt: TimeInterval = 0
    // Only the animation queue reads or replaces this frame.
    private var pendingFrame: (hold: SurfaceHold, drawnAt: TimeInterval)?
    private let ring: [IOSurface]
    /// The one of the ring that was drawn into last.
    private var lastInRing = -1
    /// The prepared picture: the rows pattern, `height + period` rows tall, with the surfaces' row stride.
    private let pattern: UnsafeMutableRawPointer
    private let stride: Int
    private let periodRows: Int
    private let barWidth: Int
    private let bandRows: Int
    /// Whether the rows scroll and the band shows: not over a still picture of an app.
    private let scrolls: Bool
    private var frameNumber = 0
    private let touch = Mutex<CGPoint?>(nil)
    private let counts = Mutex(FakeDisplayAnimationStatistics())

    init(
        width: Int, height: Int, scale: Double, framesPerSecond: Double, jitterMicroseconds: Int = 0, seed: UInt64 = 1,
        burstFrames: Int = 0, burstEveryFrames: Int = 30, grain: Bool = false,
        still: CGImage? = nil, publish: @escaping @Sendable (IOSurface, TimeInterval) -> Void
    ) {
        self.width = width
        self.height = height
        self.scale = scale
        self.intervalNanoseconds = max(Int((1e9 / framesPerSecond).rounded()), 1)
        self.jitterMicroseconds = max(jitterMicroseconds, 0)
        // A burst and the frame being drawn fit in the ring, so that they need no surfaces of their own.
        self.burstFrames = min(max(burstFrames, 0), Self.ringSize - 2)
        self.burstEveryFrames = max(burstEveryFrames, self.burstFrames + 2)
        self.random = SplitMix64(seed: seed)
        self.publish = publish
        self.ring = (0..<Self.ringSize).map { _ in FakeDisplay.makeSurface(width: width, height: height) }
        self.stride = ring[0].bytesPerRow
        self.periodRows = max(Int((Double(FakeDisplay.animationRowPeriod) * scale).rounded()), 4)
        self.barWidth = max(Int((Double(FakeDisplay.animationBarWidth) * scale).rounded()), 1)
        self.bandRows = min(Int((54 * scale).rounded()), height)
        self.scrolls = still == nil
        self.grain = grain
        self.patternExtraRows = grain ? Self.grainRows : periodRows
        let rows = height + patternExtraRows
        pattern = UnsafeMutableRawPointer.allocate(byteCount: stride * rows, alignment: 16384)
        pattern.initializeMemory(as: UInt8.self, repeating: 0, count: stride * rows)
        if grain {
            drawGrain(rows: rows)
        } else if let still {
            drawStill(still)
        } else {
            drawPattern(rows: rows)
        }
    }

    deinit {
        timer?.cancel()
        pattern.deallocate()
    }

    /// Draws frame 0 now, then one frame every interval.
    func start() {
        queue.sync {
            startedAt = HostClock.now
            drawNextFrame()
        }
        let timer = DispatchSource.makeTimerSource(flags: .strict, queue: queue)
        // A repeating timer's fire times are `start + n * interval`, with no leeway.
        // A late handler can still receive several elapsed ticks in one delivery.
        timer.schedule(deadline: .now() + .nanoseconds(intervalNanoseconds), repeating: .nanoseconds(intervalNanoseconds), leeway: .nanoseconds(0))
        timer.setEventHandler { [weak self, weak timer] in
            guard let self, let timer else { return }
            let ticks = Int(timer.data)
            deliver(ticks)
        }
        self.timer = timer
        timer.resume()
    }

    /// Runs frame 0 and supplied tick deliveries in one queue turn, without starting a timer.
    /// Returns the frames already published in that turn, before delayed callbacks can run.
    func start(tickCounts: [Int]) -> Int {
        queue.sync {
            drawNextFrame()
            for ticks in tickCounts { deliver(ticks) }
            return statistics.frames
        }
    }

    private func deliver(_ ticks: Int) {
        deliveries += 1
        timerTicks += ticks
        handleTicks(ticks)
    }

    private func handleTicks(_ ticks: Int) {
        if ticks > 1 { counts.withLock { $0.missedTicks += ticks - 1 } }
        drawNextFrame()
    }

    func stop() {
        timer?.cancel()
        timer = nil
    }

    func setTouch(_ point: CGPoint?) {
        touch.withLock { $0 = point }
    }

    var statistics: FakeDisplayAnimationStatistics { counts.withLock { $0 } }

    /// Captures the timer and publication counts at the same point on the queue.
    var timerAccounting: (ticks: Int, deliveries: Int, statistics: FakeDisplayAnimationStatistics, pendingFrames: Int) {
        queue.sync { (timerTicks, deliveries, statistics, pendingFrame == nil ? 0 : 1) }
    }

    private func publishPendingFrame() {
        guard let frame = pendingFrame else { return }
        pendingFrame = nil
        publish(frame.hold.surface, frame.drawnAt)
        counts.withLock { $0.frames += 1 }
    }

    /// A surface that nobody has a picture in. When every one of the ring is in use it is one of its own, which
    /// goes with its picture.
    private func freeSurface() -> IOSurface {
        for step in 1...ring.count {
            let index = (lastInRing + step) % ring.count
            guard !ring[index].isInUse else { continue }
            lastInRing = index
            return ring[index]
        }
        return FakeDisplay.makeSurface(width: width, height: height)
    }

    private func drawNextFrame() {
        // If a delayed callback woke late, publish its frame before drawing the next one.
        publishPendingFrame()
        let started = DispatchTime.now().uptimeNanoseconds
        let number = frameNumber
        frameNumber += 1
        let surface = freeSurface()
        let hold = SurfaceHold(surface)
        surface.lock(options: [], seed: nil)
        let base = surface.baseAddress

        // The rows: a window onto the prepared pattern, scrolled.
        let scroll =
            grain ? Int(grainPlaces.next() % UInt64(Self.grainRows))
            : scrolls ? (number * FakeDisplay.animationScrollStep) % periodRows : 0
        memcpy(base, pattern + scroll * stride, height * stride)

        // The light band at the top, which makes an upside-down picture obvious.
        if scrolls, !grain {
            var band: UInt32 = 0xFFF2_F2F2
            for row in 0..<bandRows { memset_pattern4(base + row * stride, &band, width * 4) }
        }

        // The bar, wrapping at the right edge.
        var bar = FakeDisplay.animationBarPixel
        let left = (number * FakeDisplay.animationBarStep) % width
        let spans = [(left, min(left + barWidth, width)), (0, max(left + barWidth - width, 0))]
        for row in 0..<height {
            let line = base + row * stride
            for (from, to) in spans where to > from { memset_pattern4(line + from * 4, &bar, (to - from) * 4) }
        }

        // The touch indicator, a disc where the last touch is.
        if let point = touch.withLock({ $0 }) {
            var pixel: UInt32 = 0xFFFF_9E0A
            let radius = 18 * scale
            let centerX = Double(point.x) * scale
            let centerY = Double(point.y) * scale
            let top = max(Int((centerY - radius).rounded(.up)), 0)
            let bottom = min(Int((centerY + radius).rounded(.down)), height - 1)
            if top <= bottom {
                for row in top...bottom {
                    let dy = Double(row) - centerY
                    let half = (radius * radius - dy * dy).squareRoot()
                    let from = max(Int((centerX - half).rounded(.up)), 0)
                    let to = min(Int((centerX + half).rounded(.down)) + 1, width)
                    if to > from { memset_pattern4(base + row * stride + from * 4, &pixel, (to - from) * 4) }
                }
            }
        }

        surface.unlock(options: [], seed: nil)
        let finished = DispatchTime.now().uptimeNanoseconds
        let spent = Int((finished - started) / 1000)
        let drawnAt = startedAt + Double(timerTicks) * Double(intervalNanoseconds) / 1e9
        if burstFrames > 0, number > 0 {
            // Each stretch of `burstEveryFrames` withholds `burstFrames` in a row, from a place drawn
            // once per stretch, and lets them go together just before the frame after them.
            let stretch = number % burstEveryFrames
            if stretch == 0 || burstStart < 0 {
                burstStart = number - stretch + Int(random.next() % UInt64(burstEveryFrames - burstFrames))
            }
            if number >= burstStart, number < burstStart + burstFrames {
                withheld.append((hold, drawnAt, finished))
                counts.withLock { $0.burstFrames += 1 }
                return
            }
            if !withheld.isEmpty {
                let longest = Int((finished - withheld[0].drawnUptime) / 1000)
                for frame in withheld {
                    publish(frame.hold.surface, frame.drawnAt)
                    counts.withLock { $0.frames += 1 }
                }
                withheld.removeAll()
                counts.withLock { $0.longestDelayMicros = max($0.longestDelayMicros, longest) }
            }
        }
        // Keep the drawing timer free to fire while a finished frame waits for delivery.
        let delay = jitterMicroseconds > 0 && number > 0 ? Int(random.next() % UInt64(jitterMicroseconds + 1)) : 0
        pendingFrame = (hold, drawnAt)
        if delay == 0 {
            publishPendingFrame()
        } else {
            queue.asyncAfter(deadline: .now() + .microseconds(delay)) { [weak self] in
                guard let self, frameNumber == number + 1 else { return }
                publishPendingFrame()
            }
        }
        counts.withLock { counts in
            counts.slowestDrawMicros = max(counts.slowestDrawMicros, spent)
            counts.longestDelayMicros = max(counts.longestDelayMicros, delay)
        }
    }

    /// A still picture, as the display draws it, at the top of the pattern.
    private func drawStill(_ image: CGImage) {
        guard
            let context = CGContext(
                data: pattern, width: width, height: height, bitsPerComponent: 8, bytesPerRow: stride,
                space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue
            )
        else { return }
        context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
    }

    /// Faint grey noise in squares of eight pixels: video compression cannot predict it, and stronger
    /// or finer noise would make an encoder leave pictures out at the bitrate of a slow link.
    private func drawGrain(rows: Int) {
        var random = SplitMix64(seed: 7)
        for row in 0..<rows {
            let line = (pattern + row * stride).assumingMemoryBound(to: UInt32.self)
            if row % 8 != 0 {
                memcpy(line, pattern + (row - 1) * stride, stride)
                continue
            }
            for column in Swift.stride(from: 0, to: width, by: 8) {
                let grey = UInt32(116 + random.next() % 24)
                let pixel = 0xFF00_0000 | grey << 16 | grey << 8 | grey
                for next in column..<min(column + 8, width) { line[next] = pixel }
            }
        }
    }

    /// The rows pattern once: a gradient that repeats every period, with a light rounded row in
    /// each repeat, so that scrolling by a whole period shows the same picture again.
    private func drawPattern(rows: Int) {
        guard
            let context = CGContext(
                data: pattern, width: width, height: rows, bitsPerComponent: 8, bytesPerRow: stride,
                space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue
            )
        else { return }
        // Pixels, with a top-left origin, as the display's own picture is drawn in points.
        context.translateBy(x: 0, y: CGFloat(rows))
        context.scaleBy(x: 1, y: -1)
        let colors = [CGColor(red: 0.11, green: 0.13, blue: 0.22, alpha: 1), CGColor(red: 0.20, green: 0.33, blue: 0.55, alpha: 1)] as CFArray
        guard let gradient = CGGradient(colorsSpace: CGColorSpaceCreateDeviceRGB(), colors: colors, locations: [0, 1]) else { return }
        let period = CGFloat(periodRows)
        var top: CGFloat = 0
        while top < CGFloat(rows) {
            context.saveGState()
            context.translateBy(x: 0, y: top)
            context.clip(to: CGRect(x: 0, y: 0, width: CGFloat(width), height: period))
            context.drawLinearGradient(gradient, start: .zero, end: CGPoint(x: 0, y: period), options: [])
            let inset = 24 * CGFloat(scale)
            let row = CGRect(x: inset, y: 10 * CGFloat(scale), width: CGFloat(width) - 2 * inset, height: 50 * CGFloat(scale))
            context.addPath(CGPath(roundedRect: row, cornerWidth: 12 * CGFloat(scale), cornerHeight: 12 * CGFloat(scale), transform: nil))
            context.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 0.16))
            context.fillPath()
            context.restoreGState()
            top += period
        }
    }
}

/// A small seeded random number generator (SplitMix64), so that an uneven animation can be
/// repeated exactly.
struct SplitMix64 {
    private var state: UInt64

    init(seed: UInt64) {
        state = seed
    }

    mutating func next() -> UInt64 {
        state &+= 0x9E37_79B9_7F4A_7C15
        var value = state
        value = (value ^ (value >> 30)) &* 0xBF58_476D_1CE4_E5B9
        value = (value ^ (value >> 27)) &* 0x94D0_49BB_1331_11EB
        return value ^ (value >> 31)
    }
}
