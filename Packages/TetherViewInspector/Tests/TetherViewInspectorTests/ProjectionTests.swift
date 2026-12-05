import CoreGraphics
import Foundation
import Testing

@testable import TetherViewInspector

@Suite struct ProjectionTests {
    let screen = CGSize(width: 400, height: 800)

    func projection(_ camera: CanvasCamera, view: CGSize = CGSize(width: 800, height: 1000), levels: ClosedRange<Int> = 0...3)
        -> CanvasProjection
    {
        CanvasProjection(camera: camera, contentSize: screen, viewSize: view, visibleLevels: levels)
    }

    func expectClose(_ a: CGPoint, _ b: CGPoint, sourceLocation: SourceLocation = #_sourceLocation) {
        #expect(abs(a.x - b.x) < 1e-6 && abs(a.y - b.y) < 1e-6, "\(a) is not \(b)", sourceLocation: sourceLocation)
    }

    @Test func flatCameraOnlyScalesAndMoves() {
        var camera = CanvasCamera.flat
        camera.zoom = 2
        camera.pan = CGPoint(x: 10, y: -20)
        let projection = projection(camera)
        for level in 0...3 {
            let t = projection.transform(forLevel: level)
            #expect(t.a == 2 && t.d == 2 && t.b == 0 && t.c == 0)
            // The screen's centre lands on the view's centre plus the pan, whatever the level.
            expectClose(CGPoint(x: 200, y: 400).applying(t), CGPoint(x: 410, y: 480))
        }
        let item = CanvasItem(id: "a", frame: CGRect(x: 0, y: 0, width: 400, height: 800), level: 1, drawOrder: 0)
        let quad = projection.quad(for: item)
        expectClose(quad[0], CGPoint(x: 10, y: -320))
        expectClose(quad[2], CGPoint(x: 810, y: 1280))
    }

    @Test func turningSpreadsLevelsApart() {
        let projection = projection(CanvasCamera(yaw: 0.5, pitch: 0, spacing: 20))
        let centre = CGPoint(x: 200, y: 400)
        let low = centre.applying(projection.transform(forLevel: 0))
        let high = centre.applying(projection.transform(forLevel: 3))
        // Positive yaw moves front levels to the right; no pitch keeps them level.
        #expect(high.x > low.x)
        #expect(abs(high.y - low.y) < 1e-6)
        #expect(abs((high.x - low.x) - 3 * 20 * sin(0.5)) < 1e-6)
    }

    @Test func paintersOrderIsByLevelThenDrawOrder() {
        let items = [
            CanvasItem(id: "c", frame: .zero, level: 2, drawOrder: 1),
            CanvasItem(id: "a", frame: .zero, level: 0, drawOrder: 0),
            CanvasItem(id: "d", frame: .zero, level: 1, drawOrder: 5),
            CanvasItem(id: "b", frame: .zero, level: 1, drawOrder: 2),
            CanvasItem(id: "out", frame: .zero, level: 9, drawOrder: 3),
        ]
        let order = projection(.exploded).paintersOrder(items).map(\.id)
        #expect(order == ["a", "b", "d", "c"])
        // Seen from behind, the far side comes first.
        let behind = projection(CanvasCamera(yaw: .pi * 0.9, pitch: 0, spacing: 20)).paintersOrder(items).map(\.id)
        #expect(behind == ["c", "b", "d", "a"])
    }

    @Test func hitTestingFindsTheFrontMostDrawnItem() {
        let items = [
            CanvasItem(id: "back", frame: CGRect(x: 0, y: 0, width: 400, height: 800), level: 0, drawOrder: 0),
            CanvasItem(id: "card", frame: CGRect(x: 50, y: 50, width: 200, height: 200), level: 1, drawOrder: 1),
            CanvasItem(id: "label", frame: CGRect(x: 60, y: 60, width: 100, height: 20), level: 2, drawOrder: 2),
        ]
        let projection = projection(.flat)
        let t = projection.transform(forLevel: 0)
        #expect(projection.hitTest(CGPoint(x: 70, y: 70).applying(t), in: items)?.id == "label")
        #expect(projection.hitTest(CGPoint(x: 200, y: 200).applying(t), in: items)?.id == "card")
        #expect(projection.hitTest(CGPoint(x: 300, y: 600).applying(t), in: items)?.id == "back")
        #expect(projection.hitTest(CGPoint(x: -10, y: -10).applying(t), in: items) == nil)

        // Levels outside the range are not drawn and cannot be clicked.
        let lower = self.projection(.flat, levels: 0...1)
        #expect(lower.hitTest(CGPoint(x: 70, y: 70).applying(lower.transform(forLevel: 0)), in: items)?.id == "card")

        // Hidden nodes are left out of the scene by the model, so they are never hit; with
        // hidden views shown they are hit like any other.
        let shown = items + [CanvasItem(id: "hidden", frame: CGRect(x: 60, y: 60, width: 100, height: 20), level: 3, drawOrder: 3, isHidden: true)]
        #expect(projection.hitTest(CGPoint(x: 70, y: 70).applying(t), in: shown)?.id == "hidden")
    }

