import AppKit
import Foundation
import Metal
import QuartzCore
import Testing
import TetherCore
import TetherCoreTesting
@testable import Tether

private let foldable = DeviceDescriptor(
    id: "DUO", name: "TetherTest-Duo", kind: .simulator, platform: .iOS, osVersion: "27.1",
    modelName: "iPhone Duo", modelIdentifier: "iPhone19,4", state: .booted, backendID: "test")
private let innerScreen = CGSize(width: 669, height: 951)
private let innerShape = DeviceShape.make(.foldableInner, screenSize: innerScreen)
private let innerCanvas = MirrorGeometry.canvasLayout(displaySize: innerScreen, shape: innerShape)

/// An open iPhone Duo drawn bent at its hinge: the maths, without layers.
struct HingeBendTests {
    private func bend(_ angle: Double?) -> HingeBend? {
        HingeBend(hingeAngle: angle, canvasSize: innerCanvas.canvas, hingePosition: innerCanvas.screen.midY, axis: .horizontal)
    }

    private func close(_ a: CGPoint?, _ b: CGPoint, tolerance: CGFloat = 0.01) -> Bool {
        guard let a else { return false }
        return abs(a.x - b.x) <= tolerance && abs(a.y - b.y) <= tolerance
    }

    @Test func openedFlatThereIsNothingToBend() throws {
        #expect(bend(180) == nil)
        #expect(bend(nil) == nil)
        #expect(bend(.nan) == nil)
        let bounds = CGRect(x: 0, y: 0, width: 1200, height: 900)
        let flat = MirrorGeometry(displaySize: innerScreen, shape: innerShape, orientation: .landscapeRight, bounds: bounds)
        let open = MirrorGeometry(displaySize: innerScreen, shape: innerShape, orientation: .landscapeRight, bounds: bounds,
                                  hingeAngle: 180)
        #expect(open == flat)
        #expect(open.bend == nil)
        // Nearly flat is drawn nearly as flat.
        let nearly = try #require(bend(179.9))
        for point in [CGPoint(x: 30, y: 40), CGPoint(x: 600, y: 900)] {
            #expect(close(nearly.projectedPoint(forFlat: point), point, tolerance: 0.5))
        }
    }

    @Test func theHalvesMirrorEachOther() throws {
        let half = try #require(bend(130))
        #expect(abs(half.halfTurn - (1 - 130.0 / 180) * HingeBend.closedHalfTurn * .pi / 180) < 0.0001)
        let center = CGPoint(x: innerCanvas.canvas.width / 2, y: innerCanvas.canvas.height / 2)
        // The Duo's bezels are even, so its hinge is the canvas's middle.
        #expect(abs(half.hingePosition - center.y) < 0.0001)
        for offset in [CGFloat(10), 200, 470] {
            let upper = half.projectedPoint(forFlat: CGPoint(x: 100, y: half.hingePosition - offset))
            let lower = half.projectedPoint(forFlat: CGPoint(x: 100, y: half.hingePosition + offset))
            #expect(abs(upper.x - lower.x) < 0.0001)
            #expect(abs((center.y - upper.y) - (lower.y - center.y)) < 0.0001)
        }
        #expect(CATransform3DEqualToTransform(half.upperHalfTransform, CATransform3DMakeRotation(-half.halfTurn, 1, 0, 0)))
        #expect(CATransform3DEqualToTransform(half.lowerHalfTransform, CATransform3DMakeRotation(half.halfTurn, 1, 0, 0)))
    }

