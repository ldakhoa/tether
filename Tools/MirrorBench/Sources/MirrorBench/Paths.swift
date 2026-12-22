import AVFoundation
import AppKit
import IOSurface
import Metal
import QuartzCore
import Synchronization
import TetherCore
import TetherPresentation

/// What a run writes down as it goes. The memory for it is taken, and touched, before the run starts:
/// a footprint that grows during the run is then the mirror's.
struct Records<Element> {
    private var elements: [Element]
    private var count = 0

    init(room: Int, filledWith element: Element) { elements = Array(repeating: element, count: room) }

    var all: ArraySlice<Element> { elements.prefix(count) }

    mutating func append(_ element: Element) {
        if count < elements.count { elements[count] = element } else { elements.append(element) }
        count += 1
    }
}

/// When each frame was given to the system.
final class HandOvers: Sendable {
    /// A frame, and the refresh from which on the display showed it.
    typealias Shown = (frame: Int, time: TimeInterval)

    struct Entry: Sendable, Codable {
        var frame: Int
        var due: TimeInterval
        var start: TimeInterval
        var end: TimeInterval
    }

    private let entries: Mutex<Records<Entry>>
    private let shownFrames: Mutex<Records<Shown>>

    init(frames: Int) {
        entries = Mutex(Records(room: frames, filledWith: Entry(frame: 0, due: 0, start: 0, end: 0)))
        shownFrames = Mutex(Records(room: frames, filledWith: (0, 0)))
    }

    func add(_ frame: UInt64, due: TimeInterval, start: TimeInterval, end: TimeInterval = HostClock.now) {
        entries.withLock { $0.append(Entry(frame: Int(frame), due: due, start: start, end: end)) }
    }

    var all: [Entry] { entries.withLock { Array($0.all) } }

    /// Takes in that the display showed a frame, on a path that is told so.
    func wasShown(_ frame: UInt64, at time: TimeInterval) {
        shownFrames.withLock { $0.append((Int(frame), time)) }
    }

    /// The frames that were shown, by when. Empty on a path that is not told.
    var shown: [Shown] { shownFrames.withLock { $0.all.sorted { $0.time < $1.time } } }
}

/// One way to get frames on screen.
@MainActor
protocol Path: AnyObject {
    /// Takes a frame the moment it arrives, on the source's thread.
    var deliver: @Sendable (DisplayFrame) -> Void { get }
    /// Whether the frames' own surfaces are what the window server draws, so that a `DisplayWatch` can see
    /// what became of them.
    var showsSurfaces: Bool { get }
    /// Something to say about the run that is not a measurement of it.
    var note: String? { get }
    /// Someone touched the device.
    func touched()
    func stop()
}

extension Path {
    var showsSurfaces: Bool { true }
    var note: String? { nil }
    func touched() {}
}

@MainActor
enum Paths {
    static let all: [(name: String, summary: String)] = [
        ("main", "on arrival, from the main thread: how the app did it before it had a presenter"),
        ("arrival", "on arrival, from the presentation thread"),
        ("paced", "FrameScheduler, without knowing the display"),
        ("steady", "FrameScheduler, keeping clear of the window server"),
        ("feed", "the same, with the frames from a stream: what the app does"),
        ("metal", "on arrival, drawn into a CAMetalLayer that waits for the display"),
        ("metal-nosync", "the same without waiting for the display"),
        ("metal-link", "the newest frame at each CAMetalDisplayLink update"),
        ("samples", "on arrival, through an AVSampleBufferDisplayLayer"),
    ]

    static func make(_ name: String, in host: CALayer, screen: NSScreen, handOvers: HandOvers) throws -> any Path {
        switch name {
        case "main": MainThreadPath(host: host, handOvers: handOvers)
        case "arrival": PresenterPath(host: host, pacing: .none, screen: nil, handOvers: handOvers)
        case "paced": PresenterPath(host: host, pacing: .source, screen: nil, handOvers: handOvers)
        case "steady": PresenterPath(host: host, pacing: .source, screen: screen, handOvers: handOvers)
        case "feed": PresenterPath(host: host, pacing: .source, screen: screen, handOvers: handOvers, usesStream: true)
        case "metal": try MetalPath(host: host, waitsForDisplay: true, handOvers: handOvers)
        case "metal-nosync": try MetalPath(host: host, waitsForDisplay: false, handOvers: handOvers)
        case "metal-link": try MetalLinkPath(host: host, screen: screen, handOvers: handOvers)
        case "samples": SampleBufferPath(host: host, handOvers: handOvers)
        default: throw Failure("There is no path “\(name)”.")
        }
    }

