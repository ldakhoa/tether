import AppKit
import CoreGraphics
import Foundation
import Testing

@testable import TetherViewInspector

/// What the app clips away: nodes are drawn cut to the screen and to every ancestor that clips
/// its content, and nodes wholly outside are left off the canvas (and dimmed in the outline)
/// unless Show Clipped Content is on.
@MainActor @Suite struct ClippingTests {
    /// A window with a scroll view (clipping, scrolled down by 100) whose content runs past the
    /// screen's bottom, a row scrolled off the top, a view hanging past a parent that does not
    /// clip, a view off the screen's right edge, and an empty view.
    static func scrolled() -> ViewSnapshot {
        ViewSnapshot(
            appName: "App", screenSize: CGSize(width: 400, height: 800), scale: 3, captureDate: Date(),
            roots: [
                ViewSnapshotNode(
                    id: "window", className: "UIWindow", kind: .window, frame: CGRect(x: 0, y: 0, width: 400, height: 800),
                    drawsContent: false,
                    children: [
                        ViewSnapshotNode(
                            id: "scroll", className: "UIScrollView", kind: .scrollView,
                            frame: CGRect(x: 0, y: 100, width: 400, height: 600), boundsOrigin: CGPoint(x: 0, y: 100),
                            clipsToBounds: true, drawsContent: false,
                            children: [
                                ViewSnapshotNode(
                                    id: "offTop", className: "UILabel", kind: .label,
                                    frame: CGRect(x: 0, y: 0, width: 400, height: 50)),
                                ViewSnapshotNode(
                                    id: "content", className: "UIView", frame: CGRect(x: 0, y: 50, width: 400, height: 2000),
                                    children: [
                                        ViewSnapshotNode(
                                            id: "deep", className: "UILabel", kind: .label,
                                            frame: CGRect(x: 0, y: 1500, width: 400, height: 50)),
                                        ViewSnapshotNode(id: "empty", className: "UIView", frame: CGRect(x: 0, y: 1500, width: 0, height: 0)),
                                    ]),
                            ]),
                        ViewSnapshotNode(
                            id: "loose", className: "UIView", frame: CGRect(x: 300, y: 720, width: 50, height: 50),
                            children: [
                                ViewSnapshotNode(
                                    id: "hanging", className: "UILabel", kind: .label,
                                    frame: CGRect(x: 40, y: 0, width: 100, height: 20)),
                            ]),
                        ViewSnapshotNode(
                            id: "offRight", className: "UILabel", kind: .label,
                            frame: CGRect(x: 420, y: 10, width: 100, height: 20)),
                    ])
            ])
    }