    @Test func hitTestingFollowsTheTurnedPlanes() {
        let items = [
            CanvasItem(id: "back", frame: CGRect(x: 0, y: 0, width: 400, height: 800), level: 0, drawOrder: 0),
            CanvasItem(id: "front", frame: CGRect(x: 100, y: 100, width: 100, height: 100), level: 3, drawOrder: 1),
        ]
        let projection = projection(CanvasCamera(yaw: -0.6, pitch: 0.2, spacing: 40))
        let onFront = CGPoint(x: 150, y: 150).applying(projection.transform(forLevel: 3))
        #expect(projection.hitTest(onFront, in: items)?.id == "front")
        // The same screen point on the back plane is elsewhere in the view.
        let onBack = CGPoint(x: 150, y: 150).applying(projection.transform(forLevel: 0))
        #expect(projection.hitTest(onBack, in: items)?.id == "back")
    }

    @Test func fittingPutsTheStackInsideTheViewWithAMargin() {
        let items = (0...3).map {
            CanvasItem(id: "\($0)", frame: CGRect(x: 0, y: 0, width: 400, height: 800), level: $0, drawOrder: $0)
        }
        let view = CGSize(width: 600, height: 500)
        for camera in [CanvasCamera.flat, .exploded, CanvasCamera(yaw: 0.9, pitch: -0.4, spacing: 60, zoom: 7, pan: CGPoint(x: 300, y: 9))] {
            var fitted = projection(camera, view: view)
            fitted.camera = fitted.fitted(items, margin: 32)
            let box = fitted.bounds(of: items)
            #expect(box.minX >= 32 - 1e-6 && box.minY >= 32 - 1e-6)
            #expect(box.maxX <= view.width - 32 + 1e-6 && box.maxY <= view.height - 32 + 1e-6)
            // It fills the view in at least one direction, centred.
            let fillsWidth = abs(box.width - (view.width - 64)) < 1e-6
            let fillsHeight = abs(box.height - (view.height - 64)) < 1e-6
            #expect(fillsWidth || fillsHeight)
            #expect(abs(box.midX - view.width / 2) < 1e-6 && abs(box.midY - view.height / 2) < 1e-6)
            // Angles and spread are kept.
            #expect(fitted.camera.yaw == camera.yaw && fitted.camera.spacing == camera.spacing)
        }
    }

    @Test func zoomingKeepsTheAnchorStill() {
        let projection = projection(CanvasCamera(yaw: 0, pitch: 0, spacing: 0, zoom: 1, pan: CGPoint(x: 5, y: 7)))
        let anchor = CGPoint(x: 100, y: 300)
        let point = anchor.applying(projection.transform(forLevel: 0).inverted())
        var zoomed = projection
        zoomed.camera = projection.zoomed(to: 3, keeping: anchor)
        #expect(zoomed.camera.zoom == 3)
        expectClose(point.applying(zoomed.transform(forLevel: 0)), anchor)
    }

    @Test func camerasStayInRange() {
        let wild = CanvasCamera(yaw: 7, pitch: 3, spacing: 500, zoom: 100).clamped()
        #expect(wild.pitch == CanvasCamera.pitchLimit)
        #expect(wild.zoom == CanvasCamera.zoomRange.upperBound)
        #expect(wild.spacing == CanvasCamera.spacingRange.upperBound)
        #expect(abs(wild.yaw) <= .pi)
        #expect(CanvasCamera.flat.isFlat)
        #expect(!CanvasCamera.exploded.isFlat)
        let halfway = CanvasCamera.flat.interpolated(to: CanvasCamera(yaw: 1, pitch: 0.5, spacing: 20, zoom: 3), 0.5)
        #expect(halfway == CanvasCamera(yaw: 0.5, pitch: 0.25, spacing: 10, zoom: 2))
    }
}