    @Test func theOuterEdgesComeCloserThanTheHinge() throws {
        let half = try #require(bend(130))
        let canvas = innerCanvas.canvas
        // Across the hinge direction (the outline's height once turned upright), the outer edges
        // are drawn longer than the hinge, a few percent as in Device Hub's drawing.
        let outer = half.projectedPoint(forFlat: CGPoint(x: canvas.width, y: 0)).x
            - half.projectedPoint(forFlat: CGPoint(x: 0, y: 0)).x
        let hinge = half.projectedPoint(forFlat: CGPoint(x: canvas.width, y: half.hingePosition)).x
            - half.projectedPoint(forFlat: CGPoint(x: 0, y: half.hingePosition)).x
        #expect(outer / hinge > 1.01 && outer / hinge < 1.05)
        // Closer still, the halves turn further and the V deepens.
        let right = try #require(bend(90))
        let rightOuter = right.projectedPoint(forFlat: CGPoint(x: canvas.width, y: 0)).x
            - right.projectedPoint(forFlat: CGPoint(x: 0, y: 0)).x
        let rightHinge = right.projectedPoint(forFlat: CGPoint(x: canvas.width, y: right.hingePosition)).x
            - right.projectedPoint(forFlat: CGPoint(x: 0, y: right.hingePosition)).x
        #expect(rightOuter / rightHinge > outer / hinge)
    }

    @Test(arguments: [20.0, 90, 130, 170])
    func theBentDrawingStaysInsideTheCanvas(angle: Double) throws {
        let bent = try #require(bend(angle))
        let canvas = CGRect(origin: .zero, size: innerCanvas.canvas)
        let inside = canvas.insetBy(dx: -0.001, dy: -0.001)
        for corner in [CGPoint.zero, CGPoint(x: canvas.maxX, y: 0), CGPoint(x: 0, y: canvas.maxY), CGPoint(x: canvas.maxX, y: canvas.maxY)] {
            #expect(inside.contains(bent.projectedPoint(forFlat: corner)))
        }
        #expect(bent.fitScale <= 1)
    }

    @Test func aClosedDeviceIsStillDrawnWide() throws {
        let closed = try #require(bend(0))
        #expect(abs(closed.halfTurn - HingeBend.closedHalfTurn * .pi / 180) < 0.0001)
        // Anything below closed is drawn closed.
        #expect(bend(-5) == closed)
        // The drawing never collapses to a line: each half is still seen at over half its flat height.
        let top = closed.projectedPoint(forFlat: CGPoint(x: 300, y: 0))
        let hinge = closed.projectedPoint(forFlat: CGPoint(x: 300, y: closed.hingePosition))
        #expect(hinge.y - top.y > closed.hingePosition / 2)
    }


    @Test func theLowerHalfFallsIntoShadowAsTheDeviceCloses() throws {
        // Half open, the device is evenly lit, as Device Hub draws it.
        #expect(try #require(bend(130)).shadowStrength == 0)
        #expect(try #require(bend(170)).shadowStrength == 0)
        let closing = try #require(bend(100)).shadowStrength
        #expect(closing > 0 && closing < 1)
        #expect(try #require(bend(70)).shadowStrength == 1)
        #expect(try #require(bend(0)).shadowStrength == 1)
    }

    @Test(arguments: [20.0, 90, 130])
    func projectingAndUnprojectingRoundTrips(angle: Double) throws {
        let bent = try #require(bend(angle))
        for point in [CGPoint(x: 5, y: 3), CGPoint(x: 350, y: 497), CGPoint(x: 700, y: 980), CGPoint(x: 120, y: 600),
                      CGPoint(x: 600, y: 200)] {
            #expect(close(bent.flatPoint(forProjected: bent.projectedPoint(forFlat: point)), point, tolerance: 0.001))
        }
    }

