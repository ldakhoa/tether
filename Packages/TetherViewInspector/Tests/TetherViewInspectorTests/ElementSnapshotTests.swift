import CoreGraphics
import Foundation
import Testing
import TetherLookin
import TetherLookinTesting

@testable import TetherViewInspector

/// Accessibility elements standing in for views: how a tree becomes a snapshot, and when the
/// window shows elements instead of the app's views.
@MainActor struct ElementSnapshotTests {
    func node(_ snapshot: ViewSnapshot, _ role: String, _ label: String?) throws -> ViewSnapshotNode {
        try #require(snapshot.nodes.first { $0.className == role && $0.subtitle == label })
    }

    // MARK: Converting

    @Test func eachElementIsANodeTitledWithItsRole() throws {
        let snapshot = ElementSample.snapshot()
        #expect(snapshot.content == .accessibilityElements)
        #expect(snapshot.appName == "Notes Demo")
        #expect(snapshot.screenSize == ElementSample.screen)
        #expect(snapshot.scale == 2)
        #expect(snapshot.nodes.count == 19)
        #expect(snapshot.rootIDs == ["0"])
        let button = try node(snapshot, "Button", "Open")
        #expect(button.kind == .button)
        #expect(button.address == "open-note")
        #expect(button.id == "0.1.0.2")
        #expect(try node(snapshot, "Heading", "Notes").kind == .label)
        #expect(try node(snapshot, "Application", "Notes Demo").kind == .window)
        #expect(try node(snapshot, "TabGroup", nil).kind == .tabBar)
        #expect(try node(snapshot, "ScrollArea", nil).kind == .scrollView)
        // A label wins over a value for the second line; a value stands in when there is none.
        #expect(try node(snapshot, "Group", "Groceries").childIDs.count == 2)
    }

    @Test func nestedElementsKeepTheirPlaceOnTheScreen() throws {
        let snapshot = ElementSample.snapshot()
        let button = try node(snapshot, "Button", "Open")
        // Frames come in screen points; the snapshot keeps each in its parent's space and places
        // it back on the screen where it was.
        #expect(button.screenFrame == CGRect(x: 270, y: 206, width: 92, height: 30))
        #expect(button.frame == CGRect(x: 254, y: 90, width: 92, height: 30))
        #expect(button.depth == 3)
        #expect(snapshot.ancestors(of: button.id).map(\.className) == ["Group", "ScrollArea", "Application"])
    }

    @Test func levelsFollowTheUsualRule() throws {
        let snapshot = ElementSample.snapshot()
        let application = try node(snapshot, "Application", "Notes Demo")
        let card = try node(snapshot, "Group", "Release checklist")
        let picture = try node(snapshot, "Image", "Release checklist")
        let title = try node(snapshot, "StaticText", "Release checklist")
        let tabs = ["Notes", "Folders", "Settings"].compactMap { name in
            snapshot.nodes.first { $0.className == "Button" && $0.subtitle == name }
        }
        #expect(application.level == 0)
        #expect(card.level > application.level)
        #expect(picture.level > card.level)
        // Side by side, the tab buttons share a level; the title does not overlap the picture.
        #expect(Set(tabs.map(\.level)).count == 1)
        #expect(title.level == picture.level)
    }

    @Test func eachNodeIsDrawnWithTheScreenshotCutToItsFrame() throws {
        let snapshot = ElementSample.snapshot()
        // The application element: the whole screenshot.
        let application = try #require(try node(snapshot, "Application", "Notes Demo").image)
        #expect(application.width == 780 && application.height == 1688)
        // A leaf: its frame at 2×.
        let button = try #require(try node(snapshot, "Button", "Open").image)
        #expect(button.width == 184 && button.height == 60)
        // Containers are outlines: their pixels are the application's and their children's.
        #expect(try node(snapshot, "NavigationBar", "Notes").image == nil)
        #expect(try node(snapshot, "Group", "Release checklist").image == nil)
        #expect(try node(snapshot, "TabGroup", nil).image == nil)
    }

