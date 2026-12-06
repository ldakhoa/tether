import AppKit
import Foundation
import Synchronization
import SwiftUI
import Testing
import TetherLookin
import TetherViewProbe
import TetherViewProbeTesting

@testable import TetherViewInspector

/// On a simulator whose app could be probed, the window asks to relaunch the app before showing
/// its accessibility elements, which are a screenshot cut up rather than its views; the person
/// can still choose them, and the choice holds while that app is in front.
@MainActor @Suite(.serialized) struct RelaunchOfferTests {
    /// The app in front, which a test can change.
    final class Front: Sendable {
        let app: Mutex<ForegroundApp?>
        init(_ app: ForegroundApp?) { self.app = Mutex(app) }
        func set(_ app: ForegroundApp?) { self.app.withLock { $0 = app } }
    }

    nonisolated static let notesDemo = ForegroundApp(name: "Notes Demo", bundleIdentifier: ProbeSample.bundleID)
    nonisolated static let notes = ForegroundApp(name: "Notes Demo", bundleIdentifier: "dev.example.Notes")
    nonisolated static let library = URL(filePath: "/Users/someone/Tether.app/Contents/Resources/TetherViewProbe.dylib")

    /// The probe, then elements whose note relaunches into it. `start`: whether the probe comes
    /// up in the relaunched app; `hang`: whether the launch never returns.
    func model(
        front: Front, probe: FakeViewProbeService = FakeViewProbeService(), canRelaunch: Bool = true,
        start: Bool = true, hang: Bool = false
    ) -> ViewInspectorModel {
        let relauncher = ProbeRelauncher(
            service: probe, device: ProbeSample.device, library: Self.library, timeout: .milliseconds(200),
            pollInterval: .milliseconds(10)
        ) { _, _ in
            if hang { try await Task.sleep(for: .seconds(3600)) }
            if start { probe.add(ProbeSample.app(processID: 7001), windows: ProbeSample.windows()) }
        }
        let elements = ElementSnapshotSource(
            deviceName: "Test iPad", noteForApp: { ProbeRelauncher.note(for: $0, canRelaunch: canRelaunch) },
            elements: { ElementSample.root }, screenshot: { ElementSample.screenshot },
            foregroundApp: { front.app.withLock { $0 } },
            perform: { action, progress in try await relauncher.relaunch(action, progress: progress) })
        let source = SnapshotSourceChain([
            ProbeSnapshotSource(
                service: probe, device: ProbeSample.device, deviceName: "Test iPad",
                foregroundBundleIdentifier: { front.app.withLock { $0?.bundleIdentifier } }),
            elements,
        ])
        let model = ViewInspectorModel(source: source, deviceName: "Test iPad")
        model.animatesCamera = false
        return model
    }

    func offered(_ model: ViewInspectorModel) -> ViewSnapshotAction? {
        if case .relaunchOffered(let action) = model.state { action } else { nil }
    }

    @Test func anAppThatCouldBeProbedIsOfferedARelaunchFirst() async throws {
        let model = model(front: Front(Self.notesDemo))
        await model.load()
        let action = try #require(offered(model))
        #expect(action.kind == ProbeRelauncher.actionKind)
        #expect(action.subject == ProbeSample.bundleID)
        #expect(action.subjectName == "Notes Demo")
        // Nothing is shown behind the offer: no outline, no selection, no canvas.
        #expect(model.snapshot == nil)
        #expect(model.nodeCount == 0)
        #expect(model.rows.isEmpty)
        #expect(model.scene.isEmpty)
        #expect(model.selectedID == nil)
        model.stop()
    }

    @Test func choosingTheElementsShowsThemWithTheirNote() async throws {
        let model = model(front: Front(Self.notesDemo))
        await model.load()
        model.showElementsInstead()
        #expect(model.state == .loaded)
        #expect(model.snapshot?.content == .accessibilityElements)
        #expect(model.subtitle.contains("Accessibility Elements"))
        let note = try #require(model.note)
        #expect(note.text.hasPrefix("Showing accessibility elements cut from a screenshot, not the app’s views."))
        #expect(note.action?.kind == ProbeRelauncher.actionKind)
        model.stop()
    }

    @Test func theChoiceHoldsAcrossReloads() async {
        let model = model(front: Front(Self.notesDemo))
        await model.load()
        model.showElementsInstead()
        await model.load()
        #expect(model.state == .loaded)
        #expect(model.snapshot?.content == .accessibilityElements)
        model.stop()
    }

    @Test func anotherAppInFrontIsAskedAboutAgain() async throws {
        let front = Front(Self.notesDemo)
        let model = model(front: front)
        await model.load()
        model.showElementsInstead()
        front.set(Self.notes)
        await model.load()
        #expect(offered(model)?.subjectName == "Notes Demo")
        // Back to the first app: the choice went with the change.
        front.set(Self.notesDemo)
        await model.load()
        #expect(offered(model)?.subjectName == "Notes Demo")
        model.stop()
    }