    @Test func aClickOnTheBentScreenReachesThePointDrawnThere() throws {
        // The open Duo is shown turned a quarter turn, hinge upright, as the session reports it.
        let geometry = MirrorGeometry(
            displaySize: innerScreen, shape: innerShape, orientation: .landscapeRight,
            bounds: CGRect(x: 0, y: 0, width: 1200, height: 900), hingeAngle: 130)
        #expect(geometry.bend != nil)
        // Points on both halves (above and below the native middle at y = 475.5), and near corners.
        for point in [CGPoint(x: 100, y: 100), CGPoint(x: 600, y: 300), CGPoint(x: 334, y: 470), CGPoint(x: 334, y: 481),
                      CGPoint(x: 50, y: 700), CGPoint(x: 640, y: 930)] {
            let view = geometry.viewPoint(forDisplayPoint: point)
            #expect(close(geometry.displayPoint(for: view), point, tolerance: 0.01))
        }
        // The middle of the screen is still its middle, and both halves are seen left and right
        // of the upright hinge.
        let middle = geometry.viewPoint(forDisplayPoint: CGPoint(x: innerScreen.width / 2, y: innerScreen.height / 2))
        #expect(abs(middle.x - geometry.bounds.midX) < 0.01 && abs(middle.y - geometry.bounds.midY) < 0.01)
        let upper = geometry.viewPoint(forDisplayPoint: CGPoint(x: 334, y: 100))
        let lower = geometry.viewPoint(forDisplayPoint: CGPoint(x: 334, y: 850))
        #expect(upper.x > middle.x && lower.x < middle.x)
    }

    @Test func pointsBesideTheBentDeviceAreOffTheScreen() throws {
        let bounds = CGRect(x: 0, y: 0, width: 1200, height: 900)
        let geometry = MirrorGeometry(displaySize: innerScreen, shape: innerShape, orientation: .landscapeRight,
                                      bounds: bounds, hingeAngle: 90)
        let flat = MirrorGeometry(displaySize: innerScreen, shape: innerShape, orientation: .landscapeRight, bounds: bounds)
        // Just inside the flat screen's top edge at the hinge, the bent device's V has left room.
        let notch = CGPoint(x: flat.screenViewRect.midX, y: flat.screenViewRect.minY + 2)
        #expect(flat.displayPoint(for: notch) != nil)
        #expect(geometry.displayPoint(for: notch) == nil)
        // Far away is still clamped to the screen's edge while dragging.
        let far = try #require(geometry.clampedDisplayPoint(for: CGPoint(x: -500, y: -500)))
        #expect(far.x >= 0 && far.x <= innerScreen.width && far.y >= 0 && far.y <= innerScreen.height)
    }

    @Test func theHomeGestureStartsBelowTheBentScreen() throws {
        let geometry = MirrorGeometry(
            displaySize: innerScreen, shape: innerShape, orientation: .landscapeRight,
            bounds: CGRect(x: 0, y: 0, width: 1200, height: 900), hingeAngle: 130)
        // The upright bottom edge of a device turned right is its native right edge.
        let edge = geometry.viewPoint(forDisplayPoint: CGPoint(x: innerScreen.width, y: 300))
        let start = try #require(geometry.homeGestureStart(at: CGPoint(x: edge.x, y: edge.y + 4)))
        #expect(abs(start.x - (innerScreen.width - 0.5)) < 0.01)
        #expect(abs(start.y - 300) < 2)
        #expect(geometry.homeGestureStart(at: CGPoint(x: edge.x, y: edge.y + 80)) == nil)
    }
}

/// The layers that draw the bend agree with the maths that maps the pointer.
@MainActor
struct HingeBendLayersTests {
    @Test func theLayersPutEachPointWhereTheMathsSays() throws {
        let geometry = MirrorGeometry(displaySize: innerScreen, shape: innerShape,
                                      bounds: CGRect(x: 0, y: 0, width: 800, height: 1100), hingeAngle: 130)
        let bend = try #require(geometry.bend)
        let s = geometry.scale
        let container = CALayer()
        container.bounds = CGRect(x: 0, y: 0, width: geometry.canvasSize.width * s, height: geometry.canvasSize.height * s)
        let rig = HingeBendLayers()
        container.addSublayer(rig.layer)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        rig.layout(geometry)
        rig.show(bend, animated: false)
        CATransaction.commit()
        // Touch layers are in display points times the scale, one per half.
        let screen = geometry.screenInCanvas
        for (layer, point) in [(rig.touchesLayers[0], CGPoint(x: 100, y: 100)), (rig.touchesLayers[0], CGPoint(x: 600, y: 420)),
                               (rig.touchesLayers[1], CGPoint(x: 100, y: 900)), (rig.touchesLayers[1], CGPoint(x: 500, y: 520))] {
            let drawn = container.convert(CGPoint(x: point.x * s, y: point.y * s), from: layer)
            let flat = CGPoint(x: screen.minX + point.x, y: screen.minY + point.y)
            let expected = bend.projectedPoint(forFlat: flat)
            #expect(abs(drawn.x - expected.x * s) < 0.5 && abs(drawn.y - expected.y * s) < 0.5,
                    "\(point): layers \(drawn), maths \(CGPoint(x: expected.x * s, y: expected.y * s))")
        }
    }
}