    static func fill(_ host: CALayer, with layer: CALayer) {
        layer.frame = host.bounds
        layer.contentsScale = host.contentsScale
        host.addSublayer(layer)
    }
}

/// A stream that skips to the newest frame, read on the main actor.
private final class MainThreadPath: Path {
    let deliver: @Sendable (DisplayFrame) -> Void
    private let layer = CALayer()
    private var task: Task<Void, Never>?

    init(host: CALayer, handOvers: HandOvers) {
        let broadcaster = Broadcaster<DisplayFrame>(delivery: .latestOnly, replaysLatest: true)
        deliver = { broadcaster.send($0) }
        layer.contentsGravity = .resize
        Paths.fill(host, with: layer)
        let frames = broadcaster.stream()
        task = Task { @MainActor [layer] in
            for await frame in frames {
                let start = HostClock.now
                CATransaction.begin()
                CATransaction.setDisableActions(true)
                layer.contents = frame.surface
                CATransaction.commit()
                handOvers.add(frame.sequence, due: start, start: start)
            }
        }
    }

    func stop() { task?.cancel() }
}

/// A live display that shows the frames of the run.
private final class RunDisplay: DeviceDisplay {
    let info = DisplayInfo(pixelSize: .zero, scale: 1)
    let broadcaster = Broadcaster<DisplayFrame>(delivery: .latestOnly, replaysLatest: true)
    var latestFrame: DisplayFrame? { broadcaster.latest }
    func frames() -> AsyncStream<DisplayFrame> { broadcaster.stream() }
    func frames(keeping count: Int) -> AsyncStream<DisplayFrame> { broadcaster.stream(keeping: count) }
}

private final class PresenterPath: Path {
    let deliver: @Sendable (DisplayFrame) -> Void
    private let presenter: FramePresenter
    private let feed: DisplayFeed?

    /// - Parameters:
    ///   - screen: The one the window is on, for the presenter to be in time for its refreshes.
    ///   - usesStream: Whether the frames go through a `DisplayFeed`.
    init(host: CALayer, pacing: FramePresenter.Pacing, screen: NSScreen?, handOvers: HandOvers, usesStream: Bool = false) {
        let presenter = FramePresenter(pacing: pacing)
        self.presenter = presenter
        presenter.onHandOver { handOvers.add($0.sequence, due: $0.due, start: $0.start, end: $0.end) }
        PictureLayer.set(presenter.makeLayer(), in: host)
        if usesStream {
            let display = RunDisplay()
            deliver = { display.broadcaster.send($0) }
            feed = DisplayFeed(display) { _ in }
            feed?.show(in: presenter, after: nil)
        } else {
            deliver = { presenter.present($0) }
            feed = nil
        }
        if let screen { presenter.follow { DisplayTiming(screen) } }
    }

    var note: String? {
        presenter.compositeStart.map {
            String(format: "window server starts %.2f to %.2f ms after a refresh", $0.lowerBound * 1000, $0.upperBound * 1000)
        }
    }

    func touched() { presenter.inputOccurred() }

    func stop() {
        feed?.show(in: nil, after: nil)
        presenter.stop()
    }
}

/// Draws a surface over a whole drawable.
private final class SurfaceRenderer: @unchecked Sendable {
    let device: any MTLDevice
    let queue: any MTLCommandQueue
    private let pipeline: any MTLRenderPipelineState
    private var textures: [ObjectIdentifier: any MTLTexture] = [:]

