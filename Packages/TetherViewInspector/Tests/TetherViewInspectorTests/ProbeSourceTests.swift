import CoreGraphics
import Foundation
import Synchronization
import Testing
import TetherLookin
import TetherLookinTesting
import TetherViewProbe
import TetherViewProbeTesting

@testable import TetherViewInspector

/// A small app screen as Tether's view probe reports it:
///
///     UIWindow 1                                         0,0 402×874
///       UIView 10, NotesViewController                   0,0 402×874
///         UILabel 20 "Release checklist"                    16,100 200×28
///         UIButton 30 "Open"                                 16,140 120×44
///         _UIHostingView<CardView> 40 (SwiftUI)          0,300 402×200
///           CALayer 41 (layer only, SwiftUI drawing)     16,16 370×168
enum ProbeSample {
    static let device = ViewProbeDevice.simulator("00000000-0000-0000-0000-00000000A001")
    static let bundleID = "com.example.Notes"

    static func app(processID: Int32 = 4242, state: ViewProbeApp.State = .active) -> ViewProbeApp {
        FakeViewProbeService.app(bundleID, on: device, processID: processID, name: "Notes Demo", state: state)
    }

    static func windows() -> [ViewProbeNode] {
        [
            ViewProbeNode(
                id: 1, className: "UIWindow", classChain: ["UIWindow", "UIView", "UIResponder", "NSObject"],
                frame: CGRect(x: 0, y: 0, width: 402, height: 874),
                window: ViewProbeNode.WindowInfo(isKey: true, level: 0),
                children: [
                    ViewProbeNode(
                        id: 10, className: "UIView", frame: CGRect(x: 0, y: 0, width: 402, height: 874),
                        viewController: ViewProbeObjectReference(id: 11, className: "NotesViewController"),
                        children: [
                            ViewProbeNode(
                                id: 20, className: "UILabel", classChain: ["UILabel", "UIView"],
                                frame: CGRect(x: 16, y: 100, width: 200, height: 28), text: "Release checklist"),
                            ViewProbeNode(
                                id: 30, className: "UIButton", classChain: ["UIButton", "UIControl", "UIView"],
                                frame: CGRect(x: 16, y: 140, width: 120, height: 44), accessibilityLabel: "Open"),
                            ViewProbeNode(
                                id: 40, className: "_TtGC7SwiftUI14_UIHostingViewV5Notes8CardView_",
                                classChain: ["_TtGC7SwiftUI14_UIHostingViewV5Notes8CardView_", "UIView"],
                                displayName: "_UIHostingView<CardView>",
                                frame: CGRect(x: 0, y: 300, width: 402, height: 200), swiftUIRole: .hostingView,
                                children: [
                                    ViewProbeNode(
                                        id: 41, kind: .layer, className: "CALayer",
                                        frame: CGRect(x: 16, y: 16, width: 370, height: 168), swiftUIRole: .content)
                                ]),
                        ]),
                ])
        ]
    }

    static func service(state: ViewProbeApp.State = .active) -> FakeViewProbeService {
        let service = FakeViewProbeService()
        service.add(app(state: state), windows: windows())
        return service
    }

    static func source(
        _ service: FakeViewProbeService, front: String?? = .some(bundleID)
    ) -> ProbeSnapshotSource {
        var foreground: ProbeSnapshotSource.ForegroundBundleIdentifier?
        if let front { foreground = { @Sendable in front } }
        return ProbeSnapshotSource(
            service: service, device: device, deviceName: "Test iPhone", foregroundBundleIdentifier: foreground)
    }

