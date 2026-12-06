import CoreGraphics
import Foundation
import Synchronization
import Testing
import TetherLookin
import TetherLookinTesting

@testable import TetherViewInspector

/// A source whose snapshot a test can replace between loads.
final class ReplaceableSource: ViewSnapshotSource {
    private let current: Mutex<ViewSnapshot>
    let target = ViewSnapshotTarget(id: "app", stableKey: "dev.example.app", name: "App")

    init(_ snapshot: ViewSnapshot) { current = Mutex(snapshot) }

    func replace(with snapshot: ViewSnapshot) { current.withLock { $0 = snapshot } }

    func targets() async throws -> [ViewSnapshotTarget] { [target] }
    func snapshot(of target: ViewSnapshotTarget) async throws -> ViewSnapshot { current.withLock { $0 } }
    func images(for snapshot: ViewSnapshot, of target: ViewSnapshotTarget) -> AsyncStream<ViewSnapshotImage> {
        AsyncStream { $0.finish() }
    }
    func details(for node: ViewSnapshotNode, of target: ViewSnapshotTarget) async throws -> [ViewDetailSection] {
        FixedSnapshotSource.details(of: node)
    }
}

@MainActor @Suite struct ModelTests {
    func model(_ service: FakeLookinService) -> ViewInspectorModel {
        let source = LookinSnapshotSource(service: service, device: simulator, deviceName: "iPhone 17 Pro")
        let model = ViewInspectorModel(source: source, deviceName: "iPhone 17 Pro")
        model.animatesCamera = false
        return model
    }

    func demoModel() async -> ViewInspectorModel {
        let model = ViewInspectorModel(source: ViewSnapshot.demoSource, deviceName: "iPhone 17 Pro")
        model.animatesCamera = false
        await model.load()
        return model
    }

    static func screen(childIDs: [String]) -> ViewSnapshot {
        ViewSnapshot(
            appName: "App", screenSize: CGSize(width: 390, height: 844), scale: 3, captureDate: Date(),
            roots: [
                ViewSnapshotNode(
                    id: "w", className: "UIWindow", kind: .window, frame: CGRect(x: 0, y: 0, width: 390, height: 844),
                    children: childIDs.enumerated().map { offset, id in
                        ViewSnapshotNode(
                            id: id, className: "UILabel", subtitle: "Row \(id)", kind: .label,
                            frame: CGRect(x: 16, y: 100 + Double(offset) * 40, width: 200, height: 21))
                    })
            ])
    }

    // MARK: Load states

    @Test func startsLoading() {
        let model = model(Sample.service())
        #expect(model.state == .loading)
        #expect(model.title == "View Inspector")
        #expect(model.subtitle == "iPhone 17 Pro · Views")
    }

    @Test func noAppAnswered() async {
        let model = model(FakeLookinService())
        await model.load()
        guard case .noTarget(let message) = model.state else {
            Issue.record("Expected noTarget, got \(model.state)")
            return
        }
        #expect(message.contains("LookinServer"))
        #expect(model.snapshot == nil)
        #expect(model.rows.isEmpty)
    }

    @Test func appInBackground() async {
        let service = FakeLookinService()
        var app = Sample.app
        app.isInBackground = true
        service.add(app, windows: Sample.windows())
        let model = model(service)
        await model.load()
        guard case .inBackground(let name, _) = model.state else {
            Issue.record("Expected inBackground, got \(model.state)")
            return
        }
        #expect(name == "Profile")
        #expect(model.title == "Profile")
    }

    @Test func failure() async {
        let service = Sample.service()
        service.fail(with: .timedOut("the hierarchy request"))
        let model = model(service)
        await model.load()
        guard case .failed = model.state else {
            Issue.record("Expected failed, got \(model.state)")
            return
        }
    }

    @Test func success() async {
        let model = model(Sample.service())
        await model.load()
        #expect(model.state == .loaded)
        #expect(model.title == "Profile")
        #expect(model.subtitle.hasPrefix("iPhone 17 Pro · Views · "))
        #expect(model.nodeCount == 8)
        // The tree opens, apart from the hidden view, which stays closed and dimmed.
        #expect(model.rows.map(\.id) == ["1", "10", "20", "30", "40", "60", "70"])
        #expect(model.rows.first { $0.id == "40" }?.isHidden == true)
        model.toggleExpanded("40")
        #expect(model.rows.first { $0.id == "50" }?.isHidden == true)
        #expect(model.rows.first { $0.id == "20" }?.depth == 2)
        // Hidden views are left off the canvas until shown.
        #expect(Set(model.scene.map(\.id)) == ["1", "10", "20", "30", "60", "70"])
        #expect(model.levelRange == 0...model.maxLevel)
        // Images follow the wireframes.
        await waitUntil { !model.isLoadingImages }
        #expect(model.images["30"]?.width == 2)
        #expect(model.images["60"] == nil)
    }