    @Test func elementsWithoutSizeOrOffTheScreenStayInTheOutline() throws {
        let snapshot = ElementSample.snapshot()
        let empty = try node(snapshot, "Other", nil)
        #expect(empty.image == nil)
        #expect(!empty.isEffectivelyHidden)
        let footer = try node(snapshot, "StaticText", "Footer")
        #expect(footer.image == nil)
        #expect(footer.isEffectivelyHidden)
        // Cut off by the edge: still drawn, as an outline, since its pixels would be stretched.
        let edge = try node(snapshot, "StaticText", "Edge")
        #expect(!edge.isEffectivelyHidden)
        #expect(edge.image == nil)
        // A zero-size element off the screen is not drawn either.
        let (offScreen, _) = ElementSnapshotSource.snapshot(
            of: ScreenElement(
                role: "Application", frame: CGRect(origin: .zero, size: ElementSample.screen),
                children: [ScreenElement(role: "Other", frame: CGRect(x: -50, y: 2000, width: 0, height: 0))]),
            screenshot: nil, appName: "Notes Demo", deviceName: nil, date: Date())
        #expect(offScreen.nodes[1].isEffectivelyHidden)
    }

    @Test func withoutAScreenshotEveryNodeIsAnOutline() {
        let (snapshot, _) = ElementSnapshotSource.snapshot(
            of: ElementSample.root, screenshot: nil, appName: "Notes Demo", deviceName: nil, date: Date())
        #expect(snapshot.nodes.allSatisfy { $0.image == nil })
        // The screen's size comes from the application element.
        #expect(snapshot.screenSize == ElementSample.screen)
    }

    @Test func detailsAreIdentityAndLayout() async throws {
        let source = ElementSample.source()
        let target = try #require(try await source.targets().first)
        #expect(target.name == "Notes Demo")
        #expect(target.stableKey == "com.example.Notes")
        let snapshot = try await source.snapshot(of: target)
        let button = try node(snapshot, "Button", "Open")
        let sections = try await source.details(for: button, of: target)
        #expect(sections.map(\.title) == ["Identity", "Layout"])
        #expect(sections[0].rows.map(\.title) == ["Role", "Label", "Identifier", "Enabled"])
        #expect(sections[0].rows.map(\.value) == ["Button", "Open", "open-note", "Yes"])
        #expect(sections[1].rows.first?.value == "(270, 206) 92 × 30")
        let footer = try node(snapshot, "StaticText", "Footer")
        let footerLayout = try await source.details(for: footer, of: target)[1]
        #expect(footerLayout.rows.contains { $0.title == "On Screen" && $0.value == "No" })
        let tab = try #require(snapshot.nodes.first { $0.className == "Button" && $0.subtitle == "Notes" })
        let tabIdentity = try await source.details(for: tab, of: target)[0]
        #expect(tabIdentity.rows.contains { $0.title == "Traits" && $0.value == "selected" })
    }

    @Test func noAppInFrontIsTheScreen() async throws {
        let source = ElementSample.source(app: nil)
        let target = try #require(try await source.targets().first)
        #expect(target.name == "Screen")
        #expect(try await source.snapshot(of: target).appName == "Screen")
    }

    @Test func anEmptyScreenHasNothingToInspect() async throws {
        let source = ElementSample.source(root: ScreenElement(role: "Application", frame: .zero))
        let target = try #require(try await source.targets().first)
        await #expect(throws: ViewSnapshotError.self) { try await source.snapshot(of: target) }
        do {
            _ = try await source.snapshot(of: target)
        } catch ViewSnapshotError.noTarget(let message) {
            #expect(message.contains("Test iPhone"))
        }
    }

    @Test func roleKinds() {
        #expect(ElementSnapshotSource.kind(ofRole: "AXButton") == .button)
        #expect(ElementSnapshotSource.kind(ofRole: "SecureTextField") == .textField)
        #expect(ElementSnapshotSource.kind(ofRole: "Switch") == .toggle)
        #expect(ElementSnapshotSource.kind(ofRole: "Slider") == .control)
        #expect(ElementSnapshotSource.kind(ofRole: "Cell") == .collection)
        #expect(ElementSnapshotSource.kind(ofRole: "Something New") == .view)
    }

    // MARK: Falling back

    /// LookinServer, then the elements with the note offering to relaunch the app in front.
    func fallbackModel(_ service: FakeLookinService) -> ViewInspectorModel {
        let elements = ElementSnapshotSource(
            deviceName: "Test iPhone", noteForApp: { ProbeRelauncher.note(for: $0, canRelaunch: true) },
            elements: { ElementSample.root }, screenshot: { ElementSample.screenshot },
            foregroundApp: { ForegroundApp(name: "Notes Demo", bundleIdentifier: "com.example.Notes") })
        let source = SnapshotSourceChain([
            LookinSnapshotSource(service: service, device: simulator, deviceName: "Test iPhone"), elements,
        ])
        let model = ViewInspectorModel(source: source, deviceName: "Test iPhone")
        model.animatesCamera = false
        return model
    }

