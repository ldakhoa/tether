import AppKit
import Foundation
import Testing
import TetherLookin
import TetherLookinTesting

@testable import TetherViewInspector

/// How the canvas draws layers (pictures with faint edges, containers fainter, hover and
/// selection in the accent colour), the camera it opens with, sizes drawn outside their view,
/// and the inspector's group symbols.
@MainActor struct CanvasStyleTests {
    @Test func selectionOutranksHoverWhichOutranksTheResting() {
        typealias Canvas = LayerCanvasView
        for threeD in [false, true] {
            #expect(Canvas.style(selected: true, hovered: true, hasPicture: true, drawsContent: true, wireframe: false, threeD: threeD) == .selected)
            #expect(Canvas.style(selected: false, hovered: true, hasPicture: true, drawsContent: true, wireframe: true, threeD: threeD) == .hovered)
            #expect(Canvas.style(selected: false, hovered: false, hasPicture: false, drawsContent: false, wireframe: true, threeD: threeD) == .wireframe)
            #expect(Canvas.style(selected: false, hovered: false, hasPicture: true, drawsContent: true, wireframe: false, threeD: threeD) == .plain)
        }
    }

    /// In 3D a layer at rest has no border, a container included; flat, containers and pictures
    /// not yet loaded keep a faint hairline.
    @Test func aRestingLayerHasNoBorderIn3D() {
        typealias Canvas = LayerCanvasView
        #expect(Canvas.style(selected: false, hovered: false, hasPicture: false, drawsContent: true, wireframe: false, threeD: true) == .plain)
        #expect(Canvas.style(selected: false, hovered: false, hasPicture: true, drawsContent: false, wireframe: false, threeD: true) == .plain)
        #expect(Canvas.style(selected: false, hovered: false, hasPicture: false, drawsContent: true, wireframe: false, threeD: false) == .container)
        #expect(Canvas.style(selected: false, hovered: false, hasPicture: true, drawsContent: false, wireframe: false, threeD: false) == .container)
    }

    /// The canvas itself: in 3D only the hovered and selected layers have a border; wireframes
    /// draw every edge.
    @Test func theCanvasDrawsBordersOnlyOnHoverAndSelectionIn3D() {
        let canvas = LayerCanvasView(frame: CGRect(x: 0, y: 0, width: 400, height: 400))
        canvas.animatesChanges = false
        let items = [
            CanvasItem(id: "container", frame: CGRect(x: 0, y: 0, width: 100, height: 100), level: 0, drawOrder: 0, drawsContent: false),
            CanvasItem(id: "picture", frame: CGRect(x: 10, y: 10, width: 50, height: 50), level: 1, drawOrder: 1),
            CanvasItem(id: "hovered", frame: CGRect(x: 60, y: 60, width: 20, height: 20), level: 1, drawOrder: 2),
            CanvasItem(id: "selected", frame: CGRect(x: 10, y: 70, width: 20, height: 20), level: 1, drawOrder: 3),
        ]
        func show(wireframe: Bool) {
            canvas.update(
                content: .init(items: items, contentSize: CGSize(width: 100, height: 100), wireframeOnly: wireframe),
                images: [:], imageGeneration: wireframe ? 1 : 0, visibleLevels: 0...1, selectedID: "selected",
                hoveredID: "hovered")
        }
        canvas.setCamera(.exploded, animated: false)
        show(wireframe: false)
        #expect(canvas.borderWidth(of: "container") == 0)
        #expect(canvas.borderWidth(of: "picture") == 0)
        #expect((canvas.borderWidth(of: "hovered") ?? 0) > 0)
        #expect((canvas.borderWidth(of: "selected") ?? 0) > 0)
        show(wireframe: true)
        #expect((canvas.borderWidth(of: "container") ?? 0) > 0)
        #expect((canvas.borderWidth(of: "picture") ?? 0) > 0)
    }

    @Test func theSceneSaysWhichNodesAreContainers() async {
        let source = LookinSnapshotSource(service: Sample.service(), device: simulator, deviceName: "Test iPhone")
        let model = ViewInspectorModel(source: source, deviceName: "Test iPhone")
        await model.load()
        let scene = Dictionary(uniqueKeysWithValues: model.scene.map { ($0.id, $0) })
        let nodes = model.snapshot?.nodes ?? []
        #expect(!nodes.isEmpty)
        // Some of each: the sample has plain containers and views that draw.
        #expect(model.scene.contains { $0.drawsContent } && model.scene.contains { !$0.drawsContent })
        for node in nodes where scene[node.id] != nil {
            #expect(scene[node.id]?.drawsContent == node.drawsContent)
        }
        model.stop()
    }