extension HingeBendLayersTests {
    @Test func aChangeOfAngleEasesInAndOut() throws {
        let geometry = MirrorGeometry(displaySize: innerScreen, shape: innerShape,
                                      bounds: CGRect(x: 0, y: 0, width: 800, height: 1100), hingeAngle: 130)
        let rig = HingeBendLayers()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        rig.layout(geometry)
        rig.show(geometry.bend, animated: false)
        CATransaction.commit()
        #expect(rig.layer.animation(forKey: "bend") == nil)
        #expect(!CATransform3DIsIdentity(rig.layer.transform))
        // Flattening shrinks back to full size over the animation's time.
        rig.show(nil, from: .bend(geometry.bend), animated: true)
        let animation = try #require(rig.layer.animation(forKey: "bend") as? CABasicAnimation)
        #expect(animation.duration == HingeBendLayers.animationDuration)
        #expect(animation.timingFunction == CAMediaTimingFunction(name: .easeInEaseOut))
        #expect(CATransform3DIsIdentity(rig.layer.transform))
    }
}

/// Pictures of the mirror drawing an open Duo at several hinge angles, for review against Device
/// Hub. Core Animation's own renderer draws them, perspective included (`CALayer.render(in:)`
/// leaves perspective out). Written only when `TETHER_SNAPSHOT_DIR` names a folder.
@MainActor
struct HingeBendSnapshotTests {
    private static let folder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"].map {
        URL(filePath: $0, directoryHint: .isDirectory)
    }

    @Test func theMirrorDrawsTheBentDevice() async throws {
        let size = CGSize(width: 1000, height: 760)
        var views: [(angle: Double, view: MirrorNSView, display: FakeDisplay)] = []
        for angle in [180.0, 150, 130, 100, 60, 0] {
            let view = MirrorNSView(frame: CGRect(origin: .zero, size: size))
            view.configure(MirrorNSView.Configuration(device: foldable, orientation: .landscapeRight, hingeAngle: angle))
            let display = FakeDisplay(pixelSize: CGSize(width: innerScreen.width * 3, height: innerScreen.height * 3), scale: 3)
            view.show(display)
            views.append((angle, view, display))
        }
        // The first frame reaches each view on a main-actor task.
        try await Task.sleep(for: .milliseconds(100))
        for (angle, view, _) in views {
            view.layout()
            let layer = try #require(view.layer)
            let image = try #require(Self.render(layer, size: size))
            // Just inside the flat body’s top edge beside the hinge mark: the bezel when flat, the
            // backdrop above the V when bent.
            let flat = MirrorGeometry(displaySize: innerScreen, shape: innerShape, orientation: .landscapeRight,
                                      bounds: CGRect(origin: .zero, size: size))
            let probe = CGPoint(x: size.width / 2 + 4, y: flat.canvasRect.minY + (innerShape.margin + 7) * flat.scale)
            let level = try #require(Self.gray(image, at: probe))
            if angle < 180 { #expect(level > 18, "angle \(angle): \(level)") } else { #expect(level < 15, "flat: \(level)") }
            let data = try #require(NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:]))
            #expect(data.count > 1000)
            view.stop()
            guard let folder = Self.folder else { continue }
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try data.write(to: folder.appending(path: "duo-hinge-\(Int(angle)).png"))
        }
    }

    /// Asked to open, a closed device is drawn open at once, its screen dark, without waiting
    /// for the simulator to light the inner display.
    @Test func aClosedDeviceAskedToOpenIsDrawnOpenAtOnce() async throws {
        let size = CGSize(width: 1000, height: 760)
        let coverScreen = CGSize(width: 466, height: 678)
        let window = NSWindow(contentRect: CGRect(origin: .zero, size: size), styleMask: [.borderless], backing: .buffered, defer: true)
        let view = MirrorNSView(frame: CGRect(origin: .zero, size: size))
        window.contentView = view
        view.configure(MirrorNSView.Configuration(device: foldable, orientation: .portrait, hingeAngle: 0))
        view.show(FakeDisplay(pixelSize: CGSize(width: coverScreen.width * 3, height: coverScreen.height * 3), scale: 3))
        try await Task.sleep(for: .milliseconds(100))
        view.layout()
        #expect(!view.isPreviewingOpening)
        // The closed device is drawn upright: taller than wide.
        let closedWidth = try #require(Self.widthOfDevice(in: view, size: size))

        // A few degrees is not open: the device stays on its cover display.
        view.configure(MirrorNSView.Configuration(device: foldable, orientation: .portrait, hingeAngle: 4, isFolding: true))
        #expect(!view.isPreviewingOpening)

        view.configure(MirrorNSView.Configuration(device: foldable, orientation: .portrait, hingeAngle: 180, isFolding: true))
        #expect(view.isPreviewingOpening)
        view.layout()
        let layer = try #require(view.layer)
        // It opens from the closed pose rather than turning from the cover's drawing.
        #expect(!(layer.sublayers ?? []).contains { $0.animation(forKey: "rotation") != nil })
        for sublayer in layer.sublayers ?? [] { Self.removeAnimations(in: sublayer) }
        let image = try #require(Self.render(layer, size: size))
        // The open device lies on its side, wider than the cover, and its screen is dark.
        let openWidth = try #require(Self.widthOfDevice(in: view, size: size))
        #expect(openWidth > closedWidth * 1.5, "closed \(closedWidth), open \(openWidth)")
        #expect(try #require(Self.gray(image, at: CGPoint(x: size.width / 2, y: size.height / 2))) < 8)
        if let folder = Self.folder {
            let data = try #require(NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:]))
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try data.write(to: folder.appending(path: "duo-opening.png"))
        }

        // The inner display takes over from the preview without a turn.
        view.configure(MirrorNSView.Configuration(device: foldable, orientation: .portrait, hingeAngle: 180))
        view.show(FakeDisplay(pixelSize: CGSize(width: innerScreen.width * 3, height: innerScreen.height * 3), scale: 3))
        #expect(!view.isPreviewingOpening)
        view.layout()
        #expect(!(layer.sublayers ?? []).contains { $0.animation(forKey: "rotation") != nil })
        #expect(abs(try #require(Self.widthOfDevice(in: view, size: size)) - openWidth) < 1)
        view.configure(MirrorNSView.Configuration(device: foldable, orientation: .landscapeRight, hingeAngle: 180))
        view.layout()
        #expect(!(layer.sublayers ?? []).contains { $0.animation(forKey: "rotation") != nil })
        #expect(abs(try #require(Self.widthOfDevice(in: view, size: size)) - openWidth) < 1)
        view.stop()
    }

    /// Asked to close again before the inner display came on, the device goes back to its cover.
    @Test func anOpeningCalledOffGoesBackToTheCover() async throws {
        let size = CGSize(width: 1000, height: 760)
        let view = MirrorNSView(frame: CGRect(origin: .zero, size: size))
        view.configure(MirrorNSView.Configuration(device: foldable, orientation: .portrait, hingeAngle: 0))
        view.show(FakeDisplay(pixelSize: CGSize(width: 466 * 3, height: 678 * 3), scale: 3))
        try await Task.sleep(for: .milliseconds(100))
        view.layout()
        let closedWidth = try #require(Self.widthOfDevice(in: view, size: size))
        view.configure(MirrorNSView.Configuration(device: foldable, orientation: .portrait, hingeAngle: 130, isFolding: true))
        #expect(view.isPreviewingOpening)
        view.configure(MirrorNSView.Configuration(device: foldable, orientation: .portrait, hingeAngle: 0, isFolding: true))
        #expect(!view.isPreviewingOpening)
        view.layout()
        #expect(abs(try #require(Self.widthOfDevice(in: view, size: size)) - closedWidth) < 1)
        view.stop()
    }

    /// A foldable is drawn at one scale open or closed, as in Device Hub: zoomed to fit, the
    /// closed device fits its open self, so it is smaller than the open one rather than zoomed to
    /// fill the view, and folding neither zooms nor resizes the window.
    @Test func foldingKeepsTheScale() async throws {
        let size = CGSize(width: 1000, height: 760)
        let view = MirrorNSView(frame: CGRect(origin: .zero, size: size))
        view.foldableModelSource = { nil }
        var scales: [CGFloat] = []
        view.onScaleChange = { scales.append($0) }
        view.configure(MirrorNSView.Configuration(device: foldable, orientation: .portrait, hingeAngle: 0))
        view.show(FakeDisplay(pixelSize: CGSize(width: 466 * 3, height: 678 * 3), scale: 3))
        try await Task.sleep(for: .milliseconds(100))
        view.layout()
        let open = MirrorGeometry(displaySize: innerScreen, shape: innerShape, orientation: .landscapeRight, bounds: CGRect(origin: .zero, size: size))
        let closed = try #require(scales.last)
        #expect(abs(closed - open.scale) < 1e-9, "closed \(closed), open \(open.scale)")
        // On its own the closed device would be drawn larger.
        let alone = MirrorGeometry(displaySize: CGSize(width: 466, height: 678), shape: DeviceShape.make(.foldableCover, screenSize: CGSize(width: 466, height: 678)),
                                   bounds: CGRect(origin: .zero, size: size))
        #expect(alone.scale > closed)

        view.configure(MirrorNSView.Configuration(device: foldable, orientation: .portrait, hingeAngle: 180, isFolding: true))
        view.layout()
        view.configure(MirrorNSView.Configuration(device: foldable, orientation: .landscapeRight, hingeAngle: 180))
        view.show(FakeDisplay(pixelSize: CGSize(width: innerScreen.width * 3, height: innerScreen.height * 3), scale: 3))
        view.layout()
        #expect(scales.allSatisfy { abs($0 - closed) < 1e-9 }, "\(scales)")
        view.stop()
    }

    /// How wide the screen is drawn, upright, in device points.
    private static func widthOfDevice(in view: MirrorNSView, size: CGSize) -> CGFloat? {
        view.drawnUprightDisplaySize?.width
    }

    private static func removeAnimations(in layer: CALayer) {
        layer.removeAllAnimations()
        for sublayer in layer.sublayers ?? [] { removeAnimations(in: sublayer) }
    }

    /// A foldable's screens differ by a quarter turn. Turning the device animates; changing
    /// screens during a fold does not.
    @Test(arguments: [false, true])
    func aFoldIsNotDrawnAsATurn(isFolding: Bool) async throws {
        #expect(try await isTurning(isFolding: isFolding, reducesMotion: false) == !isFolding)
    }

    /// With Reduce Motion on, a device that turns is drawn in its new orientation at once.
    @Test func aTurnIsNotAnimatedWithReduceMotion() async throws {
        #expect(try await !isTurning(isFolding: false, reducesMotion: true))
    }

    /// Whether the mirror animates a change of orientation.
    private func isTurning(isFolding: Bool, reducesMotion: Bool) async throws -> Bool {
        let size = CGSize(width: 1000, height: 760)
        let window = NSWindow(contentRect: CGRect(origin: .zero, size: size), styleMask: [.borderless], backing: .buffered, defer: true)
        let view = MirrorNSView(frame: CGRect(origin: .zero, size: size))
        window.contentView = view
        view.reducesMotion = { reducesMotion }
        view.configure(MirrorNSView.Configuration(device: foldable, orientation: .portrait))
        view.show(FakeDisplay(pixelSize: CGSize(width: innerScreen.width * 3, height: innerScreen.height * 3), scale: 3))
        try await Task.sleep(for: .milliseconds(100))
        view.layout()
        view.configure(MirrorNSView.Configuration(device: foldable, orientation: .landscapeRight, isFolding: isFolding))
        view.layout()
        let turning = (view.layer?.sublayers ?? []).contains { $0.animation(forKey: "rotation") != nil }
        view.stop()
        return turning
    }

    /// The grey level (0–255) of one pixel, counted from the top-left corner.
    private static func gray(_ image: CGImage, at point: CGPoint) -> Int? {
        var pixel = [UInt8](repeating: 0, count: 4)
        let drawn = pixel.withUnsafeMutableBytes { raw -> Bool in
            guard let context = CGContext(data: raw.baseAddress, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
                                          space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                          bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
            else { return false }
            context.draw(image, in: CGRect(x: -point.x, y: point.y + 1 - CGFloat(image.height),
                                           width: CGFloat(image.width), height: CGFloat(image.height)))
            return true
        }
        return drawn ? (Int(pixel[0]) + Int(pixel[1]) + Int(pixel[2])) / 3 : nil
    }

    /// Draws `layer` with `CARenderer` into a Metal texture, over the mirror's dark backdrop.
    private static func render(_ layer: CALayer, size: CGSize) -> CGImage? {
        guard let device = MTLCreateSystemDefaultDevice(), let queue = device.makeCommandQueue() else { return nil }
        let width = Int(size.width), height = Int(size.height)
        let descriptor = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .bgra8Unorm, width: width, height: height, mipmapped: false)
        descriptor.usage = [.renderTarget, .shaderRead]
        descriptor.storageMode = device.hasUnifiedMemory ? .shared : .managed
        guard let texture = device.makeTexture(descriptor: descriptor) else { return nil }
        let space = CGColorSpace(name: CGColorSpace.sRGB)!
        let renderer = CARenderer(mtlTexture: texture, options: [kCARendererMetalCommandQueue: queue, kCARendererColorSpace: space])
        renderer.layer = layer
        renderer.bounds = CGRect(origin: .zero, size: size)
        // The renderer draws what has been committed.
        CATransaction.flush()
        renderer.beginFrame(atTime: CACurrentMediaTime(), timeStamp: nil)
        renderer.addUpdate(renderer.bounds)
        renderer.render()
        renderer.endFrame()
        guard let buffer = queue.makeCommandBuffer() else { return nil }
        if texture.storageMode == .managed, let blit = buffer.makeBlitCommandEncoder() {
            blit.synchronize(resource: texture)
            blit.endEncoding()
        }
        buffer.commit()
        buffer.waitUntilCompleted()
        var bytes = [UInt8](repeating: 0, count: width * height * 4)
        texture.getBytes(&bytes, bytesPerRow: width * 4, from: MTLRegionMake2D(0, 0, width, height), mipmapLevel: 0)
        let info = CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue
        guard let picture = bytes.withUnsafeMutableBytes({ raw -> CGImage? in
            CGContext(data: raw.baseAddress, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
                      space: space, bitmapInfo: info)?.makeImage()
        }), let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                    space: space, bitmapInfo: info)
        else { return nil }
        context.setFillColor(gray: 0.13, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        context.draw(picture, in: CGRect(x: 0, y: 0, width: width, height: height))
        return context.makeImage()
    }
}
