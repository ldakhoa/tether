import CoreVideo
import Foundation
import IOSurface
import TetherCore

/// Decodes frames of the device stream into one picture of the whole screen.
///
/// A frame of the standard profile is one picture, possibly coded smaller than the screen and
/// scaled back up. A frame of the Remote Desktop profile is up to `tiles` horizontal strips of equal
/// height, each its own HEVC picture in one sequence, so one decoder session decodes them in
/// order; the strips are copied top to bottom into one picture, and the padding below the screen
/// in the last strip is cut off. A strip that did not change is not in the frame: its last picture is
/// kept and copied again. The picture says about its colours what the stream declares.
final class StreamDecoder {
    enum Result: Equatable {
        /// Every picture decoded (and, when asked, shown, unless every surface to draw it into is
        /// still in use).
        case decoded
        case failed
    }

    let tiles: Int
    /// The screen's size in pixels, when known.
    var screen: PanelResolution?
    /// The size the device answered with, for pictures that `screen` does not fit. Without either, the
    /// coded size is taken.
    private let answered: PanelResolution?
    private let hevc: PanelHEVC
    private var ring = SurfaceRing()
    /// The newest picture of each strip; nil when there is none, or when it was decoded without output.
    private var strips: [SurfaceHold?]

    init(tiles: Int, screen: PanelResolution? = nil, answered: PanelResolution? = nil) {
        self.tiles = max(1, tiles)
        self.screen = screen
        self.answered = answered
        strips = Array(repeating: nil, count: self.tiles)
        hevc = PanelHEVC(adaptiveResolution: tiles <= 1)
    }

    /// Decodes `frame`. With `display` true and success, `receive` gets the picture before this
    /// returns. Without, strips that are not `superseded` by a frame already waiting are still
    /// kept for the next picture.
    func decode(_ frame: StreamFrame, display: Bool, superseded: Set<Int> = [], receive: (IOSurface) -> Void) -> Result {
        if tiles == 1 {
            guard let picture = frame.pictures.first else { return .failed }
            let output = Output()
            let ok = hevc.decode(picture.units, resolution: picture.trailer?.resolution, display: display) { output.surface = $0 }
            guard ok else { return .failed }
            guard display, let surface = output.surface else { return .decoded }
            let coded = PanelResolution(width: surface.width, height: surface.height)
            let shown = visible(in: coded)
            if shown != coded {
                guard let canvas = makeCanvas(shown, like: surface) else { return .decoded }
                copy(surface, into: canvas, top: 0)
                receive(canvas)
            } else {
                receive(surface)
            }
            return .decoded
        }
        for picture in frame.pictures {
            let isNeeded = display || !superseded.contains(picture.tile)
            let output = Output()
            guard hevc.decode(picture.units, display: isNeeded, receive: { output.surface = $0 }) else { return .failed }
            strips[picture.tile] = output.surface.map { SurfaceHold($0) }
        }
        guard display else { return .decoded }
        let surfaces = strips.compactMap { $0?.surface }
        guard surfaces.count == tiles, let first = surfaces.first,
              surfaces.allSatisfy({ $0.width == first.width && $0.height == first.height }) else { return .failed }
        let total = PanelResolution(width: first.width, height: first.height * tiles)
        guard let canvas = makeCanvas(visible(in: total), like: first) else { return .decoded }
        for (tile, strip) in surfaces.enumerated() { copy(strip, into: canvas, top: tile * first.height) }
        receive(canvas)
        return .decoded
    }

    /// The part of a picture coded at this size that the screen fills. Pictures are coded in whole
    /// blocks, and a picture of the whole screen can have one more row of them (an iPhone codes its
    /// 1320x2868 pixels as 1328x2896), so they can be padded on the right and at the bottom.
    ///
    /// A device can stream a screen smaller than it is: an iPhone Duo scales its inner screen down to
    /// the width of the cover display, whose size it answers with, and pads the height that is left.
    private func visible(in coded: PanelResolution) -> PanelResolution {
        [screen, answered, scaledScreen(in: coded)].compactMap(\.self).first {
            (0..<Self.blockSize).contains(coded.width - $0.width)
                && (0..<Self.blockSize * max(2, tiles)).contains(coded.height - $0.height)
        } ?? coded
    }

    /// The largest picture with the screen's proportions that fits into this size, when the device
    /// answered with a smaller size than the screen has.
    private func scaledScreen(in coded: PanelResolution) -> PanelResolution? {
        guard let screen, let answered, screen.width > 0, screen.height > 0,
              answered.width < screen.width, answered.height < screen.height else { return nil }
        let scale = min(Double(coded.width) / Double(screen.width), Double(coded.height) / Double(screen.height))
        return PanelResolution(width: Int((Double(screen.width) * scale).rounded()), height: Int((Double(screen.height) * scale).rounded()))
    }

    private static let blockSize = 16

    /// A surface to put a picture together in, in the colours of its strips. Nil while all are in use.
    private func makeCanvas(_ size: PanelResolution, like strip: IOSurface) -> IOSurface? {
        let canvas = ring.next(width: size.width, height: size.height, pixelFormat: strip.pixelFormat)
        canvas?.copyColor(from: strip)
        return canvas
    }

    private func copy(_ strip: IOSurface, into canvas: IOSurface, top: Int) {
        canvas.lock(options: [], seed: nil)
        defer { canvas.unlock(options: [], seed: nil) }
        strip.lock(options: .readOnly, seed: nil)
        defer { strip.unlock(options: .readOnly, seed: nil) }
        let rows = min(strip.height, canvas.height - top)
        let width = min(strip.bytesPerRow, canvas.bytesPerRow, canvas.width * strip.bytesPerElement)
        guard rows > 0 else { return }
        for row in 0..<rows {
            memcpy(canvas.baseAddress.advanced(by: (top + row) * canvas.bytesPerRow),
                   strip.baseAddress.advanced(by: row * strip.bytesPerRow), width)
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
/// only, which skips their colour conversion and copying, except for strips that no waiting frame
/// brings again. Frames of nothing but non-reference pictures that waiting frames bring again are
/// skipped altogether. If more than `capacity`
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

    struct Item: Sendable {
        let frame: StreamFrame
        let display: Bool
        /// The strips that waiting frames bring again.
        let superseded: Set<Int>
    }

    /// The next frame to decode, and whether to show it.
    mutating func pop() -> Item? {
        while !frames.isEmpty {
            let frame = frames.removeFirst()
            let newest = frames.isEmpty
            let superseded = Set(frames.flatMap { $0.pictures.map(\.tile) })
            if !newest, frame.pictures.allSatisfy({ Self.isNonReference($0) && superseded.contains($0.tile) }) {
                dropped += 1
                continue
            }
            if !newest { skippedDisplays += 1 }
            return Item(frame: frame, display: newest, superseded: superseded)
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