    @Test func nodesAreCutToTheirClippingAncestorsAndTheScreen() throws {
        let snapshot = Self.scrolled()
        func node(_ id: String) throws -> ViewSnapshotNode { try #require(snapshot.node(id: id)) }
        // The scroll view shows 100…700; its content starts at 100 + 50 - 100 = 50.
        #expect(try node("content").screenFrame == CGRect(x: 0, y: 50, width: 400, height: 2000))
        #expect(try node("content").visibleFrame == CGRect(x: 0, y: 100, width: 400, height: 600))
        #expect(try node("content").isClipped == false)
        // Scrolled off the top, and far below the scroll view's bottom.
        #expect(try node("offTop").isClipped)
        #expect(try node("deep").isClipped)
        #expect(try node("deep").visibleFrame == .zero)
        // Something of no size is never clipped.
        #expect(try node("empty").isClipped == false)
        // A parent that does not clip lets a child hang past it, as far as the screen's edge.
        #expect(try node("hanging").isClipped == false)
        #expect(try node("hanging").visibleFrame == CGRect(x: 340, y: 720, width: 60, height: 20))
        #expect(try node("offRight").isClipped)
        #expect(try node("window").isClipped == false)
    }

    @Test func clippedNodesPushNothingUpInTheSnapshot() throws {
        let snapshot = Self.scrolled()
        // The window and the scroll view draw nothing; the content draws, so what it holds is
        // one above it.
        #expect(snapshot.node(id: "content")?.level == 0)
        #expect(snapshot.node(id: "deep")?.level == 1)
        // Off the screen's right edge, so it overlaps nothing it could be pushed above.
        #expect(snapshot.node(id: "offRight")?.level == 0)
    }

    @Test func theCanvasLeavesClippedContentOutUnlessAsked() async throws {
        let model = ViewInspectorModel(source: FixedSnapshotSource(snapshot: Self.scrolled()), deviceName: "Test iPhone")
        model.animatesCamera = false
        await model.load()
        #expect(model.showsClippedContent == false)
        let ids = Set(model.scene.map(\.id))
        #expect(!ids.contains("deep") && !ids.contains("offTop") && !ids.contains("offRight"))
        let content = try #require(model.scene.first { $0.id == "content" })
        #expect(content.frame == CGRect(x: 0, y: 100, width: 400, height: 600))
        #expect(content.fullFrame == CGRect(x: 0, y: 50, width: 400, height: 2000))
        #expect(content.contentsRect == CGRect(x: 0, y: 0.025, width: 1, height: 0.3))
        // Dimmed in the outline, like hidden views.
        model.expandedIDs = Set(Self.scrolled().nodes.map(\.id))
        #expect(model.rows.first { $0.id == "deep" }?.isHidden == true)
        #expect(model.rows.first { $0.id == "content" }?.isHidden == false)

        model.showsClippedContent = true
        #expect(Set(model.scene.map(\.id)).isSuperset(of: ["deep", "offTop", "offRight"]))
        let whole = try #require(model.scene.first { $0.id == "content" })
        #expect(whole.frame == whole.fullFrame)
        #expect(whole.contentsRect == CGRect(x: 0, y: 0, width: 1, height: 1))
        model.stop()
    }

    @Test func aFocusedClippedNodeIsDrawnWhole() async throws {
        let model = ViewInspectorModel(source: FixedSnapshotSource(snapshot: Self.scrolled()), deviceName: "Test iPhone")
        model.animatesCamera = false
        await model.load()
        model.focus(on: "deep")
        #expect(model.scene.map(\.id) == ["deep"])
        #expect(model.scene.first?.frame == CGRect(x: 0, y: 1550, width: 400, height: 50))
        model.stop()
    }

    /// A clipped node shows the visible part of its image, the right way up: an image red on its
    /// top half and blue on its bottom half, cut to its top half, draws red only.
    @Test func aClippedImageShowsItsVisiblePart() throws {
        let image = try #require(Self.twoColourImage())
        let canvas = LayerCanvasView(frame: CGRect(x: 0, y: 0, width: 200, height: 200))
        let item = CanvasItem(
            id: "a", frame: CGRect(x: 0, y: 0, width: 100, height: 50),
            fullFrame: CGRect(x: 0, y: 0, width: 100, height: 100), level: 0, drawOrder: 0)
        canvas.setCamera(CanvasCamera(yaw: 0, pitch: 0, spacing: 0, zoom: 1), animated: false)
        canvas.update(
            content: .init(items: [item], contentSize: CGSize(width: 100, height: 100)), images: ["a": image],
            imageGeneration: 1, visibleLevels: 0...0, selectedID: nil, hoveredID: nil)
        let rendered = try #require(canvas.renderedImage(scale: 1))
        let bitmap = NSBitmapImageRep(cgImage: rendered)
        // The content's 100 × 100 is centred in the 200 × 200 canvas: it starts at (50, 50).
        let top = try #require(bitmap.colorAt(x: 100, y: 60)?.usingColorSpace(.sRGB))
        let middle = try #require(bitmap.colorAt(x: 100, y: 90)?.usingColorSpace(.sRGB))
        let below = try #require(bitmap.colorAt(x: 100, y: 120)?.usingColorSpace(.sRGB))
        #expect(top.redComponent > 0.8 && top.blueComponent < 0.2, "\(top)")
        #expect(middle.redComponent > 0.8 && middle.blueComponent < 0.2, "\(middle)")
        // Below the cut is the canvas's background, light or dark with the system's appearance,
        // never the image's blue half.
        #expect(!(below.blueComponent > 0.8 && below.redComponent < 0.2), "\(below)")
    }

    @Test func aGroupedChildKeepsItsPlacementAndCropAndHitsTheGroup() throws {
        let image = try #require(Self.twoColourImage())
        let canvas = LayerCanvasView(frame: CGRect(x: 0, y: 0, width: 200, height: 200))
        var group = CanvasItem(id: "group", frame: CGRect(x: 0, y: 0, width: 100, height: 100), level: 0, drawOrder: 0)
        group.fragments = [CanvasFragment(
            id: "child", frame: CGRect(x: 10, y: 15, width: 30, height: 25),
            contentsRect: CGRect(x: 0, y: 0, width: 1, height: 0.5), isDimmed: false)]
        canvas.setCamera(.flat, animated: false)
        canvas.update(
            content: .init(items: [group], contentSize: CGSize(width: 100, height: 100)), images: ["child": image],
            imageGeneration: 1, visibleLevels: 0...0, selectedID: nil, hoveredID: nil)

        let bitmap = NSBitmapImageRep(cgImage: try #require(canvas.renderedImage(scale: 1)))
        let red = try #require(bitmap.colorAt(x: 75, y: 75)?.usingColorSpace(.sRGB))
        let outside = try #require(bitmap.colorAt(x: 75, y: 100)?.usingColorSpace(.sRGB))
        #expect(red.redComponent > 0.8 && red.blueComponent < 0.2, "\(red)")
        #expect(abs(outside.redComponent - outside.blueComponent) < 0.1, "\(outside)")
        #expect(canvas.node(at: CGPoint(x: 75, y: 75)) == "group")
    }

    @Test func aPerspectiveLayerDrawsAndHitsItsProjectedPixels() throws {
        let image = try #require(Self.twoColourImage())
        let canvas = LayerCanvasView(frame: CGRect(x: 0, y: 0, width: 240, height: 220))
        let frame = CGRect(x: 18, y: 23, width: 80, height: 60)
        let item = CanvasItem(id: "view", frame: frame, level: 2, drawOrder: 0)
        canvas.setCamera(CanvasCamera(yaw: -0.62, pitch: 0.28, spacing: 20), animated: false)
        canvas.update(
            content: .init(items: [item], contentSize: CGSize(width: 110, height: 100)), images: [item.id: image],
            imageGeneration: 1, visibleLevels: 0...2, selectedID: nil, hoveredID: nil)

        let bitmap = NSBitmapImageRep(cgImage: try #require(canvas.renderedImage(scale: 1)))
        let top = try #require(canvas.projection.project(CGPoint(x: frame.midX, y: frame.minY + 12), onLevel: item.level))
        let bottom = try #require(canvas.projection.project(CGPoint(x: frame.midX, y: frame.maxY - 12), onLevel: item.level))
        let red = try #require(bitmap.colorAt(x: Int(top.x), y: Int(top.y))?.usingColorSpace(.sRGB))
        let blue = try #require(bitmap.colorAt(x: Int(bottom.x), y: Int(bottom.y))?.usingColorSpace(.sRGB))
        #expect(red.redComponent > 0.8 && red.blueComponent < 0.2)
        #expect(blue.blueComponent > 0.8 && blue.redComponent < 0.2)
        #expect(canvas.node(at: top) == item.id && canvas.node(at: bottom) == item.id)

        let root = try #require(canvas.layer)
        let liveLayer = try #require(root.sublayers?.first?.sublayers?.first)
        let converted = root.convert(CGPoint(x: frame.width / 2, y: 12), from: liveLayer)
        #expect(hypot(converted.x - top.x, converted.y - top.y) < 0.01)
    }

    /// 10 × 10 pixels: the top five rows red, the bottom five blue.
    static func twoColourImage() -> CGImage? {
        var pixels = [UInt8](repeating: 0, count: 10 * 10 * 4)
        for row in 0..<10 {
            for column in 0..<10 {
                let offset = (row * 10 + column) * 4
                pixels[offset] = row < 5 ? 255 : 0
                pixels[offset + 2] = row < 5 ? 0 : 255
                pixels[offset + 3] = 255
            }
        }
        guard let provider = CGDataProvider(data: Data(pixels) as CFData) else { return nil }
        return CGImage(
            width: 10, height: 10, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: 40,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue),
            provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
    }
}
