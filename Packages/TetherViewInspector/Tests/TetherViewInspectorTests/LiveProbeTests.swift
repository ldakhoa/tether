import AppKit
import Foundation
import Testing
import TetherViewProbe

@testable import TetherViewInspector

/// Against a real app: relaunches the view probe's fixture app on the simulator named by
/// TETHER_LIVE_PROBE_UDID with the probe inserted, reads it through `ProbeSnapshotSource`, and
/// renders the window with a constraint drawn to TETHER_RENDER_DIR. Skipped without the variable;
/// run it inside `Scripts/with-simulator.sh` on a `TetherTest-` simulator with the fixture
/// (`dev.tether.ViewProbeFixture`) installed and TETHER_VIEWPROBE_LIBRARY naming the built probe
/// (`Scripts/build-view-probe.sh`).
extension RenderTests {
    nonisolated static var liveUDID: String? { ProcessInfo.processInfo.environment["TETHER_LIVE_PROBE_UDID"] }

    @Test(.enabled(if: liveUDID != nil)) func liveFixtureThroughTheProbe() async throws {
        let udid = try #require(Self.liveUDID)
        let bundleID = "dev.tether.ViewProbeFixture"
        // TETHER_VIEWPROBE_LIBRARY names the built library.
        let library = try #require(ViewProbeLibrary.locate())
        let client = ViewProbeClient()
        let device = ViewProbeDevice.simulator(udid)
        let relauncher = ProbeRelauncher(service: client, device: device, library: library) { bundleID, environment in
            // What a simulator session's launch does: the variables go to the app as SIMCTL_CHILD_.
            let process = Process()
            process.executableURL = URL(filePath: "/usr/bin/xcrun")
            process.arguments = ["simctl", "launch", "--terminate-running-process", udid, bundleID]
            var variables = ProcessInfo.processInfo.environment
            for (key, value) in environment { variables["SIMCTL_CHILD_" + key] = value }
            process.environment = variables
            try process.run()
            process.waitUntilExit()
            guard process.terminationStatus == 0 else { throw ViewSnapshotError.failed("simctl launch failed") }
        }
        let action = ViewSnapshotAction(
            kind: ProbeRelauncher.actionKind, title: ProbeRelauncher.actionTitle, subject: bundleID,
            subjectName: "Fixture")
        try await relauncher.relaunch(action) { print("live: \($0)") }

        let source = ProbeSnapshotSource(
            service: client, device: device, deviceName: "TetherTest-ViewInspector",
            foregroundBundleIdentifier: { bundleID })
        let model = ViewInspectorModel(source: source, deviceName: "TetherTest-ViewInspector")
        model.animatesCamera = false
        // The first screen can take a while to appear.
        let deadline = ContinuousClock.now + .seconds(20)
        await model.load()
        while model.snapshot?.nodes.contains(where: { $0.subtitle == "A card with constraints" }) != true,
            ContinuousClock.now < deadline
        {
            try await Task.sleep(for: .milliseconds(250))
            await model.load()
        }
        #expect(model.state == .loaded)
        let snapshot = try #require(model.snapshot)
        print("live: \(snapshot.nodes.count) nodes, levels 0–\(snapshot.maxLevel)")
        if let folder, let app = try await client.apps(on: device).first(where: { $0.bundleIdentifier == bundleID }) {
            // The raw tree beside the renders, for checking frames and levels by hand.
            let hierarchy = try await client.hierarchy(of: app)
            let levels = Dictionary(uniqueKeysWithValues: snapshot.nodes.map { ($0.id, $0.level) })
            let lines = hierarchy.flattened().map { placed -> String in
                let node = placed.node
                var line = String(repeating: "  ", count: placed.depth) + "\(node.name) #\(node.id) \(node.kind.rawValue)"
                line += " frame=\(node.frame) screen=\(placed.screenFrame) bounds=\(node.bounds)"
                if let transform = node.transform { line += " transform=\(transform.matrix)" }
                if node.clipsToBounds { line += " clips" }
                if node.isHidden { line += " hidden" }
                if node.alpha < 1 { line += " alpha=\(node.alpha)" }
                if let color = node.backgroundColor { line += " bg=\(color.hex)" }
                line += " level=\(levels[String(node.id)] ?? -1)"
                return line
            }
            try lines.joined(separator: "\n").write(
                to: folder.appending(path: "view-inspector-live-hierarchy.txt"), atomically: true, encoding: .utf8)
        }
        await waitUntil(timeout: .seconds(20)) { !model.isLoadingImages }
        let label = try #require(snapshot.nodes.first { $0.subtitle == "A card with constraints" })
        model.select(label.id)
        await waitUntil(timeout: .seconds(10)) { if case .loaded = model.details { true } else { false } }
        guard case .loaded(let sections) = model.details else { return }
        print("live: sections \(sections.map(\.title))")
        #expect(sections.contains { $0.id == "constraints-horizontal" })
        for section in sections where section.id.hasPrefix("constraints-") {
            for row in section.rows { print("live:   \(row.title)  [draws: \(row.constraint?.label ?? "-")]") }
        }
        let row = try #require(sections.first { $0.id == "constraints-horizontal" }?.rows.first { $0.constraint != nil })
        model.toggleConstraint(row.id)
        for (name, mode) in [("3d", ViewInspectorModel.CanvasMode.threeD), ("2d", .twoD)] {
            model.mode = mode
            let window = window(for: model, size: NSSize(width: 1280, height: 860), dark: false)
            try await settle()
            guard let folder else { continue }
            let data = try #require(png(of: window))
            try data.write(to: folder.appending(path: "view-inspector-live-fixture-\(name).png"))
        }
        model.stop()
    }
}
