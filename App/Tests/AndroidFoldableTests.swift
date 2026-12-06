import AppKit
import CoreGraphics
import QuartzCore
import Testing
import TetherCore
@testable import Tether

/// Android foldable frames and vertical 3D hinge bending (Pixel 9 Pro Fold, Galaxy Z Fold,
/// 7.6" Book Foldable, and clamshell Flip phones).
struct AndroidFoldableFrameTests {
    private let pixelFold = DeviceDescriptor(
        id: "PFOLD", name: "Pixel 9 Pro Fold", kind: .emulator, platform: .android, osVersion: "15",
        modelName: "Pixel 9 Pro Fold", modelIdentifier: "pixel_9_pro_fold", state: .booted,
        backendID: "android-emulator", formFactor: .foldable
    )
    private let galaxyFlip = DeviceDescriptor(
        id: "ZFLIP", name: "Galaxy Z Flip6", kind: .physical, platform: .android, osVersion: "15",
        modelName: "Samsung Galaxy Z Flip6", modelIdentifier: "b6q", state: .booted,
        backendID: "android-physical", formFactor: .flip
    )
    private let innerSize = CGSize(width: 791, height: 820)
    private let coverSize = CGSize(width: 411, height: 923)

    @Test func bookFoldableFramesDrawAndHaveVerticalCrease() throws {
        #expect(DeviceShapeCatalog.isFoldable(pixelFold))
        #expect(!DeviceShapeCatalog.isAppleFoldable(pixelFold))
        #expect(DeviceShapeCatalog.listFamily(for: pixelFold) == .androidFoldableCover)

        let inner = DeviceShapeCatalog.shape(for: pixelFold, screenSize: innerSize)
        #expect(inner.family == .androidFoldableInner)
        #expect(inner.hinge == .verticalCrease)
        #expect(inner.hinge?.foldAxis == .vertical)

        let cover = DeviceShapeCatalog.shape(for: pixelFold, screenSize: coverSize)
        #expect(cover.family == .androidFoldableCover)
        if case .spine = cover.hinge {
            // Expected left spine
        } else {
            Issue.record("Expected left spine on closed book foldable")
        }

        // Offscreen rendering produces artwork for both dark and light modes.
        for (shape, size) in [(cover, coverSize), (inner, innerSize)] {
            let art = try #require(DeviceFrameRenderer.artwork(
                shape: shape, displaySize: size,
                screenPixelSize: CGSize(width: size.width * 2, height: size.height * 2),
                dark: true, colorSpace: CGColorSpace(name: CGColorSpace.sRGB)!
            ))
            #expect(art.image.width > Int(size.width * 2))
            #expect(art.image.height > Int(size.height * 2))
            #expect(DeviceFrameLayers.hingePath(MirrorGeometry(
                displaySize: size, shape: shape, bounds: CGRect(x: 0, y: 0, width: 900, height: 1100), zoom: .fit
            )) != nil)
        }
    }

    @Test func flipFoldableHasTopSpineWhenClosedAndHorizontalCreaseWhenOpen() {
        #expect(DeviceShapeCatalog.isFoldable(galaxyFlip))
        #expect(DeviceShapeCatalog.listFamily(for: galaxyFlip) == .androidFlipCover)
        let closed = DeviceShapeCatalog.shape(for: galaxyFlip, screenSize: CGSize(width: 400, height: 420))
        #expect(closed.family == .androidFlipCover)
        if case .topSpine = closed.hinge {
            // Expected top spine
        } else {
            Issue.record("Expected top spine on closed flip foldable")
        }
        let open = DeviceShapeCatalog.shape(for: galaxyFlip, screenSize: CGSize(width: 411, height: 1006))
        #expect(open.family == .androidFlipInner)
        #expect(open.hinge == .crease)
    }

    @Test func verticalHingeBendProjectsAndRoundTripsClicks() throws {
        let shape = DeviceShape.make(.androidFoldableInner, screenSize: innerSize)
        let geometry = MirrorGeometry(
            displaySize: innerSize, shape: shape, orientation: .portrait,
            bounds: CGRect(x: 0, y: 0, width: 1000, height: 1000), hingeAngle: 110
        )
        let bend = try #require(geometry.bend)
        #expect(bend.axis == .vertical)
        #expect(abs(bend.hingePosition - geometry.screenInCanvas.midX) < 0.01)

        // Outer vertical edges look taller than the vertical hinge crease.
        let canvas = geometry.canvasSize
        let outerHeight = bend.projectedPoint(forFlat: CGPoint(x: 0, y: canvas.height)).y
            - bend.projectedPoint(forFlat: CGPoint(x: 0, y: 0)).y
        let hingeHeight = bend.projectedPoint(forFlat: CGPoint(x: bend.hingePosition, y: canvas.height)).y
            - bend.projectedPoint(forFlat: CGPoint(x: bend.hingePosition, y: 0)).y
        #expect(outerHeight > hingeHeight)

        // Clicks on left and right halves round-trip cleanly.
        for point in [
            CGPoint(x: 80, y: 120), CGPoint(x: 340, y: 410),
            CGPoint(x: 450, y: 410), CGPoint(x: 720, y: 740),
        ] {
            let view = geometry.viewPoint(forDisplayPoint: point)
            let hit = try #require(geometry.displayPoint(for: view))
            #expect(abs(hit.x - point.x) < 0.05 && abs(hit.y - point.y) < 0.05)
        }
    }

    @MainActor
    @Test func verticalHingeBendLayersAgreeWithProjectionMaths() throws {
        let shape = DeviceShape.make(.androidFoldableInner, screenSize: innerSize)
        let geometry = MirrorGeometry(
            displaySize: innerSize, shape: shape, orientation: .portrait,
            bounds: CGRect(x: 0, y: 0, width: 1000, height: 1000), hingeAngle: 110
        )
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

        let screen = geometry.screenInCanvas
        // touchesLayers[0] is the left half, touchesLayers[1] is the right half.
        for (layer, point) in [
            (rig.touchesLayers[0], CGPoint(x: 100, y: 150)),
            (rig.touchesLayers[0], CGPoint(x: 350, y: 650)),
            (rig.touchesLayers[1], CGPoint(x: 450, y: 150)),
            (rig.touchesLayers[1], CGPoint(x: 700, y: 650)),
        ] {
            let drawn = container.convert(CGPoint(x: point.x * s, y: point.y * s), from: layer)
            let flat = CGPoint(x: screen.minX + point.x, y: screen.minY + point.y)
            let expected = bend.projectedPoint(forFlat: flat)
            #expect(
                abs(drawn.x - expected.x * s) < 0.5 && abs(drawn.y - expected.y * s) < 0.5,
                "\(point): layers \(drawn), maths \(CGPoint(x: expected.x * s, y: expected.y * s))"
            )
        }
    }
}