    @Test func relaunchingFromTheOfferShowsTheViews() async throws {
        let model = model(front: Front(Self.notesDemo))
        await model.load()
        let action = try #require(offered(model))
        await model.performNow(action)
        #expect(model.actionState == .idle)
        #expect(model.state == .loaded)
        #expect(model.snapshot?.content == .views)
        #expect(model.note == nil)
        model.stop()
    }

    @Test func aFailedRelaunchStaysOnTheOfferWithTheReason() async throws {
        let model = model(front: Front(Self.notesDemo), start: false)
        await model.load()
        let action = try #require(offered(model))
        await model.performNow(action)
        // Not quietly the elements: still asking, with why, and both choices.
        #expect(offered(model) == action)
        #expect(model.actionState == .failed(ProbeRelauncher.didNotLoad("Notes Demo")))
        #expect(!ProbeRelauncher.didNotLoad("Notes Demo").contains("accessibility elements"))
        model.showElementsInstead()
        #expect(model.snapshot?.content == .accessibilityElements)
        #expect(model.actionState == .idle)
        model.stop()
    }

    @Test func whileRelaunchingTheOfferShowsWhatIsHappening() async throws {
        let model = model(front: Front(Self.notesDemo), hang: true)
        await model.load()
        let action = try #require(offered(model))
        model.perform(action)
        await waitUntil { model.actionState == .running("Relaunching Notes Demo…") }
        #expect(model.actionState == .running("Relaunching Notes Demo…"))
        #expect(model.isOfferingRelaunch)
        model.stop()
    }

    @Test func whereRelaunchingCannotHelpTheElementsComeStraightAway() async throws {
        // A system app in front.
        let system = model(front: Front(ForegroundApp(name: "Settings", bundleIdentifier: "com.apple.Preferences", isSystemApp: true)))
        await system.load()
        #expect(system.state == .loaded)
        #expect(system.note?.action == nil)
        #expect(system.note?.text.contains("part of the system") == true)
        system.stop()
        // The probe library missing from the build.
        let missing = model(front: Front(Self.notesDemo), canRelaunch: false)
        await missing.load()
        #expect(missing.state == .loaded)
        #expect(missing.note?.text.contains("missing") == true)
        missing.stop()
        // No app in front.
        let home = model(front: Front(nil))
        await home.load()
        #expect(home.state == .loaded)
        #expect(home.note?.action == nil)
        home.stop()
        // A device whose apps cannot be probed: elements only, with a fixed note.
        let device = ViewInspectorModel(
            source: ElementSnapshotSource(
                deviceName: "Test iPhone",
                note: ViewSnapshotNote(text: "\(ProbeRelauncher.elementsPrefix) Tether can’t read the views of apps on this device."),
                elements: { ElementSample.root }, screenshot: { ElementSample.screenshot },
                foregroundApp: { Self.notesDemo }),
            deviceName: "Test iPhone")
        await device.load()
        #expect(device.state == .loaded)
        #expect(device.snapshot?.content == .accessibilityElements)
        device.stop()
    }

    // MARK: Layout and rendering

    @Test func theOfferFitsTheNarrowestCanvas() async {
        let action = ProbeRelauncher.note(
            for: ForegroundApp(name: "Notes Demo With A Long Name", bundleIdentifier: "com.example.Notes"), canRelaunch: true
        ).action!
        let width = ViewInspectorView.Layout.canvasMinimumWidth
        let states: [ViewInspectorModel.ActionState] = [
            .idle, .running("Waiting for Notes Demo With A Long Name…"), .failed(ProbeRelauncher.didNotLoad("Notes Demo With A Long Name")),
        ]
        for state in states {
            let controller = NSHostingController(rootView: RelaunchOfferView(action: action, actionState: state))
            let size = controller.sizeThatFits(in: CGSize(width: width, height: 10_000))
            #expect(size.width <= width, "\(state): \(size)")
            #expect(size.height < 520, "\(state): \(size)")
        }
    }
}

extension RenderTests {
    /// The offer to relaunch filling the canvas: waiting for a choice, relaunching, and after a
    /// failed relaunch, in light and dark.
    @Test func relaunchOffer() async throws {
        for (state, dark) in [("idle", false), ("idle", true), ("relaunching", false), ("relaunching", true), ("failed", false), ("failed", true)] {
            let tests = RelaunchOfferTests()
            let model = tests.model(
                front: RelaunchOfferTests.Front(RelaunchOfferTests.notesDemo), start: false, hang: state == "relaunching")
            await model.load()
            let action = try #require(tests.offered(model))
            switch state {
            case "relaunching":
                model.perform(action)
                await waitUntil { model.actionState == .running("Relaunching Notes Demo…") }
            case "failed":
                await model.performNow(action)
            default:
                break
            }
            let window = window(for: model, size: ViewInspectorView.Layout.defaultWindow, dark: dark)
            try await settle()
            #expect(model.isOfferingRelaunch)
            if let folder, let data = png(of: window) {
                try data.write(to: folder.appending(path: "view-inspector-relaunch-\(state)-\(dark ? "dark" : "light").png"))
            }
            model.stop()
        }
    }
}
