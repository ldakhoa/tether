import AppKit
import CoreImage
import IOSurface
import QuartzCore
import TetherCore

/// A tool that takes the pointer over the device's screen, as Measure does.
///
/// While a window's `DesignToolsState.pointerTool` holds a tool, every mouse event over the
/// mirror (clicks, drags, moves, right-clicks) goes to the tool, and scrolls, pinches and
/// clicks on the drawn device's buttons are ignored, so nothing reaches the device. Keyboard
/// input is not affected. Give the pointer back by setting `pointerTool` to nil (or another
/// tool); the device then gets the mouse again.
///
/// Points are upright device points (see `CanvasGeometry.swift`). The tool draws its marks as
/// sublayers of the layer `draw(in:canvas:)` hands it, which covers the screen and is not
/// clipped to it; positions in that layer come from `CanvasToolContext.layerPoint(forUpright:)`.
///
/// Every method runs on the main thread. All but `draw` have empty default implementations.
@MainActor
protocol CanvasPointerTool: AnyObject {
    /// The cursor over the mirror while the tool holds the pointer.
    var cursor: NSCursor { get }

    func pointerMoved(_ pointer: CanvasPointer, canvas: CanvasToolContext)
    /// The pointer left the mirror.
    func pointerExited(canvas: CanvasToolContext)
    func pointerDown(_ pointer: CanvasPointer, canvas: CanvasToolContext)
    func pointerDragged(_ pointer: CanvasPointer, canvas: CanvasToolContext)
    func pointerUp(_ pointer: CanvasPointer, canvas: CanvasToolContext)
    /// A right-click (or Control-click). Not followed by drags.
    func secondaryClick(_ pointer: CanvasPointer, canvas: CanvasToolContext)

    /// Lays out the tool's marks in `layer`. Called after every pointer method, and whenever the
    /// screen moves or changes size in the view (zoom, turn, window resize, frame on or off).
    /// `layer` is the tool's own: add sublayers once and reuse them.
    func draw(in layer: CALayer, canvas: CanvasToolContext)

    /// The tool lost the pointer: remove what it drew from `layer`.
    func detach(from layer: CALayer)

    /// A key pressed while the mirror has the keyboard. Return true when the tool used it, so it
    /// does not reach the device. Tools that want keys get the keyboard when they take the
    /// pointer (`wantsKeyEvents`).
    func keyDown(_ event: NSEvent, canvas: CanvasToolContext) -> Bool
    var wantsKeyEvents: Bool { get }
    /// True for a tool that shows the screen's pixels: it is drawn again with every new frame,
    /// not only when the pointer moves.
    var redrawsWithEachFrame: Bool { get }
}

extension CanvasPointerTool {
    var cursor: NSCursor { .crosshair }
    func pointerMoved(_ pointer: CanvasPointer, canvas: CanvasToolContext) {}
    func pointerExited(canvas: CanvasToolContext) {}
    func pointerDown(_ pointer: CanvasPointer, canvas: CanvasToolContext) {}
    func pointerDragged(_ pointer: CanvasPointer, canvas: CanvasToolContext) {}
    func pointerUp(_ pointer: CanvasPointer, canvas: CanvasToolContext) {}
    func secondaryClick(_ pointer: CanvasPointer, canvas: CanvasToolContext) {}
    func detach(from layer: CALayer) {
        layer.sublayers?.forEach { $0.removeFromSuperlayer() }
    }
    func keyDown(_ event: NSEvent, canvas: CanvasToolContext) -> Bool { false }
    var wantsKeyEvents: Bool { false }
    var redrawsWithEachFrame: Bool { false }
}

/// Where the pointer is, for a `CanvasPointerTool`.
struct CanvasPointer: Equatable {
    /// Upright device points; can lie off the screen (negative, or past its size).
    var location: CGPoint
    /// `location` pulled onto the screen's edge.
    var clampedLocation: CGPoint
    var isOnScreen: Bool
    var modifiers: NSEvent.ModifierFlags
    var clickCount: Int
}

