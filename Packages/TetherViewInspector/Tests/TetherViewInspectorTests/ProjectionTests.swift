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
            // The screen's centre lands on the view's centre plus the pan, whatever the level.
            #expect(projection.project(CGPoint(x: 200, y: 400), onLevel: level) == CGPoint(x: 410, y: 480))
            #expect(projection.unproject(CGPoint(x: 410, y: 480), onLevel: level) == CGPoint(x: 200, y: 400))
        }
        let item = CanvasItem(id: "a", frame: CGRect(x: 0, y: 0, width: 400, height: 800), level: 1, drawOrder: 0)
        let quad = projection.quad(for: item)
        expectClose(quad[0], CGPoint(x: 10, y: -320))
        expectClose(quad[2], CGPoint(x: 810, y: 1280))
    }

    @Test func turningSpreadsLevelsApart() throws {
        let projection = projection(CanvasCamera(yaw: 0.5, pitch: 0, spacing: 20))
        let centre = CGPoint(x: 200, y: 400)
        let low = try #require(projection.project(centre, onLevel: 0))
        let high = try #require(projection.project(centre, onLevel: 3))
        // Positive yaw moves front levels to the right; no pitch keeps them level.
        #expect(high.x > low.x)
        #expect(abs(high.y - low.y) < 1e-6)
    }

    @Test func perspectiveEnlargesNearerPlanesAndForeshortensTheFarEdge() throws {
        let projection = projection(CanvasCamera(yaw: 0.5, pitch: 0, spacing: 90))
        let frame = CGRect(origin: .zero, size: screen)
        let back = projection.quad(for: CanvasItem(id: "back", frame: frame, level: 0, drawOrder: 0))
        let front = projection.quad(for: CanvasItem(id: "front", frame: frame, level: 3, drawOrder: 1))
        try #require(back.count == 4 && front.count == 4)
        // The left edge is nearer when turned in this direction. Its height grows, and so
        // does the right edge when comparing the front plane to the back plane.
        #expect(front[3].y - front[0].y > front[2].y - front[1].y)
        #expect(front[2].y - front[1].y > back[2].y - back[1].y)
    }

    @Test func layerTransformsAndPointProjectionAgree() throws {
        let projection = projection(CanvasCamera(yaw: -0.6, pitch: 0.2, spacing: 40))
        let item = CanvasItem(id: "view", frame: CGRect(x: 90, y: 140, width: 180, height: 75), level: 2, drawOrder: 0)
        let transform = projection.planeTransform(for: item, origin: item.frame.origin).layerTransform
        let point = CGPoint(x: item.frame.width, y: item.frame.height)
        let weight = point.x * transform.m14 + point.y * transform.m24 + transform.m44
        let projected = CGPoint(
            x: (point.x * transform.m11 + point.y * transform.m21 + transform.m41) / weight,
            y: (point.x * transform.m12 + point.y * transform.m22 + transform.m42) / weight)
        let expected = try #require(projection.project(CGPoint(x: item.frame.maxX, y: item.frame.maxY), onLevel: item.level))
        expectClose(projected, expected)
        let original = try #require(projection.unproject(projected, onLevel: item.level))
        expectClose(original, CGPoint(x: item.frame.maxX, y: item.frame.maxY))
    }

    @Test func offscreenContentStaysInFrontOfTheCamera() throws {
        var projection = projection(CanvasCamera(yaw: 1.2, pitch: 0.8, spacing: 120), levels: 0...140)
        let frame = CGRect(x: -2300, y: -1800, width: 5000, height: 4200)
        let far = CanvasItem(id: "large", frame: frame, level: 140, drawOrder: 0)
        projection.sceneBounds = frame
        projection.levelOffsets = [far.id: 30]
        let corners = projection.quad(for: far)
        #expect(corners.count == 4 && corners.allSatisfy { $0.x.isFinite && $0.y.isFinite })
        let centre = try #require(projection.planeTransform(for: far).project(CGPoint(x: frame.midX, y: frame.midY)))
        #expect(projection.hitTest(centre, in: [far])?.id == far.id)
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

    @Test func hitTestingFindsTheFrontMostDrawnItem() throws {
        let items = [
            CanvasItem(id: "back", frame: CGRect(x: 0, y: 0, width: 400, height: 800), level: 0, drawOrder: 0),
            CanvasItem(id: "card", frame: CGRect(x: 50, y: 50, width: 200, height: 200), level: 1, drawOrder: 1),
            CanvasItem(id: "label", frame: CGRect(x: 60, y: 60, width: 100, height: 20), level: 2, drawOrder: 2),
        ]
        let projection = projection(.flat)
        func point(_ x: CGFloat, _ y: CGFloat) throws -> CGPoint {
            try #require(projection.project(CGPoint(x: x, y: y), onLevel: 0))
        }
        #expect(try projection.hitTest(point(70, 70), in: items)?.id == "label")
        #expect(try projection.hitTest(point(200, 200), in: items)?.id == "card")
        #expect(try projection.hitTest(point(300, 600), in: items)?.id == "back")
        #expect(try projection.hitTest(point(-10, -10), in: items) == nil)

        // Levels outside the range are not drawn and cannot be clicked.
        let lower = self.projection(.flat, levels: 0...1)
        #expect(try lower.hitTest(point(70, 70), in: items)?.id == "card")

        // Hidden nodes are left out of the scene by the model, so they are never hit; with
        // hidden views shown they are hit like any other.
        let shown = items + [CanvasItem(id: "hidden", frame: CGRect(x: 60, y: 60, width: 100, height: 20), level: 3, drawOrder: 3, isHidden: true)]
        #expect(try projection.hitTest(point(70, 70), in: shown)?.id == "hidden")
    }

    @Test func hitTestingFollowsTheTurnedPlanes() throws {
        let items = [
            CanvasItem(id: "back", frame: CGRect(x: 0, y: 0, width: 400, height: 800), level: 0, drawOrder: 0),
            CanvasItem(id: "front", frame: CGRect(x: 100, y: 100, width: 100, height: 100), level: 3, drawOrder: 1),
        ]
        let projection = projection(CanvasCamera(yaw: -0.6, pitch: 0.2, spacing: 40))
        let onFront = try #require(projection.project(CGPoint(x: 150, y: 150), onLevel: 3))
        #expect(projection.hitTest(onFront, in: items)?.id == "front")
        // The same screen point on the back plane is elsewhere in the view.
        let onBack = try #require(projection.project(CGPoint(x: 150, y: 150), onLevel: 0))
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

    @Test func zoomingKeepsTheAnchorStill() throws {
        var camera = CanvasCamera.exploded
        camera.pan = CGPoint(x: 5, y: 7)
        let projection = projection(camera)
        let anchor = CGPoint(x: 100, y: 300)
        let point = try #require(projection.unproject(anchor, onLevel: 2))
        var zoomed = projection
        zoomed.camera = projection.zoomed(to: 3, keeping: anchor)
        #expect(zoomed.camera.zoom == 3)
        let zoomedPoint = try #require(zoomed.project(point, onLevel: 2))
        expectClose(zoomedPoint, anchor)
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
        #expect(halfway == CanvasCamera(yaw: 0.5, pitch: 0.25, spacing: 10, zoom: 2, perspective: 0.5))
    }
}