    init() throws {
        guard let device = MTLCreateSystemDefaultDevice(), let queue = device.makeCommandQueue() else { throw Failure("No Metal device.") }
        self.device = device
        self.queue = queue
        let library = try device.makeLibrary(source: """
        #include <metal_stdlib>
        using namespace metal;
        struct Corner { float4 position [[position]]; float2 texture; };
        vertex Corner corner(uint i [[vertex_id]]) {
            float2 p = float2((i << 1) & 2, i & 2);
            return { float4(p * float2(2, -2) + float2(-1, 1), 0, 1), p };
        }
        fragment float4 pixel(Corner in [[stage_in]], texture2d<float> picture [[texture(0)]]) {
            constexpr sampler s(filter::linear);
            return picture.sample(s, in.texture);
        }
        """, options: nil)
        let description = MTLRenderPipelineDescriptor()
        description.vertexFunction = library.makeFunction(name: "corner")
        description.fragmentFunction = library.makeFunction(name: "pixel")
        description.colorAttachments[0].pixelFormat = .bgra8Unorm
        pipeline = try device.makeRenderPipelineState(descriptor: description)
    }

    func layer(for host: CALayer, waitsForDisplay: Bool) -> CAMetalLayer {
        let layer = CAMetalLayer()
        layer.device = device
        layer.pixelFormat = .bgra8Unorm
        layer.framebufferOnly = true
        layer.maximumDrawableCount = 3
        layer.displaySyncEnabled = waitsForDisplay
        layer.drawableSize = CGSize(width: host.bounds.width * host.contentsScale, height: host.bounds.height * host.contentsScale)
        return layer
    }

    func draw(_ frame: DisplayFrame, into drawable: any CAMetalDrawable, handOvers: HandOvers) {
        let surface = frame.surface
        let texture = textures[ObjectIdentifier(surface)] ?? {
            let description = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .bgra8Unorm, width: surface.width, height: surface.height, mipmapped: false)
            description.usage = .shaderRead
            let texture = device.makeTexture(descriptor: description, iosurface: unsafeBitCast(surface, to: IOSurfaceRef.self), plane: 0)!
            textures[ObjectIdentifier(surface)] = texture
            return texture
        }()
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = drawable.texture
        pass.colorAttachments[0].loadAction = .dontCare
        pass.colorAttachments[0].storeAction = .store
        guard let buffer = queue.makeCommandBuffer(), let encoder = buffer.makeRenderCommandEncoder(descriptor: pass) else { return }
        encoder.setRenderPipelineState(pipeline)
        encoder.setFragmentTexture(texture, index: 0)
        encoder.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
        encoder.endEncoding()
        // Until the GPU has drawn it, nothing else may be drawn into the frame's surface.
        buffer.addCompletedHandler { _ in withExtendedLifetime(frame) {} }
        let sequence = frame.sequence
        drawable.addPresentedHandler { drawable in
            // Zero when it was never shown.
            if drawable.presentedTime > 0 { handOvers.wasShown(sequence, at: drawable.presentedTime) }
        }
        buffer.present(drawable)
        buffer.commit()
    }
}

/// Holds the newest frame for a thread that shows one at a time.
private final class Newest: Sendable {
    private let frame = Mutex<DisplayFrame?>(nil)
    private let arrived = DispatchSemaphore(value: 0)

    func put(_ next: DisplayFrame) {
        frame.withLock { $0 = next }
        arrived.signal()
    }

    func take() -> DisplayFrame? {
        frame.withLock { frame in
            defer { frame = nil }
            return frame
        }
    }

    func wait() { arrived.wait() }
    func wake() { arrived.signal() }
}

private final class MetalPath: Path {
    let deliver: @Sendable (DisplayFrame) -> Void
    let showsSurfaces = false
    private let isStopped = Atomic(false)
    private let newest = Newest()

    init(host: CALayer, waitsForDisplay: Bool, handOvers: HandOvers) throws {
        let renderer = try SurfaceRenderer()
        nonisolated(unsafe) let layer = renderer.layer(for: host, waitsForDisplay: waitsForDisplay)
        Paths.fill(host, with: layer)
        let newest = newest
        deliver = { newest.put($0) }
        let thread = Thread { [weak self] in
            becomeRealTime()
            while true {
                newest.wait()
                guard let self, !self.isStopped.load(ordering: .relaxed) else { return }
                autoreleasepool {
                    guard let drawable = layer.nextDrawable(), let frame = newest.take() else { return }
                    let start = HostClock.now
                    renderer.draw(frame, into: drawable, handOvers: handOvers)
                    handOvers.add(frame.sequence, due: start, start: start)
                }
            }
        }
        thread.qualityOfService = .userInteractive
        thread.start()
    }

