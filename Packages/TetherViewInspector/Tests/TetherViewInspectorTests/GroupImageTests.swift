import CoreGraphics
import Foundation
import Synchronization
import Testing
import TetherLookin
import TetherLookinTesting
import TetherViewProbe
import TetherViewProbeTesting

@testable import TetherViewInspector

/// Group images: one picture of a node with its whole subtree, from the sources that can draw
/// one, and none from the rest (the canvas composes those itself).
@MainActor @Suite struct GroupImageTests {
    /// Everything a stream yields, until it finishes.
    func collect(_ stream: AsyncStream<ViewSnapshotImage>) async -> [ViewSnapshotImage] {
        var images: [ViewSnapshotImage] = []
        for await image in stream { images.append(image) }
        return images
    }

    @Test func sourcesThatCannotDrawGroupsYieldNothing() async throws {
        let fixed = ViewSnapshot.demoSource
        let target = try #require(try await fixed.targets().first)
        let snapshot = try await fixed.snapshot(of: target)
        let ids = snapshot.nodes.map(\.id)
        #expect(await collect(fixed.groupImages(for: ids, in: snapshot, of: target)).isEmpty)

        let elements = ElementSnapshotSource(
            deviceName: "Test iPhone", noteForApp: { _ in nil }, elements: { ElementSample.root },
            screenshot: { ElementSample.screenshot },
            foregroundApp: { ForegroundApp(name: "Notes Demo", bundleIdentifier: "com.example.Notes") })
        let elementTarget = try #require(try await elements.targets().first)
        let elementSnapshot = try await elements.snapshot(of: elementTarget)
        let elementIDs = elementSnapshot.nodes.map(\.id)
        #expect(await collect(elements.groupImages(for: elementIDs, in: elementSnapshot, of: elementTarget)).isEmpty)
    }

    @Test func lookinServerDrawsEachNodeWithItsSublayers() async throws {
        let service = Sample.service()
        let source = LookinSnapshotSource(service: service, device: simulator, deviceName: "Test iPhone")
        let target = try #require(try await source.targets().first)
        let snapshot = try await source.snapshot(of: target)

        // The button can't be captured and node 999 doesn't exist: neither is asked for.
        let images = await collect(source.groupImages(for: ["10", "30", "60", "999"], in: snapshot, of: target))
        #expect(Set(images.map(\.nodeID)) == ["10", "30"])
        let label = try #require(images.first { $0.nodeID == "30" })
        #expect(label.image.width == 2 && label.image.height == 2)  // the PNG set for layer 31, decoded
        let groups = service.calls.filter { $0.name == "image.group" }
        #expect(Set(groups.compactMap(\.oid)) == [11, 31])
        #expect(!service.calls.contains { $0.name == "image.layer" })
    }

    @Test func theChainAsksTheSourceThatTookTheSnapshot() async throws {
        // LookinServer answers: its group images, and the probe is not asked.
        let lookin = Sample.service()
        let probe = ProbeSample.service()
        let first = SnapshotSourceChain([
            LookinSnapshotSource(service: lookin, device: simulator, deviceName: "Test iPhone"), ProbeSample.source(probe),
        ])
        let lookinTarget = try #require(try await first.targets().first)
        let lookinSnapshot = try await first.snapshot(of: lookinTarget)
        let fromLookin = await collect(first.groupImages(for: ["30"], in: lookinSnapshot, of: lookinTarget))
        #expect(fromLookin.map(\.nodeID) == ["30"])
        #expect(lookin.calls.contains(FakeLookinService.Call("image.group", oid: 31)))
        #expect(!probe.calls.contains { $0.name.hasPrefix("layerImage") })

        // No LookinServer: the probe's group images.
        let empty = FakeLookinService()
        let second = SnapshotSourceChain([
            LookinSnapshotSource(service: empty, device: simulator, deviceName: "Test iPhone"), ProbeSample.source(probe),
        ])
        let probeTarget = try #require(try await second.targets().first)
        let probeSnapshot = try await second.snapshot(of: probeTarget)
        let fromProbe = await collect(second.groupImages(for: ["40"], in: probeSnapshot, of: probeTarget))
        #expect(fromProbe.map(\.nodeID) == ["40"])
        #expect(probe.calls.contains(FakeViewProbeService.Call("layerImage.sublayers", id: 40)))
        #expect(!empty.calls.contains { $0.name.hasPrefix("image") })
    }
}

/// The window's side of group images: which closed branches the model asks about, and the canvas
/// drawing a branch's group image in place of its fragments, or its fragments where the picture
/// would leave something out.
@MainActor @Suite struct GroupImageCanvasTests {
    /// A fixed snapshot whose source draws a 1×1 group image for every node asked about, and
    /// remembers what it was asked.
    final class GroupDrawingSource: ViewSnapshotSource {
        let fixed: FixedSnapshotSource
        let asked = Mutex<[[String]]>([])

        init(snapshot: ViewSnapshot) { fixed = FixedSnapshotSource(snapshot: snapshot) }

