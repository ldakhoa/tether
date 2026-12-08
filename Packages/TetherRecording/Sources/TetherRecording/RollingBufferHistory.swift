import CoreGraphics
import Foundation
import IOSurface
import TetherCore

/// The retained samples, JPEGs and input correlations on a monotonic timeline.
struct RollingBufferHistory {
    private struct Event {
        let input: RecordingInputEvent
        let start: Double
        let end: Double
        let frame: Int?
        var nextChange: Int?
    }

    private static let sampleLimit = 601
    private static let eventLimit = 2_000

    let options: RollingBufferOptions
    private(set) var uptime: Double
    private(set) var bytes = 0
    private(set) var lastError: String?
    private(set) var samples: [RollingBufferSnapshot.Sample] = []
    private(set) var frames: [RollingBufferFrame] = []
    private var recordedEvents: [Event] = []
    private var stamp: SurfaceCopy.Stamp?
    private var currentFrameID: Int?
    private var nextFrameID = 0

    init(options: RollingBufferOptions, uptime: Double) {
        self.options = options
        self.uptime = uptime
    }

    var eventCount: Int { recordedEvents.count }

    mutating func sample(_ surface: IOSurface, colorSpace: @autoclosure () -> CGColorSpace?, at uptime: Double) {
        defer { advance(to: uptime) }
        let observed = SurfaceCopy.Stamp(surface)
        if observed == stamp {
            if let id = currentFrameID {
                samples.append(.init(uptime: uptime, frame: id, changed: false))
            }
            return
        }
        do {
            let (image, copied) = try Self.downscale(surface, colorSpace: colorSpace(), maxLongEdge: options.maxLongEdge)
            let jpeg = try Screenshot(image: image, scale: 1).encoded(.jpeg(quality: options.jpegQuality))
            stamp = copied
            currentFrameID = nil
            guard jpeg.count <= options.maxBytes else { throw RollingBufferError.frameTooLarge }

            let id = nextFrameID
            nextFrameID += 1
            let info = RollingBufferSnapshot.Frame(
                id: id, uptime: uptime, width: image.width, height: image.height, bytes: jpeg.count, file: "frame-\(id).jpg"
            )
            frames.append(RollingBufferFrame(info: info, jpeg: jpeg))
            bytes += jpeg.count
            currentFrameID = id
            lastError = nil
            samples.append(.init(uptime: uptime, frame: id, changed: true))
            for index in recordedEvents.indices where recordedEvents[index].nextChange == nil && recordedEvents[index].end < uptime {
                recordedEvents[index].nextChange = id
            }
        } catch {
            lastError = error.localizedDescription
        }
    }

    mutating func advance(to uptime: Double) {
        self.uptime = uptime
        let cutoff = uptime - options.windowSeconds
        let expired = samples.lowerBound { $0.uptime >= cutoff }
        samples.removeFirst(max(expired, samples.count - Self.sampleLimit))
        recordedEvents.removeAll { $0.end < cutoff }

        var evicted = 0
        for frame in frames {
            let referenced = samples.first.map { $0.frame <= frame.info.id } ?? false
            guard !referenced || bytes > options.maxBytes else { break }
            bytes -= frame.info.bytes
            evicted += 1
        }
        frames.removeFirst(evicted)
        if let first = frames.first {
            samples.removeFirst(samples.lowerBound { $0.frame >= first.info.id })
        }
        if let id = currentFrameID, frames.last?.info.id != id {
            currentFrameID = nil
            stamp = nil
        }
    }

    mutating func record(_ event: RecordingInputEvent, from start: Double, to end: Double) {
        guard start.isFinite, end.isFinite, end >= uptime - options.windowSeconds else { return }
        let onscreen = samples.lowerBound { $0.uptime > start }
        let next = frames.lowerBound { $0.info.uptime > end }
        recordedEvents.append(Event(
            input: event, start: start, end: end, frame: onscreen > 0 ? samples[onscreen - 1].frame : nil,
            nextChange: next < frames.count ? frames[next].info.id : nil
        ))
        if recordedEvents.count > Self.eventLimit { recordedEvents.removeFirst() }
    }

    func events(since cutoff: Double) -> [RollingBufferSnapshot.Event] {
        recordedEvents.lazy.filter { $0.start >= cutoff }.map { event in
            RollingBufferSnapshot.Event(
                input: event.input, frame: event.frame.flatMap { frame(id: $0)?.info.id },
                nextChange: event.nextChange.flatMap { frame(id: $0)?.info.id }
            )
        }
    }

    func frame(id: Int) -> RollingBufferFrame? {
        let index = frames.lowerBound { $0.info.id >= id }
        guard index < frames.count, frames[index].info.id == id else { return nil }
        return frames[index]
    }

    func frame(secondsAgo: Double) -> RollingBufferFrame? {
        let target = uptime - secondsAgo
        let next = samples.lowerBound { $0.uptime > target }
        return next > 0 ? frame(id: samples[next - 1].frame) : nil
    }

    private static func downscale(
        _ surface: IOSurface, colorSpace: CGColorSpace?, maxLongEdge: Int
    ) throws -> (CGImage, SurfaceCopy.Stamp) {
        let width = surface.width
        let height = surface.height
        guard width > 0, height > 0, surface.pixelFormat == SurfaceCopy.bgraPixelFormat,
              surface.lock(options: .readOnly, seed: nil) == 0 else { throw RollingBufferError.imageRendering }
        defer { surface.unlock(options: .readOnly, seed: nil) }
        let color = colorSpace ?? CGColorSpace(name: CGColorSpace.sRGB)!
        let ratio = min(1, Double(maxLongEdge) / Double(max(width, height)))
        let targetWidth = max(1, Int((Double(width) * ratio).rounded()))
        let targetHeight = max(1, Int((Double(height) * ratio).rounded()))
        // The provider borrows the locked surface only for this draw. The returned bitmap owns
        // the scaled pixels, so the surface can be unlocked before JPEG compression.
        guard let provider = CGDataProvider(
            dataInfo: nil, data: surface.baseAddress, size: surface.bytesPerRow * height, releaseData: { _, _, _ in }
        ), let source = CGImage(
            width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: surface.bytesPerRow,
            space: color, bitmapInfo: [.byteOrder32Little, CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipFirst.rawValue)],
            provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent
        ), let context = CGContext(
            data: nil, width: targetWidth, height: targetHeight, bitsPerComponent: 8, bytesPerRow: 0,
            space: color, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
        ) else { throw RollingBufferError.imageRendering }
        context.interpolationQuality = .high
        context.draw(source, in: CGRect(x: 0, y: 0, width: targetWidth, height: targetHeight))
        guard let image = context.makeImage() else { throw RollingBufferError.imageRendering }
        return (image, SurfaceCopy.Stamp(surface))
    }
}