    /// The button's layout: pinned 16 from its superview's leading edge and 12 under the label,
    /// 44 tall, with a width it doesn't need.
    static func buttonDetails() -> ViewProbeDetails {
        let button = ViewProbeLayoutItem(kind: .view, id: 30, className: "UIButton")
        let label = ViewProbeLayoutItem(kind: .view, id: 20, className: "UILabel")
        let superview = ViewProbeLayoutItem(kind: .view, id: 10, className: "UIView")
        let safeArea = ViewProbeLayoutItem(
            kind: .layoutGuide, id: 99, className: "UILayoutGuide", identifier: "UIViewSafeAreaLayoutGuide",
            owningViewID: 10, owningViewClassName: "UIView")
        return ViewProbeDetails(
            id: 30, className: "UIButton", classChain: ["UIButton", "UIControl", "UIView"], superviewID: 10,
            groups: [
                ViewProbeGroupSample.view,
                ViewProbePropertyGroup(
                    title: "Hierarchy",
                    properties: [
                        ViewProbeProperty(
                            key: "superview", title: "Superview",
                            value: .object(ViewProbeObjectReference(id: 10, className: "UIView")))
                    ]),
            ],
            layout: ViewProbeLayout(
                translatesAutoresizingMaskIntoConstraints: false, hasAmbiguousLayout: true, intrinsicWidth: 88,
                intrinsicHeight: 44,
                constraints: [
                    ViewProbeConstraint(
                        id: 501, firstItem: button, firstAttribute: .leading, secondItem: safeArea,
                        secondAttribute: .leading, constant: 16, axes: [.horizontal]),
                    ViewProbeConstraint(
                        id: 502, firstItem: button, firstAttribute: .top, secondItem: label, secondAttribute: .bottom,
                        constant: 12, axes: [.vertical]),
                    ViewProbeConstraint(id: 503, firstItem: button, firstAttribute: .height, constant: 44, axes: [.vertical]),
                    ViewProbeConstraint(
                        id: 504, firstItem: button, firstAttribute: .width, relation: .greaterThanOrEqual, constant: 44,
                        axes: [.horizontal], affectsLayout: false),
                    ViewProbeConstraint(
                        id: 505, firstItem: superview, firstAttribute: .trailing, relation: .greaterThanOrEqual,
                        secondItem: button, secondAttribute: .trailing, constant: 20, axes: [.horizontal]),
                ]))
    }
}

enum ViewProbeGroupSample {
    static let view = ViewProbePropertyGroup(
        title: "View",
        properties: [
            ViewProbeProperty(key: "alpha", title: "Alpha", value: .number(1)),
            ViewProbeProperty(key: "hidden", title: "Hidden", value: .bool(false)),
        ])
}

/// Tether's view probe as a source: conversion, images, details, and when it has something to show.
@MainActor @Suite struct ProbeSourceTests {
    // MARK: Converting

