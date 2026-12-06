import CoreGraphics
import Foundation
import Testing
import TetherLookin
import TetherLookinTesting

@testable import TetherViewInspector

@Suite struct SnapshotConversionTests {
    func source(_ service: FakeLookinService) -> LookinSnapshotSource {
        LookinSnapshotSource(service: service, device: simulator, deviceName: "iPhone 17 Pro")
    }

    func loaded(_ service: FakeLookinService = Sample.service()) async throws
        -> (LookinSnapshotSource, ViewSnapshotTarget, ViewSnapshot)
    {
        let source = source(service)
        let target = try #require(try await source.targets().first)
        return (source, target, try await source.snapshot(of: target))
    }

    @Test func targetsDescribeTheApps() async throws {
        let targets = try await source(Sample.service()).targets()
        #expect(targets.count == 1)
        #expect(targets.first?.name == "Profile")
        #expect(targets.first?.stableKey == "dev.example.profile")
        #expect(targets.first?.id == Sample.app.id)
        #expect(targets.first?.isInBackground == false)
    }

    @Test func nodesArePlacedOnTheScreen() async throws {
        let (_, _, snapshot) = try await loaded()
        #expect(snapshot.appName == "Profile")
        #expect(snapshot.screenSize == CGSize(width: 390, height: 844))
        #expect(snapshot.scale == 3)
        #expect(snapshot.rootIDs == ["1"])
        #expect(snapshot.nodes.map(\.id) == ["1", "10", "20", "30", "40", "50", "60", "70"])
        // The scroll view is scrolled 50 points down, so the label moves up by as much.
        #expect(snapshot.node(id: "30")?.screenFrame == CGRect(x: 16, y: 110, width: 200, height: 21))
        #expect(snapshot.node(id: "30")?.frame == CGRect(x: 16, y: 60, width: 200, height: 21))
        #expect(snapshot.node(id: "50")?.screenFrame == CGRect(x: 10, y: 60, width: 100, height: 20))
        #expect(snapshot.node(id: "60")?.screenFrame == CGRect(x: 16, y: 760, width: 358, height: 50))
        #expect(snapshot.node(id: "30")?.parentID == "20")
        #expect(snapshot.node(id: "20")?.depth == 2)
    }

    @Test func aHiddenSubtreeIsEffectivelyHidden() async throws {
        let (_, _, snapshot) = try await loaded()
        #expect(snapshot.node(id: "40")?.isHidden == true)
        #expect(snapshot.node(id: "40")?.isEffectivelyHidden == true)
        #expect(snapshot.node(id: "50")?.isHidden == false)
        #expect(snapshot.node(id: "50")?.isEffectivelyHidden == true)
        #expect(snapshot.node(id: "30")?.isEffectivelyHidden == false)
    }

    @Test func textsKindsAndSubtitles() async throws {
        let (_, _, snapshot) = try await loaded()
        #expect(snapshot.node(id: "1")?.kind == .window)
        #expect(snapshot.node(id: "10")?.kind == .controllerView)
        #expect(snapshot.node(id: "10")?.subtitle == "ProfileViewController")
        #expect(snapshot.node(id: "20")?.kind == .scrollView)
        #expect(snapshot.node(id: "30")?.kind == .label)
        #expect(snapshot.node(id: "30")?.subtitle == "Jane Appleseed")
        #expect(snapshot.node(id: "40")?.subtitle == "_emptyView")
        #expect(snapshot.node(id: "60")?.kind == .button)
        #expect(snapshot.node(id: "60")?.subtitle == "Edit Profile")
        #expect(snapshot.node(id: "70")?.kind == .layer)
        #expect(snapshot.node(id: "30")?.address == "30")
    }

    @Test func imagesArriveForLayersThatCanBeCaptured() async throws {
        let service = Sample.service()
        // One at a time, so the order of the requests can be checked.
        let source = LookinSnapshotSource(service: service, device: simulator, deviceName: "iPhone 17 Pro", imageConcurrency: 1)
        let target = try #require(try await source.targets().first)
        let snapshot = try await source.snapshot(of: target)
        #expect(snapshot.nodes.allSatisfy { $0.image == nil })
        var images: [String: CGImage] = [:]
        for await image in source.images(for: snapshot, of: target) { images[image.nodeID] = image.image }
        // The button cannot be captured; every other layer has an image (the fake's default
        // when none was set).
        #expect(images["60"] == nil)
        #expect(Set(images.keys) == ["1", "10", "20", "30", "40", "50", "70"])
        #expect(images["30"]?.width == 2)
        let asked = service.calls.filter { $0.name == "image.layer" }.compactMap(\.oid)
        #expect(!asked.contains(61))
        #expect(asked.contains(31))
        // Visible layers are asked for before hidden ones.
        let hiddenIndex = try #require(asked.firstIndex(of: 41))
        let labelIndex = try #require(asked.firstIndex(of: 31))
        #expect(labelIndex < hiddenIndex)
    }