    @Test func noLookinServerShowsElementsWithANote() async throws {
        let model = fallbackModel(FakeLookinService())
        await model.load()
        model.showElementsInstead()
        #expect(model.state == .loaded)
        #expect(model.snapshot?.content == .accessibilityElements)
        #expect(model.title == "Notes Demo")
        #expect(model.subtitle.hasPrefix("Test iPhone · Accessibility Elements"))
        let note = try #require(model.note)
        #expect(note.text == "Showing accessibility elements cut from a screenshot, not the app’s views. Relaunch Notes Demo from Tether to see its views.")
        #expect(note.action?.title == "Relaunch to Inspect")
        #expect(note.action?.subject == "com.example.Notes")
        // No advice about adding an SDK.
        #expect(note.detail?.contains("LookinServer") == false)
        let button = try #require(model.snapshot?.nodes.first { $0.subtitle == "Open" })
        model.select(button.id)
        await waitUntil { if case .loaded = model.details { true } else { false } }
        guard case .loaded(let sections) = model.details else { return }
        #expect(sections.first?.title == "Identity")
    }

    @Test func anAppInTheBackgroundStaysTheAppsToReport() async {
        let service = FakeLookinService()
        var app = Sample.app
        app.isInBackground = true
        service.add(app, windows: Sample.windows())
        let model = fallbackModel(service)
        await model.load()
        guard case .inBackground = model.state else {
            Issue.record("expected the background state, got \(model.state)")
            return
        }
        #expect(model.note == nil)
    }

    @Test func anAppWithLookinServerShowsItsViews() async {
        let model = fallbackModel(Sample.service())
        await model.load()
        #expect(model.state == .loaded)
        #expect(model.snapshot?.content == .views)
        #expect(model.title == "Profile")
        #expect(model.subtitle.hasPrefix("Test iPhone · Views"))
        #expect(model.note == nil)
    }

    @Test func otherLookinFailuresAreShownAsTheyAre() async {
        let service = Sample.service()
        service.fail(with: .timedOut("the hierarchy request"))
        let model = fallbackModel(service)
        await model.load()
        guard case .failed = model.state else {
            Issue.record("expected a failure, got \(model.state)")
            return
        }
    }

    @Test func reloadingTriesLookinServerFirstEachTime() async {
        let service = FakeLookinService()
        let model = fallbackModel(service)
        await model.load()
        model.showElementsInstead()
        #expect(model.snapshot?.content == .accessibilityElements)
        // The app is rebuilt with LookinServer linked: the next reload shows its views.
        service.add(Sample.app, windows: Sample.windows())
        await model.load()
        #expect(model.snapshot?.content == .views)
        #expect(model.note == nil)
        #expect(model.subtitle.hasPrefix("Test iPhone · Views"))
    }

    @Test func rediscoveringTargetsDoesNotRerouteDetailsForAnExistingSnapshot() async throws {
        let service = FakeLookinService()
        let model = fallbackModel(service)
        await model.load()
        model.showElementsInstead()
        defer { model.stop() }
        let oldTarget = try #require(model.target)
        let element = try #require(model.snapshot?.nodes.first { $0.subtitle == "Open" })

        service.add(Sample.app, windows: Sample.windows())
        let targets = try await model.source.targets()
        #expect(targets.first?.id == Sample.app.id)
        let details = try await model.source.details(for: element, of: oldTarget)
        #expect(details.first?.title == "Identity")
    }

    @Test func neitherSourceHavingAnythingIsNoAppToInspect() async {
        let source = SnapshotSourceChain([
            LookinSnapshotSource(service: FakeLookinService(), device: simulator, deviceName: "Test iPhone"),
            ElementSample.source(root: nil),
        ])
        let model = ViewInspectorModel(source: source, deviceName: "Test iPhone")
        await model.load()
        guard case .noTarget = model.state else {
            Issue.record("expected no target, got \(model.state)")
            return
        }
    }

    @Test func theNoteCanBeHiddenUntilADifferentOneComes() async {
        let model = fallbackModel(FakeLookinService())
        await model.load()
        model.showElementsInstead()
        #expect(model.note != nil)
        model.dismissNote()
        #expect(model.note == nil)
        await model.load()
        #expect(model.note == nil)
    }
}
