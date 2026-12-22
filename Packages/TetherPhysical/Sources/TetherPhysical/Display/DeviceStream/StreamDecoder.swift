import CoreVideo
import Foundation
import IOSurface

/// Decodes frames of the device stream into one picture of the whole screen.
///
/// A frame of the standard profile is one picture, possibly coded smaller than the screen and
/// scaled back up. A frame of the Remote Desktop profile is `tiles` horizontal strips of equal
/// height, each its own HEVC picture in one sequence, so one decoder session decodes them in
/// order; the strips are copied top to bottom into one picture, and the padding below the screen
/// in the last strip is cut off.
final class StreamDecoder {
    enum Result: Equatable {
        /// Every picture decoded (and, when asked, shown).
        case decoded
        case failed
    }

    let tiles: Int
    /// The screen size in pixels, when known; otherwise the strips' total height is used.
    var screen: PanelResolution?
    private let hevc: PanelHEVC
    private var pool: CVPixelBufferPool?
    private var poolSize: PanelResolution?

    init(tiles: Int, screen: PanelResolution? = nil) {
        self.tiles = max(1, tiles)
        self.screen = screen
        hevc = PanelHEVC(adaptiveResolution: tiles <= 1)
    }

    /// Decodes `frame`. With `display` true and success, `receive` gets the picture before this
    /// returns.
    func decode(_ frame: StreamFrame, display: Bool, receive: (IOSurface) -> Void) -> Result {
        if tiles == 1 {
            guard let picture = frame.pictures.first else { return .failed }
            let output = Output()
            let ok = hevc.decode(picture.units, resolution: picture.trailer?.resolution, display: display) { output.surface = $0 }
            guard ok else { return .failed }
            guard display, let surface = output.surface else { return .decoded }
            let coded = PanelResolution(width: surface.width, height: surface.height)
            let shown = visible(in: coded)
            if shown != coded {
                guard let canvas = makeCanvas(shown, pixelFormat: surface.pixelFormat),
                      let cropped = CVPixelBufferGetIOSurface(canvas)?.takeUnretainedValue() else { return .failed }
                copy(surface, into: canvas, top: 0)
                receive(unsafeBitCast(cropped, to: IOSurface.self))
            } else {
                receive(surface)
            }
            return .decoded
        }
        var canvas: CVPixelBuffer?
        var stripHeight = 0
        for picture in frame.pictures {
            let output = Output()
            guard hevc.decode(picture.units, display: display, receive: { output.surface = $0 }) else { return .failed }
            guard display, let strip = output.surface else { continue }
            if canvas == nil {
                stripHeight = strip.height
                let total = PanelResolution(width: strip.width, height: strip.height * tiles)
                canvas = makeCanvas(visible(in: total), pixelFormat: strip.pixelFormat)
            }
            guard let canvas, strip.height == stripHeight else { return .failed }
            copy(strip, into: canvas, top: picture.tile * stripHeight)
        }
        if display {
            guard let canvas, let surface = CVPixelBufferGetIOSurface(canvas)?.takeUnretainedValue() else { return .failed }
            receive(unsafeBitCast(surface, to: IOSurface.self))
        }
        return .decoded
    }

    /// The part of a picture coded at this size that the screen fills. Pictures are coded in whole
    /// blocks, so they can be padded on the right and at the bottom.
    private func visible(in coded: PanelResolution) -> PanelResolution {
        guard let screen, (0..<Self.blockSize).contains(coded.width - screen.width),
              (0..<Self.blockSize * tiles).contains(coded.height - screen.height) else { return coded }
        return screen
    }

    private static let blockSize = 16

    private func makeCanvas(_ size: PanelResolution, pixelFormat: OSType) -> CVPixelBuffer? {
        if poolSize != size {
            let attributes: [CFString: Any] = [
                kCVPixelBufferPixelFormatTypeKey: pixelFormat, kCVPixelBufferWidthKey: size.width,
                kCVPixelBufferHeightKey: size.height, kCVPixelBufferIOSurfacePropertiesKey: [:] as [CFString: Any],
                kCVPixelBufferMetalCompatibilityKey: true,
            ]
            pool = nil
            CVPixelBufferPoolCreate(nil, nil, attributes as CFDictionary, &pool)
            poolSize = size
        }
        guard let pool else { return nil }
        var buffer: CVPixelBuffer?
        CVPixelBufferPoolCreatePixelBuffer(nil, pool, &buffer)
        return buffer
    }

    private func copy(_ strip: IOSurface, into canvas: CVPixelBuffer, top: Int) {
        CVPixelBufferLockBaseAddress(canvas, [])
        defer { CVPixelBufferUnlockBaseAddress(canvas, []) }
        strip.lock(options: .readOnly, seed: nil)
        defer { strip.unlock(options: .readOnly, seed: nil) }
        guard let destination = CVPixelBufferGetBaseAddress(canvas) else { return }
        let rowBytes = CVPixelBufferGetBytesPerRow(canvas)
        let rows = min(strip.height, CVPixelBufferGetHeight(canvas) - top)
        let width = min(strip.bytesPerRow, rowBytes, CVPixelBufferGetWidth(canvas) * strip.bytesPerElement)
        guard rows > 0 else { return }
        for row in 0..<rows {
            memcpy(destination.advanced(by: (top + row) * rowBytes), strip.baseAddress.advanced(by: row * strip.bytesPerRow), width)
        }
    }

    private final class Output: @unchecked Sendable {
        var surface: IOSurface?
    }
}

/// The frames waiting for the decoder, and which of them to show.
///
/// Every frame is decoded, because each one is a reference for the next; when the decoder falls
/// behind, only the newest waiting frame is shown and the older ones are decoded as references
/// only, which skips their colour conversion and copying. Frames whose pictures are all
/// non-reference pictures are skipped altogether when newer ones wait. If more than `capacity`
/// frames pile up, all are dropped and the caller asks the sender for a fresh picture.
struct DecodeBacklog: Sendable {
    let capacity: Int
    private(set) var frames: [StreamFrame] = []
    private(set) var dropped = 0
    private(set) var overflows = 0
    private(set) var skippedDisplays = 0

    init(capacity: Int = 8) {
        self.capacity = max(2, capacity)
    }

    var isEmpty: Bool { frames.isEmpty }

    /// Adds a frame. Returns false when the backlog overflowed and was emptied.
    mutating func push(_ frame: StreamFrame) -> Bool {
        frames.append(frame)
        guard frames.count > capacity else { return true }
        dropped += frames.count
        overflows += 1
        frames.removeAll()
        return false
    }

    /// The next frame to decode, and whether to show it.
    mutating func pop() -> (frame: StreamFrame, display: Bool)? {
        while !frames.isEmpty {
            let frame = frames.removeFirst()
            let newest = frames.isEmpty
            if !newest, frame.pictures.allSatisfy(Self.isNonReference) {
                dropped += 1
                continue
            }
            if !newest { skippedDisplays += 1 }
            return (frame, newest)
        }
        return nil
    }

    /// Counts a frame the caller took and threw away undecoded.
    mutating func discarded() {
        dropped += 1
    }

    /// Sub-layer non-reference pictures (TRAIL_N, TSA_N, STSA_N, RADL_N, RASL_N and the
    /// reserved even types below 16): nothing decodes from them.
    static func isNonReference(_ picture: StreamPicture) -> Bool {
        picture.units.allSatisfy { unit in
            let kind = (unit[unit.startIndex] >> 1) & 63
            return kind >= 32 || (kind < 16 && kind.isMultiple(of: 2))
        } && picture.units.contains { (($0[$0.startIndex] >> 1) & 63) < 32 }
    }
}