    @Test func hierarchiesBecomeSnapshots() async throws {
        let source = ProbeSample.source(ProbeSample.service())
        let targets = try await source.targets()
        #expect(targets.map(\.name) == ["Notes Demo"])
        #expect(targets.first?.stableKey == ProbeSample.bundleID)
        let snapshot = try await source.snapshot(of: try #require(targets.first))
        #expect(snapshot.appName == "Notes Demo")
        #expect(snapshot.content == .views)
        #expect(snapshot.screenSize == CGSize(width: 402, height: 874))
        #expect(snapshot.nodes.count == 6)
        let label = try #require(snapshot.node(id: "20"))
        #expect(label.className == "UILabel")
        #expect(label.subtitle == "Release checklist")
        #expect(label.kind == .label)
        #expect(snapshot.node(id: "30")?.subtitle == "Open")
        #expect(snapshot.node(id: "30")?.kind == .button)
        #expect(snapshot.node(id: "10")?.kind == .controllerView)
        #expect(snapshot.node(id: "10")?.subtitle == "NotesViewController")
        // SwiftUI: the readable name, and its own symbol for the hosting view and its drawing.
        let hosting = try #require(snapshot.node(id: "40"))
        #expect(hosting.className == "_UIHostingView<CardView>")
        #expect(hosting.kind == .swiftUI)
        #expect(snapshot.node(id: "41")?.kind == .swiftUI)
        #expect(snapshot.node(id: "41")?.screenFrame == CGRect(x: 16, y: 316, width: 370, height: 168))
        // Children stack above their parents.
        #expect(try #require(snapshot.node(id: "41")).level > hosting.level)
    }

    @Test func layerImagesArriveAfterTheWireframes() async throws {
        let service = ProbeSample.service()
        let source = ProbeSample.source(service)
        let target = try #require(try await source.targets().first)
        let snapshot = try await source.snapshot(of: target)
        var received: Set<String> = []
        for await image in source.images(for: snapshot, of: target) { received.insert(image.nodeID) }
        #expect(received == ["1", "10", "20", "30", "40", "41"])
        #expect(service.calls.filter { $0.name == "layerImage" }.count == 6)
    }

    @Test func groupImagesAreLayerImagesWithTheirSublayers() async throws {
        let service = ProbeSample.service()
        service.setGroupImage(ViewProbeImage(png: Sample.twoByTwoPNG, pixelWidth: 2, pixelHeight: 2), layerID: 40)
        let source = ProbeSample.source(service)
        let target = try #require(try await source.targets().first)
        let snapshot = try await source.snapshot(of: target)
        var received: [String: CGImage] = [:]
        for await image in source.groupImages(for: ["40", "10", "30", "999"], in: snapshot, of: target) {
            received[image.nodeID] = image.image
        }
        #expect(Set(received.keys) == ["40", "10", "30"])
        #expect(received["40"]?.width == 2)
        let asked = service.calls.filter { $0.name == "layerImage.sublayers" }
        // The first alone, until the probe has said it draws sublayers; the rest together.
        #expect(asked.first?.id == 40)
        #expect(Set(asked.compactMap(\.id)) == [40, 10, 30] && asked.count == 3)
        #expect(!service.calls.contains { $0.name == "layerImage" })
    }

    @Test func anOlderProbeGetsNoGroupImagesAndIsNotAskedAgain() async throws {
        let service = ProbeSample.service()
        service.setDrawsSublayers(false)
        let source = ProbeSample.source(service)
        let target = try #require(try await source.targets().first)
        let snapshot = try await source.snapshot(of: target)
        var received: [String] = []
        for await image in source.groupImages(for: ["40", "10", "30"], in: snapshot, of: target) {
            received.append(image.nodeID)
        }
        #expect(received.isEmpty)
        // Asked once: the answer without "sublayers" settles it for this app.
        #expect(service.calls.filter { $0.name == "layerImage.sublayers" }.map(\.id) == [40])

        for await image in source.groupImages(for: ["20"], in: snapshot, of: target) { received.append(image.nodeID) }
        #expect(received.isEmpty)
        #expect(service.calls.filter { $0.name == "layerImage.sublayers" }.count == 1)
        // Its own layer images still come.
        var own = 0
        for await _ in source.images(for: snapshot, of: target) { own += 1 }
        #expect(own == 6)
    }

    @Test func aFailedFirstGroupImageDoesNotDecideForTheApp() async throws {
        let service = ProbeSample.service()
        let source = ProbeSample.source(service)
        let target = try #require(try await source.targets().first)
        let snapshot = try await source.snapshot(of: target)
        service.fail(with: .objectNotFound(40))
        var received: [String] = []
        for await image in source.groupImages(for: ["40"], in: snapshot, of: target) { received.append(image.nodeID) }
        #expect(received.isEmpty)
        service.fail(with: nil)
        for await image in source.groupImages(for: ["40", "20"], in: snapshot, of: target) { received.append(image.nodeID) }
        #expect(Set(received) == ["40", "20"])
    }

    @Test func detailsAreTheProbesGroupsThenConstraints() async throws {
        let service = ProbeSample.service()
        service.setDetails(ProbeSample.buttonDetails())
        let source = ProbeSample.source(service)
        let target = try #require(try await source.targets().first)
        let snapshot = try await source.snapshot(of: target)
        let sections = try await source.details(for: try #require(snapshot.node(id: "30")), of: target)
        #expect(sections.map(\.title) == [
            "View", "Hierarchy", "Constraints", "Horizontal Constraints", "Vertical Constraints",
            "Constraints Not Deciding the Frame",
        ])
        // An object reference to a node on the canvas links to it.
        let superview = try #require(sections[1].rows.first)
        #expect(superview.linkedNodeID == "10")
    }

    // MARK: When it has something