    @Test func aFailedReloadClearsTheOldSnapshot() async {
        let service = Sample.service()
        let model = model(service)
        await model.load()
        model.select("30")
        service.fail(with: .timedOut("the hierarchy request"))
        await model.load()
        #expect(model.snapshot == nil)
        #expect(model.selectedID == nil)
    }

    @Test func aDeviceThatShutsDownShowsSo() async {
        let model = model(Sample.service())
        await model.load()
        model.setDeviceRunning(false)
        #expect(model.state == .deviceNotRunning)
        #expect(model.snapshot == nil)
        await model.load()
        #expect(model.state == .deviceNotRunning)
        model.setDeviceRunning(true)
        await waitUntil { model.state == .loaded }
    }

    // MARK: Selection

    @Test func selectingRevealsTheRowAndLoadsDetails() async throws {
        let model = model(Sample.service())
        await model.load()
        model.expandedIDs = []
        #expect(model.rows.map(\.id) == ["1"])
        model.select("30")
        #expect(model.expandedIDs.isSuperset(of: ["1", "10", "20"]))
        #expect(model.rows.map(\.id).contains("30"))
        #expect(model.selectionPath.map(\.id) == ["1", "10", "20", "30"])
        await waitUntil { if case .loaded = model.details { true } else { false } }
        guard case .loaded(let sections) = model.details else { return }
        #expect(sections.map(\.title) == ["Layout", "View", "Label", "Profile"])
        // A node without attributes says so.
        model.select("60")
        await waitUntil { if case .failed = model.details { true } else { false } }
        model.select(nil)
        #expect(model.details == .none)
        #expect(model.selectionPath.isEmpty)
    }

    @Test func filterMatchesClassTextAndAddress() async {
        let model = model(Sample.service())
        await model.load()
        model.filterText = "jane"
        #expect(model.rows.map(\.id) == ["1", "10", "20", "30"])
        #expect(model.rows.last?.isExpanded == false)
        #expect(model.rows.first?.isExpanded == true)
        model.filterText = "uibutton"
        #expect(model.rows.map(\.id) == ["1", "10", "60"])
        model.filterText = "50"
        #expect(model.rows.map(\.id) == ["1", "10", "20", "40", "50"])
        #expect(model.shownRowCount == 5)
        model.filterText = "nothing like this"
        #expect(model.rows.isEmpty)
        // A blank filter is no filter: the tree as it was opened, the hidden view closed.
        model.filterText = "  "
        #expect(model.rows.count == 7)
    }

    @Test func expandingAndCollapsing() async {
        let model = model(Sample.service())
        await model.load()
        model.toggleExpanded("20")
        #expect(model.rows.map(\.id) == ["1", "10", "20", "60", "70"])
        model.setExpandedRecursively("1", false)
        #expect(model.rows.map(\.id) == ["1"])
        model.setExpandedRecursively("1", true)
        #expect(model.rows.count == 8)
    }

    // MARK: Choosing an app

    @Test func choosesTheForegroundAppAndKeepsAChoiceAcrossReloads() async throws {
        let service = FakeLookinService()
        var background = Sample.app
        background.port = 47165
        background.bundleIdentifier = "dev.example.background"
        background.name = "Background"
        background.isInBackground = true
        var other = Sample.app
        other.port = 47166
        other.bundleIdentifier = "dev.example.other"
        other.name = "Other"
        service.add(background, windows: Sample.windows())
        service.add(Sample.app, windows: Sample.windows())
        service.add(other, windows: Sample.windows())
        let model = model(service)
        await model.load()
        #expect(model.targets.count == 3)
        #expect(model.target?.name == "Profile")
        #expect(model.state == .loaded)

        let choice = try #require(model.targets.first { $0.name == "Other" })
        model.choose(choice)
        await waitUntil { model.snapshot?.appName == "Other" }
        #expect(model.target?.stableKey == "dev.example.other")
        // A later reload stays with the chosen app.
        await model.load()
        #expect(model.target?.stableKey == "dev.example.other")
    }