        func targets() async throws -> [ViewSnapshotTarget] { try await fixed.targets() }
        func snapshot(of target: ViewSnapshotTarget) async throws -> ViewSnapshot { try await fixed.snapshot(of: target) }
        func images(for snapshot: ViewSnapshot, of target: ViewSnapshotTarget) -> AsyncStream<ViewSnapshotImage> {
            fixed.images(for: snapshot, of: target)
        }
        func details(for node: ViewSnapshotNode, of target: ViewSnapshotTarget) async throws -> [ViewDetailSection] {
            try await fixed.details(for: node, of: target)
        }
        func groupImages(for nodeIDs: [String], in snapshot: ViewSnapshot, of target: ViewSnapshotTarget)
            -> AsyncStream<ViewSnapshotImage>
        {
            asked.withLock { $0.append(nodeIDs) }
            let image = GroupImageCanvasTests.pixel()
            return AsyncStream { continuation in
                for id in nodeIDs { continuation.yield(ViewSnapshotImage(nodeID: id, image: image)) }
                continuation.finish()
            }
        }
    }

    nonisolated static func pixel() -> CGImage {
        let context = CGContext(
            data: nil, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        context.setFillColor(CGColor(red: 1, green: 0, blue: 0, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: 1, height: 1))
        return context.makeImage()!
    }

    @Test func closedBranchesAreAskedForOnceAndDrawnWhole() async throws {
        let source = GroupDrawingSource(snapshot: OutlineTests.snapshot())
        let model = ViewInspectorModel(source: source, deviceName: "Test iPhone")
        model.animatesCamera = false
        await model.load()
        defer { model.stop() }
        await waitUntil { model.groupImages["button"] != nil }
        // The closed button (its label inside it) is asked about; the open stack is not.
        let asked = source.asked.withLock { $0.flatMap { $0 } }
        #expect(asked.contains("button") && !asked.contains("stack"))
        #expect(model.scene.first { $0.id == "button" }?.usesGroupImage == true)

        // Opening and closing again asks nothing new.
        model.toggleExpanded("button")
        model.toggleExpanded("button")
        let afterReopening = source.asked.withLock { $0.flatMap { $0 } }
        let buttonRequests = afterReopening.filter { $0 == "button" }.count
        #expect(buttonRequests == 1)

        // A branch with something hidden from the canvas inside it is composed instead.
        model.hideFromCanvas("buttonLabel")
        #expect(model.scene.first { $0.id == "button" }?.usesGroupImage == false)
        model.showAllOnCanvas()

        // The canvas draws the group image in the node's own fragment.
        let canvas = LayerCanvasView(frame: CGRect(x: 0, y: 0, width: 400, height: 900))
        canvas.animatesChanges = false
        canvas.update(
            content: .init(items: model.scene, contentSize: model.contentSize), images: model.images,
            groupImages: model.groupImages, imageGeneration: model.imageGeneration, visibleLevels: model.levelRange,
            selectedID: nil, hoveredID: nil)
        #expect(canvas.showsGroupImage(of: "button"))
        canvas.update(
            content: .init(items: model.scene, contentSize: model.contentSize, wireframeOnly: true), images: model.images,
            groupImages: model.groupImages, imageGeneration: model.imageGeneration + 1, visibleLevels: model.levelRange,
            selectedID: nil, hoveredID: nil)
        #expect(!canvas.showsGroupImage(of: "button"))
    }

    @Test func aBranchDrawingOutsideItsNodeOrShowingClippedContentIsComposed() async throws {
        let outside = ViewSnapshotNode(
            id: "badge", className: "UIView", frame: CGRect(x: 90, y: -10, width: 20, height: 20))
        let node = ViewSnapshotNode(
            id: "card", className: "CardView", frame: CGRect(x: 10, y: 100, width: 100, height: 100), children: [outside])
        let screen = ViewSnapshotNode(
            id: "screen", className: "UIView", frame: CGRect(x: 0, y: 0, width: 390, height: 844), children: [node])
        let snapshot = ViewSnapshot(
            appName: "Test", screenSize: CGSize(width: 390, height: 844), scale: 3, captureDate: Date(), roots: [screen])
        let model = ViewInspectorModel(source: GroupDrawingSource(snapshot: snapshot), deviceName: "Test iPhone")
        await model.load()
        defer { model.stop() }
        model.expandedIDs = ["screen"]
        #expect(model.scene.first { $0.id == "card" }?.usesGroupImage == false)
        // Inside its node, drawn whole; with clipped content shown, composed again.
        let inside = ViewSnapshotNode(
            id: "badge", className: "UIView", frame: CGRect(x: 70, y: 10, width: 20, height: 20))
        let inner = ViewSnapshot(
            appName: "Test", screenSize: CGSize(width: 390, height: 844), scale: 3, captureDate: Date(),
            roots: [ViewSnapshotNode(
                id: "screen", className: "UIView", frame: CGRect(x: 0, y: 0, width: 390, height: 844),
                children: [ViewSnapshotNode(
                    id: "card", className: "CardView", frame: CGRect(x: 10, y: 100, width: 100, height: 100),
                    children: [inside])])])
        let second = ViewInspectorModel(source: GroupDrawingSource(snapshot: inner), deviceName: "Test iPhone")
        await second.load()
        defer { second.stop() }
        second.expandedIDs = ["screen"]
        #expect(second.scene.first { $0.id == "card" }?.usesGroupImage == true)
        second.showsClippedContent = true
        #expect(second.scene.first { $0.id == "card" }?.usesGroupImage == false)
    }
}