    func stop() {
        isStopped.store(true, ordering: .relaxed)
        newest.wake()
    }
}

private final class MetalLinkPath: Path {
    /// Called on the link's own thread.
    private final class Drawing: NSObject, CAMetalDisplayLinkDelegate, @unchecked Sendable {
        let newest = Newest()
        private let renderer: SurfaceRenderer
        private let handOvers: HandOvers

        init(renderer: SurfaceRenderer, handOvers: HandOvers) {
            self.renderer = renderer
            self.handOvers = handOvers
        }

        func metalDisplayLink(_ link: CAMetalDisplayLink, needsUpdate update: CAMetalDisplayLink.Update) {
            guard let frame = newest.take() else { return }
            let start = HostClock.now
            renderer.draw(frame, into: update.drawable, handOvers: handOvers)
            handOvers.add(frame.sequence, due: start, start: start)
        }
    }

    let deliver: @Sendable (DisplayFrame) -> Void
    let showsSurfaces = false
    private let drawing: Drawing
    private let link: CAMetalDisplayLink
    private let thread: Thread

    init(host: CALayer, screen: NSScreen, handOvers: HandOvers) throws {
        let renderer = try SurfaceRenderer()
        let layer = renderer.layer(for: host, waitsForDisplay: true)
        Paths.fill(host, with: layer)
        let drawing = Drawing(renderer: renderer, handOvers: handOvers)
        self.drawing = drawing
        link = CAMetalDisplayLink(metalLayer: layer)
        deliver = { drawing.newest.put($0) }
        let rate = Float(screen.maximumFramesPerSecond)
        link.preferredFrameRateRange = CAFrameRateRange(minimum: rate, maximum: rate, preferred: rate)
        link.preferredFrameLatency = 1
        link.delegate = drawing
        nonisolated(unsafe) let link = link
        thread = Thread {
            becomeRealTime()
            link.add(to: .current, forMode: .default)
            while !Thread.current.isCancelled { RunLoop.current.run(mode: .default, before: .now + 0.1) }
            link.invalidate()
        }
        thread.qualityOfService = .userInteractive
        thread.start()
    }

    func stop() { thread.cancel() }
}

private final class SampleBufferPath: Path {
    let deliver: @Sendable (DisplayFrame) -> Void
    let showsSurfaces = false

    init(host: CALayer, handOvers: HandOvers) {
        let layer = AVSampleBufferDisplayLayer()
        layer.videoGravity = .resize
        Paths.fill(host, with: layer)
        nonisolated(unsafe) let renderer = layer.sampleBufferRenderer
        deliver = { frame in
            let start = HostClock.now
            guard let sample = Self.sample(frame.surface) else { return }
            renderer.enqueue(sample)
            handOvers.add(frame.sequence, due: start, start: start)
        }
    }

    func stop() {}

    private nonisolated static func sample(_ surface: IOSurface) -> CMSampleBuffer? {
        var buffer: Unmanaged<CVPixelBuffer>?
        CVPixelBufferCreateWithIOSurface(nil, unsafeBitCast(surface, to: IOSurfaceRef.self), nil, &buffer)
        guard let pixels = buffer?.takeRetainedValue() else { return nil }
        var format: CMVideoFormatDescription?
        CMVideoFormatDescriptionCreateForImageBuffer(allocator: nil, imageBuffer: pixels, formatDescriptionOut: &format)
        guard let format else { return nil }
        var timing = CMSampleTimingInfo(
            duration: .invalid, presentationTimeStamp: CMClockGetTime(CMClockGetHostTimeClock()), decodeTimeStamp: .invalid
        )
        var sample: CMSampleBuffer?
        CMSampleBufferCreateReadyWithImageBuffer(
            allocator: nil, imageBuffer: pixels, formatDescription: format, sampleTiming: &timing, sampleBufferOut: &sample
        )
        if let sample, let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: true) as? [NSMutableDictionary] {
            attachments.first?[kCMSampleAttachmentKey_DisplayImmediately as String] = true
        }
        return sample
    }
}