    // MARK: Reloading

    @Test func reloadKeepsTheSelectionWhenTheNodeIsStillThere() async {
        let source = ReplaceableSource(Self.screen(childIDs: ["a", "b", "c"]))
        let model = ViewInspectorModel(source: source, deviceName: "iPhone 17 Pro")
        await model.load()
        model.select("b")
        model.focus(on: "w")
        source.replace(with: Self.screen(childIDs: ["b", "c"]))
        await model.load()
        #expect(model.selectedID == "b")
        #expect(model.focusedID == "w")
        await waitUntil { if case .loaded = model.details { true } else { false } }
        source.replace(with: Self.screen(childIDs: ["c"]))
        await model.load()
        #expect(model.selectedID == nil)
        #expect(model.details == .none)
    }

    // MARK: Canvas

    @Test func fitsWhenTheCanvasIsSizedAndAgainOnResize() async {
        let model = await demoModel()
        let start = model.camera
        model.canvasSize = CGSize(width: 600, height: 600)
        let small = model.camera
        #expect(small != start)
        model.canvasSize = CGSize(width: 1200, height: 1000)
        #expect(model.camera.zoom > small.zoom)
    }

    @Test func turningByHandStopsRefitting() async {
        let model = await demoModel()
        model.canvasSize = CGSize(width: 600, height: 600)
        var turned = model.camera
        turned.yaw = 0.3
        model.cameraChangedOnCanvas(turned)
        model.canvasSize = CGSize(width: 1200, height: 1000)
        #expect(model.camera == turned)
        // Fit to View starts it again.
        model.fitToView()
        let fitted = model.camera
        model.canvasSize = CGSize(width: 800, height: 700)
        #expect(model.camera != fitted)
        // So does a button zoom stop it.
        model.zoomIn()
        let zoomed = model.camera
        model.canvasSize = CGSize(width: 900, height: 700)
        #expect(model.camera == zoomed)
    }

    @Test func twoDIsFlatAndThreeDComesBack() async {
        let model = await demoModel()
        model.canvasSize = CGSize(width: 800, height: 800)
        model.spacing = 40
        model.mode = .twoD
        #expect(model.camera.isFlat)
        #expect(model.camera.perspective == 0)
        model.spacing = 60  // ignored in 2D
        #expect(model.camera.spacing == 0)
        model.mode = .threeD
        #expect(model.camera.yaw == CanvasCamera.exploded.yaw)
        #expect(model.camera.spacing == 40)
        #expect(model.camera.perspective == CanvasCamera.exploded.perspective)
    }

    @Test func levelRangeStaysOrdered() async {
        let model = await demoModel()
        let top = model.maxLevel
        #expect(top > 3)
        model.setLowestLevel(2)
        #expect(model.levelRange == 2...top)
        model.setHighestLevel(1)
        #expect(model.levelRange == 1...1)
        model.setHighestLevel(top + 10)
        #expect(model.levelRange == 1...top)
        model.setLowestLevel(-4)
        #expect(model.levelRange == 0...top)
    }

    @Test func narrowingToASubtree() async throws {
        let model = await demoModel()
        let snapshot = try #require(model.snapshot)
        let collection = try #require(snapshot.nodes.first { $0.className == "UICollectionView" })
        let all = model.scene.count
        model.focus(on: collection.id)
        #expect(model.focusedNode?.id == collection.id)
        let inside = Set(snapshot.subtree(of: collection.id).map(\.id))
        #expect(model.scene.count < all)
        #expect(model.scene.allSatisfy { inside.contains($0.id) })
        // The narrowed stack starts at level 0 again.
        #expect(model.scene.first { $0.id == collection.id }?.level == 0)
        // Selecting inside keeps it narrowed; outside widens it.
        let child = try #require(snapshot.subtree(of: collection.id).dropFirst().first)
        model.select(child.id)
        #expect(model.focusedID == collection.id)
        let outside = try #require(snapshot.roots.first)
        model.select(outside.id)
        #expect(model.focusedID == nil)
        #expect(model.scene.count == all)
    }

    @Test func showingHiddenViewsAddsThemToTheCanvas() async {
        let model = model(Sample.service())
        await model.load()
        #expect(!model.scene.contains { $0.id == "40" })
        model.showsHiddenViews = true
        let group = model.scene.first { $0.id == "40" }
        #expect(group?.isHidden == true)
        #expect(group?.fragments.map(\.id) == ["40", "50"])
        #expect(!model.scene.contains { $0.id == "50" })
    }