    @Test func missingImagesAreSkipped() async throws {
        let service = Sample.service()
        let (source, target, snapshot) = try await loaded(service)
        // A broken image (not a PNG) is left out rather than failing the stream.
        service.setImage(LookinImage(png: Data([1, 2, 3]), pixelWidth: 1, pixelHeight: 1), layerOID: 31)
        var ids: Set<String> = []
        for await image in source.images(for: snapshot, of: target) { ids.insert(image.nodeID) }
        #expect(!ids.contains("30"))
        #expect(ids.contains("10"))
    }

    @Test func detailsAreTitledSections() async throws {
        let (source, target, snapshot) = try await loaded()
        let label = try #require(snapshot.node(id: "30"))
        let sections = try await source.details(for: label, of: target)
        #expect(sections.map(\.title) == ["Layout", "View", "Label", "Profile"])
        #expect(
            sections[0].rows == [
                ViewDetailRow(
                    id: "l_f_f", title: "Frame", value: "(16, 60) 200 × 21", rect: CGRect(x: 16, y: 60, width: 200, height: 21))
            ])
        #expect(sections[1].rows.map(\.title) == ["Hidden", "Opacity", "Background"])
        #expect(sections[1].rows.map(\.value) == ["No", "0.5", "#0080FF"])
        #expect(sections[1].rows[0].flag == false)
        #expect(sections[1].rows[2].color == ViewDetailColor(red: 0, green: 0.5, blue: 1))
        // An identifier without a known title keeps its identifier.
        #expect(sections[2].rows.map(\.title) == ["Text", "lb_x_y"])
        #expect(sections[2].rows.map(\.value) == ["Jane Appleseed", "1.23"])
        // A custom group keeps the titles the app gave it.
        #expect(sections[3].rows == [ViewDetailRow(id: "custom_a_a", title: "Followers", value: "42")])
    }

    @Test func detailsOfANodeWithoutAttributesFail() async throws {
        let (source, target, snapshot) = try await loaded()
        let window = try #require(snapshot.node(id: "1"))
        await #expect(throws: ViewSnapshotError.self) { try await source.details(for: window, of: target) }
    }

    @Test func noAppIsNoTarget() async throws {
        let error = await #expect(throws: ViewSnapshotError.self) {
            try await source(FakeLookinService()).targets()
        }
        guard case .noTarget(let message) = error else {
            Issue.record("Expected noTarget, got \(String(describing: error))")
            return
        }
        #expect(message.contains("LookinServer"))
    }

    @Test func aBackgroundAppIsInBackground() async throws {
        let service = FakeLookinService()
        var app = Sample.app
        app.isInBackground = true
        service.add(app, windows: Sample.windows())
        let source = source(service)
        let target = try #require(try await source.targets().first)
        #expect(target.isInBackground)
        let error = await #expect(throws: ViewSnapshotError.self) { try await source.snapshot(of: target) }
        guard case .inBackground(let name, _) = error else {
            Issue.record("Expected inBackground, got \(String(describing: error))")
            return
        }
        #expect(name == "Profile")
    }

    @Test func otherFailuresAreFailed() async throws {
        let service = Sample.service()
        let source = source(service)
        let target = try #require(try await source.targets().first)
        service.fail(with: .timedOut("the hierarchy request"))
        let error = await #expect(throws: ViewSnapshotError.self) { try await source.snapshot(of: target) }
        guard case .failed = error else {
            Issue.record("Expected failed, got \(String(describing: error))")
            return
        }
    }

    @Test func valuesAreFormattedWithAtMostTwoDecimals() {
        #expect(ViewValueFormat.number(1) == "1")
        #expect(ViewValueFormat.number(0.5) == "0.5")
        #expect(ViewValueFormat.number(1.23456) == "1.23")
        #expect(ViewValueFormat.number(-3.999) == "-4")
        #expect(ViewValueFormat.rect(CGRect(x: 1.5, y: 2, width: 3, height: 4)) == "(1.5, 2) 3 × 4")
    }
}