/// What a tool needs to know about the screen it works on.
@MainActor
struct CanvasToolContext {
    /// The upright screen in device points.
    let screenSize: CGSize
    /// View points per device point (the zoom, as drawn).
    let scale: CGFloat
    /// Device pixels per point, e.g. 3 on most iPhones.
    let pixelsPerPoint: CGFloat
    /// The Mac screen's pixels per view point, for hairlines (`1 / backingScale`).
    let backingScale: CGFloat
    /// Reads the frame on screen now. Nil when there is no picture.
    let pixels: FramePixels?

    /// The point of the tool's layer where an upright device point is drawn.
    func layerPoint(forUpright point: CGPoint) -> CGPoint {
        CGPoint(x: point.x * scale, y: point.y * scale)
    }

    /// The rectangle of the tool's layer where an upright device rectangle is drawn.
    func layerRect(forUpright rect: CGRect) -> CGRect {
        CGRect(x: rect.minX * scale, y: rect.minY * scale, width: rect.width * scale, height: rect.height * scale)
    }
}

/// The device's current frame, read in upright device points. Made on demand from the surface
/// the mirror shows; reading copies only the pixels asked for.
struct FramePixels: @unchecked Sendable {
    let surface: IOSurface
    /// The display's native size in points.
    let displaySize: CGSize
    let orientation: DeviceOrientation
    let colorSpace: CGColorSpace

    private static let context = CIContext(options: [.cacheIntermediates: false])

    /// Surface pixels per device point.
    var pixelsPerPoint: CGFloat {
        displaySize.width > 0 ? CGFloat(surface.width) / displaySize.width : 1
    }

    /// The upright frame, or the part of it in `rect` (upright device points), at the device's
    /// full resolution: one image pixel per device pixel, top-left origin. Nil when `rect` is
    /// off the screen.
    func image(ofUpright rect: CGRect? = nil) -> CGImage? {
        let ppp = pixelsPerPoint
        let native = CIImage(ioSurface: surface)
        let upright = native.oriented(orientation.imageOrientationToUpright)
        // Move the turned image back to the origin; Core Image's y axis points up.
        let image = upright.transformed(by: CGAffineTransform(translationX: -upright.extent.minX, y: -upright.extent.minY))
        let height = image.extent.height
        var cropped = image.extent
        if let rect {
            let pixels = CGRect(x: rect.minX * ppp, y: rect.minY * ppp, width: rect.width * ppp, height: rect.height * ppp)
                .integral
            cropped = CGRect(x: pixels.minX, y: height - pixels.maxY, width: pixels.width, height: pixels.height)
                .intersection(image.extent)
        }
        guard !cropped.isNull, !cropped.isEmpty else { return nil }
        return Self.context.createCGImage(image, from: cropped, format: .RGBA8, colorSpace: colorSpace)
    }

    /// The colour of the device pixel under an upright device point, in the display's colour
    /// space. Nil off the screen.
    func color(atUpright point: CGPoint) -> NSColor? {
        let ppp = pixelsPerPoint
        let pixel = CGRect(x: (point.x * ppp).rounded(.down) / ppp, y: (point.y * ppp).rounded(.down) / ppp,
                           width: 1 / ppp, height: 1 / ppp)
        guard let image = image(ofUpright: pixel), image.width >= 1, image.height >= 1 else { return nil }
        var bytes = [UInt8](repeating: 0, count: 4)
        guard let context = CGContext(
            data: &bytes, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4, space: colorSpace,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return nil }
        context.draw(image, in: CGRect(x: 0, y: 0, width: 1, height: 1))
        let components = bytes.map { CGFloat($0) / 255 }
        guard let cgColor = CGColor(colorSpace: colorSpace, components: components) else { return nil }
        return NSColor(cgColor: cgColor)
    }
}

extension DeviceOrientation {
    /// The `CIImage` orientation that turns the native picture upright.
    var imageOrientationToUpright: CGImagePropertyOrientation {
        switch quarterTurnsToUpright {
        case 1: .right
        case 2: .down
        case 3: .left
        default: .up
        }
    }
}