    // MARK: Windows

    @Test func oneWindowPerKey() async {
        let windows = ViewInspectorWindows(showsWindows: false)
        let first = windows.show(key: "demo", deviceName: "iPhone 17 Pro", source: ViewSnapshot.demoSource)
        let again = windows.show(key: "demo", deviceName: "iPhone 17 Pro", source: ViewSnapshot.demoSource)
        #expect(first === again)
        #expect(windows.openWindows.count == 1)
        await waitUntil { first.state == .loaded }

        let service = Sample.service()
        let device = windows.show(device: simulator, deviceName: "iPhone 17 Pro", service: service)
        #expect(windows.model(for: simulator) === device)
        await waitUntil { device.state == .loaded }
        windows.deviceChanged(simulator, isRunning: false)
        #expect(device.state == .deviceNotRunning)
        windows.close(device: simulator)
        #expect(windows.model(for: simulator) == nil)
        windows.closeAll()
        #expect(windows.openWindows.isEmpty)
    }

    @Test func theDemoIsAFullScreen() {
        let snapshot = ViewSnapshot.demo
        #expect((40...100).contains(snapshot.nodes.count))
        #expect(snapshot.nodes.contains { $0.isEffectivelyHidden })
        #expect(snapshot.nodes.contains { $0.image != nil })
        #expect(Set(snapshot.nodes.map(\.id)).count == snapshot.nodes.count)
        // Every visible node is within the screen's width and starts on it; scrolled content may
        // run on below the bottom edge, under the tab bar, as in a real list.
        let size = snapshot.screenSize
        for node in snapshot.nodes where !node.isEffectivelyHidden {
            let frame = node.screenFrame
            #expect(frame.minX >= 0 && frame.maxX <= size.width, "\(node.className) \(node.id) is off screen")
            #expect(frame.minY >= 0 && frame.minY < size.height, "\(node.className) \(node.id) is off screen")
        }
    }

    // MARK: Spread

    /// A stack `count` levels deep: each label overlaps the one before it.
    static func deepStack(_ count: Int) -> ViewSnapshot {
        var node = ViewSnapshotNode(id: "n\(count)", className: "UILabel", kind: .label, frame: CGRect(x: 1, y: 1, width: 300, height: 600))
        for index in stride(from: count - 1, through: 1, by: -1) {
            node = ViewSnapshotNode(
                id: "n\(index)", className: "UILabel", kind: .label, frame: CGRect(x: 1, y: 1, width: 300, height: 600),
                children: [node])
        }
        return ViewSnapshot(
            appName: "App", screenSize: CGSize(width: 390, height: 844), scale: 3, captureDate: Date(), roots: [node])
    }

    @Test func theDefaultSpreadKeepsADeepStackBehindTheScreen() {
        let screen = CGSize(width: 402, height: 874)
        #expect(ViewInspectorModel.defaultSpacing(levelCount: 9, screenSize: screen) == CanvasCamera.exploded.spacing)
        let deep = ViewInspectorModel.defaultSpacing(levelCount: 84, screenSize: screen)
        #expect(deep < 10 && deep >= ViewInspectorModel.minimumSpacing)
        #expect(deep * 83 <= 0.6 * 874 + 0.001)
        #expect(ViewInspectorModel.defaultSpacing(levelCount: 1000, screenSize: screen) == ViewInspectorModel.minimumSpacing)
    }

    @Test func aDeepSnapshotOpensWithANarrowerSpreadUntilThePersonSetsOne() async {
        let source = ReplaceableSource(Self.deepStack(60))
        let model = ViewInspectorModel(source: source, deviceName: "Test iPhone")
        model.animatesCamera = false
        await model.load()
        #expect(model.maxLevel == 59)
        #expect(model.camera.spacing == ViewInspectorModel.defaultSpacing(levelCount: 60, screenSize: model.contentSize))
        #expect(model.camera.spacing < CanvasCamera.exploded.spacing)
        // A shallower snapshot on reload opens wider again.
        source.replace(with: Self.deepStack(5))
        await model.load()
        #expect(model.camera.spacing == CanvasCamera.exploded.spacing)
        // Once the person sets the spread, reloads keep it.
        model.spacing = 50
        source.replace(with: Self.deepStack(60))
        await model.load()
        #expect(model.camera.spacing == 50)
        model.stop()
    }
}