    /// The default angle keeps the side edges close to vertical and shows the depth of the stack.
    @Test func theDefaultCameraShowsTheScreenUprightFromTheSide() throws {
        let camera = CanvasCamera.exploded
        #expect((25.0...35.0).contains(abs(camera.yaw) * 180 / .pi))
        #expect(abs(camera.pitch) <= 0.1)
        let projection = CanvasProjection(
            camera: camera, contentSize: CGSize(width: 402, height: 874), viewSize: CGSize(width: 600, height: 500),
            visibleLevels: 0...10)
        let frame = CGRect(origin: .zero, size: projection.contentSize)
        let quad = projection.quad(for: CanvasItem(id: "screen", frame: frame, level: 5, drawOrder: 0))
        try #require(quad.count == 4)
        #expect(abs((quad[3].x - quad[0].x) / (quad[3].y - quad[0].y)) < 0.04)
        #expect(quad[2].y - quad[1].y > quad[3].y - quad[0].y)
    }

    /// The demo, fitted at the canvas sizes the window can give it, sits inside the canvas with a
    /// margin and centred, in 3D and in 2D.
    @Test(arguments: [CGSize(width: 300, height: 380), CGSize(width: 560, height: 600), CGSize(width: 1200, height: 900)])
    func theDefaultCameraFitsTheDemoAtEverySize(size: CGSize) async {
        let model = ViewInspectorModel(source: ViewSnapshot.demoSource, deviceName: "Test iPhone")
        model.animatesCamera = false
        await model.load()
        for mode in ViewInspectorModel.CanvasMode.allCases {
            model.mode = mode
            model.canvasSize = size
            model.fitToView()
            let projection = CanvasProjection(
                camera: model.camera, contentSize: model.contentSize, viewSize: size, visibleLevels: model.levelRange,
                sceneBounds: CanvasProjection.screenBounds(of: model.scene))
            let box = projection.bounds(of: model.scene)
            #expect(box.minX >= 31 && box.minY >= 31, "\(mode) at \(size): \(box)")
            #expect(box.maxX <= size.width - 31 && box.maxY <= size.height - 31, "\(mode) at \(size): \(box)")
            #expect(abs(box.midX - size.width / 2) < 1 && abs(box.midY - size.height / 2) < 1)
            if mode == .threeD {
                #expect(model.camera.yaw == CanvasCamera.exploded.yaw && model.camera.pitch == CanvasCamera.exploded.pitch)
            }
        }
        model.stop()
    }

    @Test func aSizeIsDrawnOutsideItsViewWhenAskedTo() throws {
        let frame = CGRect(x: 16, y: 140, width: 120, height: 44)
        let width = try #require(
            ConstraintFigure(.init(first: .init(nodeID: "button", attribute: .width), label: "120"), frames: { _ in frame }, sizeGap: 10))
        #expect(width.start == CGPoint(x: 16, y: 194))
        #expect(width.end == CGPoint(x: 136, y: 194))
        // The label sits on the line, under the view rather than over what it shows.
        #expect(!frame.contains(width.labelPoint))
        let height = try #require(
            ConstraintFigure(.init(first: .init(nodeID: "button", attribute: .height), label: "44"), frames: { _ in frame }, sizeGap: 10))
        #expect(height.start == CGPoint(x: 146, y: 140))
        #expect(height.end == CGPoint(x: 146, y: 184))
    }

    @Test func eachInspectorGroupHasASymbol() {
        let expected: [(String, String)] = [
            ("Identity", "info.circle"), ("Layout", "ruler"), ("View", "eye"), ("Appearance", "paintpalette"),
            ("Label", "textformat"), ("Text Field", "character.cursor.ibeam"), ("Scroll View", "scroll"),
            ("Stack View", "square.stack"), ("Horizontal Constraints", "align.horizontal.left"),
            ("Constraints Not Deciding the Frame", "align.horizontal.left"), ("Hierarchy", "list.bullet.indent"),
            ("Something Custom", "list.bullet"),
        ]
        for (title, symbol) in expected {
            #expect(NodeInspector.systemImage(forSection: title) == symbol, "\(title)")
            #expect(NSImage(systemSymbolName: symbol, accessibilityDescription: nil) != nil, "\(symbol)")
        }
    }
}