    @Test func onlyTheAppInFrontIsOffered() async throws {
        let service = ProbeSample.service()
        service.add(FakeViewProbeService.app("dev.example.Other", on: ProbeSample.device, processID: 5000, name: "Other"))
        let targets = try await ProbeSample.source(service).targets()
        #expect(targets.map(\.stableKey) == [ProbeSample.bundleID])
        // Another app in front: nothing to show, with the probe's sentence.
        await #expect(throws: ViewSnapshotError.self) {
            try await ProbeSample.source(service, front: .some("dev.example.Mail")).targets()
        }
        // The Home Screen in front.
        await #expect(throws: ViewSnapshotError.self) { try await ProbeSample.source(service, front: .some(nil)).targets() }
        // Without knowing which app is in front, every probed app.
        #expect(try await ProbeSample.source(service, front: nil).targets().count == 2)
    }

    @Test func theNewestProcessOfAnAppIsTheTarget() async throws {
        let service = ProbeSample.service()
        let newer = ProbeSample.app(processID: 5000)
        service.add(newer, windows: ProbeSample.windows())
        let targets = try await ProbeSample.source(service).targets()
        #expect(targets.map(\.id) == [newer.id])
    }

    @Test func listingFailuresPassToTheNextSource() async {
        let service = ProbeSample.service()
        service.fail(with: .timedOut("the app list"))
        do {
            _ = try await ProbeSample.source(service).targets()
            Issue.record("expected no target")
        } catch ViewSnapshotError.noTarget {
        } catch {
            Issue.record("expected no target, got \(error)")
        }
    }

    @Test func anAppAsleepIsInTheBackground() async throws {
        for state in [ViewProbeApp.State.background, .notResponding] {
            let source = ProbeSample.source(ProbeSample.service(state: state))
            let target = try #require(try await source.targets().first)
            #expect(target.isInBackground)
            do {
                _ = try await source.snapshot(of: target)
                Issue.record("expected the background state")
            } catch ViewSnapshotError.inBackground(let name, let message) {
                #expect(name == "Notes Demo")
                #expect(message == ViewProbeError.appNotResponding("Notes Demo").errorDescription)
            }
        }
    }

    // MARK: The chain

    /// LookinServer, then the probe, then elements with the relaunch note, as on a simulator.
    func chain(lookin: FakeLookinService, probe: FakeViewProbeService) -> ViewInspectorModel {
        let elements = ElementSnapshotSource(
            deviceName: "Test iPhone", noteForApp: { ProbeRelauncher.note(for: $0, canRelaunch: true) },
            elements: { ElementSample.root }, screenshot: { ElementSample.screenshot },
            foregroundApp: { ForegroundApp(name: "Notes Demo", bundleIdentifier: ProbeSample.bundleID) })
        let source = SnapshotSourceChain([
            LookinSnapshotSource(service: lookin, device: simulator, deviceName: "Test iPhone"),
            ProbeSample.source(probe), elements,
        ])
        let model = ViewInspectorModel(source: source, deviceName: "Test iPhone")
        model.animatesCamera = false
        return model
    }

    @Test func lookinServerComesFirst() async {
        let probe = ProbeSample.service()
        let model = chain(lookin: Sample.service(), probe: probe)
        await model.load()
        #expect(model.snapshot?.content == .views)
        #expect(model.title == "Profile")
        #expect(model.subtitle.hasPrefix("Test iPhone · Views"))
        #expect(model.note == nil)
        #expect(!probe.calls.contains { $0.name == "hierarchy" })
    }

    @Test func thenTheProbe() async {
        let model = chain(lookin: FakeLookinService(), probe: ProbeSample.service())
        await model.load()
        #expect(model.state == .loaded)
        #expect(model.snapshot?.content == .views)
        #expect(model.title == "Notes Demo")
        #expect(model.subtitle.hasPrefix("Test iPhone · Views"))
        #expect(model.snapshot?.node(id: "40")?.kind == .swiftUI)
        #expect(model.note == nil)
    }

    @Test func thenElementsWithTheRelaunchNote() async throws {
        let model = chain(lookin: FakeLookinService(), probe: FakeViewProbeService())
        await model.load()
        // Asked first; the elements are one click away.
        guard case .relaunchOffered(let offered) = model.state else {
            Issue.record("expected the relaunch offer, got \(model.state)")
            return
        }
        #expect(offered.subjectName == "Notes Demo")
        #expect(model.snapshot == nil)
        model.showElementsInstead()
        #expect(model.state == .loaded)
        #expect(model.snapshot?.content == .accessibilityElements)
        #expect(model.subtitle.hasPrefix("Test iPhone · Accessibility Elements"))
        let note = try #require(model.note)
        #expect(note.text == "Showing accessibility elements cut from a screenshot, not the app’s views. Relaunch Notes Demo from Tether to see its views.")
        #expect(note.action?.kind == ProbeRelauncher.actionKind)
    }

    @Test func aProbedAppInTheBackgroundIsReportedAsSuch() async {
        let model = chain(lookin: FakeLookinService(), probe: ProbeSample.service(state: .background))
        await model.load()
        guard case .inBackground(let name, let message) = model.state else {
            Issue.record("expected the background state, got \(model.state)")
            return
        }
        #expect(name == "Notes Demo")
        #expect(message == ViewProbeError.appNotResponding("Notes Demo").errorDescription)
    }

    @Test func reloadingRunsTheChainAgain() async {
        let lookin = FakeLookinService()
        let probe = FakeViewProbeService()
        let model = chain(lookin: lookin, probe: probe)
        await model.load()
        #expect(model.isOfferingRelaunch)
        probe.add(ProbeSample.app(), windows: ProbeSample.windows())
        await model.load()
        #expect(model.snapshot?.content == .views)
        #expect(model.title == "Notes Demo")
        lookin.add(Sample.app, windows: Sample.windows())
        await model.load()
        #expect(model.title == "Profile")
    }

    // MARK: Relaunching

    /// Records launches; `start` says whether the probe comes up in the launched app.
    final class LaunchRecorder: Sendable {
        let environments = Mutex<[[String: String]]>([])
        let probe: FakeViewProbeService
        let start: Bool

        init(probe: FakeViewProbeService, start: Bool = true) {
            self.probe = probe
            self.start = start
        }

        /// Launches like a camera-carrying simulator launch: the camera library goes after any
        /// library already being inserted.
        func launch(_ bundleID: String, _ environment: [String: String]) {
            var merged = environment
            let camera = "/Users/someone/Camera.dylib"
            merged["DYLD_INSERT_LIBRARIES"] = [environment["DYLD_INSERT_LIBRARIES"], camera].compactMap { $0 }
                .joined(separator: ":")
            environments.withLock { $0.append(merged) }
            if start {
                let count = environments.withLock { $0.count }
                probe.add(ProbeSample.app(processID: Int32(6000 + count)), windows: ProbeSample.windows())
            }
        }
    }

    let library = URL(filePath: "/Users/someone/Tether.app/Contents/Resources/TetherViewProbe.dylib")

    func relauncher(_ probe: FakeViewProbeService, _ recorder: LaunchRecorder, timeout: Duration = .seconds(2))
        -> ProbeRelauncher
    {
        ProbeRelauncher(
            service: probe, device: ProbeSample.device, library: library, timeout: timeout,
            pollInterval: .milliseconds(10)
        ) { bundleID, environment in recorder.launch(bundleID, environment) }
    }

    var action: ViewSnapshotAction {
        ViewSnapshotAction(
            kind: ProbeRelauncher.actionKind, title: ProbeRelauncher.actionTitle, subject: ProbeSample.bundleID,
            subjectName: "Notes Demo")
    }

    @Test func relaunchingInsertsTheProbeBesideTheCamera() async throws {
        let probe = FakeViewProbeService()
        let recorder = LaunchRecorder(probe: probe)
        let progress = Mutex<[String]>([])
        let app = try await relauncher(probe, recorder).relaunch(action) { text in progress.withLock { $0.append(text) } }
        #expect(app.bundleIdentifier == ProbeSample.bundleID)
        let environment = try #require(recorder.environments.withLock { $0.first })
        let inserted = try #require(environment["DYLD_INSERT_LIBRARIES"]).split(separator: ":").map(String.init)
        #expect(inserted == [library.path, "/Users/someone/Camera.dylib"])
        #expect(environment["TETHER_VIEWPROBE_BUNDLE_ID"] == ProbeSample.bundleID)
        #expect(environment["TETHER_VIEWPROBE_DIR"] != nil)
        #expect(progress.withLock { $0 } == ["Relaunching Notes Demo…", "Waiting for Notes Demo…"])
        #expect(probe.launches.map(\.bundleIdentifier) == [ProbeSample.bundleID])
    }

    @Test func anEarlierProbedProcessIsNotTheNewOne() async throws {
        let probe = ProbeSample.service()
        let recorder = LaunchRecorder(probe: probe)
        let app = try await relauncher(probe, recorder).relaunch(action) { _ in }
        #expect(app.processID != ProbeSample.app().processID)
    }

    @Test func aProbeThatNeverAnswersTimesOut() async {
        let probe = FakeViewProbeService()
        let recorder = LaunchRecorder(probe: probe, start: false)
        let started = ContinuousClock.now
        do {
            try await relauncher(probe, recorder, timeout: .milliseconds(200)).relaunch(action) { _ in }
            Issue.record("expected a failure")
        } catch ViewSnapshotError.failed(let message) {
            #expect(message == ProbeRelauncher.didNotLoad("Notes Demo"))
            #expect(message.contains("part of the system"))
        } catch {
            Issue.record("unexpected \(error)")
        }
        #expect(ContinuousClock.now - started < .seconds(2))
    }

    @Test func aFailedLaunchSaysSo() async {
        let probe = FakeViewProbeService()
        let relauncher = ProbeRelauncher(service: probe, device: ProbeSample.device, library: library) { _, _ in
            throw ViewSnapshotError.failed("The app isn’t installed.")
        }
        do {
            try await relauncher.relaunch(action) { _ in }
            Issue.record("expected a failure")
        } catch ViewSnapshotError.failed(let message) {
            #expect(message.hasPrefix("Tether couldn’t relaunch Notes Demo."))
        } catch {
            Issue.record("unexpected \(error)")
        }
    }

    @Test func aProbeErrorIsTheProbesSentence() async {
        let probe = FakeViewProbeService()
        probe.fail(with: .libraryMissing("TetherViewProbe.dylib"))
        let recorder = LaunchRecorder(probe: probe)
        do {
            try await relauncher(probe, recorder).relaunch(action) { _ in }
            Issue.record("expected a failure")
        } catch ViewSnapshotError.failed(let message) {
            #expect(message == ViewProbeError.libraryMissing("TetherViewProbe.dylib").errorDescription)
        } catch {
            Issue.record("unexpected \(error)")
        }
        #expect(recorder.environments.withLock { $0.isEmpty })
    }

    @Test func notesSayWhenRelaunchingCannotHelp() {
        #expect(ProbeRelauncher.note(for: nil, canRelaunch: true).action == nil)
        let system = ProbeRelauncher.note(
            for: ForegroundApp(name: "Settings", bundleIdentifier: "com.apple.Preferences", isSystemApp: true),
            canRelaunch: true)
        #expect(system.action == nil)
        #expect(system.text.contains("part of the system"))
        let missing = ProbeRelauncher.note(
            for: ForegroundApp(name: "Notes Demo", bundleIdentifier: ProbeSample.bundleID), canRelaunch: false)
        #expect(missing.action == nil)
        #expect(missing.text.contains("missing"))
    }

    // MARK: The model's action

    /// Elements whose note relaunches into the probe; after the relaunch the chain finds the
    /// probed app.
    func relaunchModel(probe: FakeViewProbeService, recorder: LaunchRecorder) -> ViewInspectorModel {
        let relauncher = relauncher(probe, recorder, timeout: .milliseconds(300))
        let elements = ElementSnapshotSource(
            deviceName: "Test iPhone", noteForApp: { ProbeRelauncher.note(for: $0, canRelaunch: true) },
            elements: { ElementSample.root }, screenshot: { ElementSample.screenshot },
            foregroundApp: { ForegroundApp(name: "Notes Demo", bundleIdentifier: ProbeSample.bundleID) },
            perform: { action, progress in try await relauncher.relaunch(action, progress: progress) })
        let model = ViewInspectorModel(
            source: SnapshotSourceChain([ProbeSample.source(probe), elements]), deviceName: "Test iPhone")
        model.animatesCamera = false
        return model
    }

    @Test func relaunchToInspectShowsTheViews() async throws {
        let probe = FakeViewProbeService()
        let model = relaunchModel(probe: probe, recorder: LaunchRecorder(probe: probe))
        await model.load()
        guard case .relaunchOffered(let action) = model.state else {
            Issue.record("expected the relaunch offer, got \(model.state)")
            return
        }
        await model.performNow(action)
        #expect(model.actionState == .idle)
        #expect(model.snapshot?.content == .views)
        #expect(model.title == "Notes Demo")
        #expect(model.note == nil)
    }

    @Test func aFailedRelaunchFromTheElementsStaysOnThemWithTheReason() async throws {
        let probe = FakeViewProbeService()
        let model = relaunchModel(probe: probe, recorder: LaunchRecorder(probe: probe, start: false))
        await model.load()
        model.showElementsInstead()
        let action = try #require(model.note?.action)
        await model.performNow(action)
        #expect(model.actionState == .failed(ProbeRelauncher.didNotLoad("Notes Demo")))
        #expect(model.snapshot?.content == .accessibilityElements)
        #expect(model.note?.action != nil)
        model.dismissNote()
        #expect(model.actionState == .idle)
    }
}
