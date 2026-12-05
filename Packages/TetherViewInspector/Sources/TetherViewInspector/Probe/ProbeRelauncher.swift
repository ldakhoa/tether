import Foundation
public import TetherViewProbe

/// Relaunch to Inspect: quits the app in front and launches it again with Tether's view probe
/// inserted, then waits for the probe to answer, so the next snapshot shows the app's views.
///
/// The launch itself is the device's own (`launch`), which also keeps whatever else Tether inserts
/// into the app, such as its simulator camera; the probe's variables are merged into it. Only an
/// app the person asked to inspect is relaunched this way: ordinary launches never carry the
/// probe.
public struct ProbeRelauncher: Sendable {
    /// Quits the app if it runs and launches it with `environment` added to its own.
    public typealias Launch = @Sendable (_ bundleIdentifier: String, _ environment: [String: String]) async throws -> Void

    /// What a relaunch action's `kind` is.
    public static let actionKind = "relaunch-with-view-probe"
    public static let actionTitle = "Relaunch to Inspect"

    private let service: any ViewProbeService
    private let device: ViewProbeDevice
    private let library: URL
    private let launch: Launch
    private let timeout: Duration
    private let pollInterval: Duration

    /// - Parameters:
    ///   - library: the probe library, `TetherViewProbe.dylib` (`ViewProbeLibrary.locate()`).
    ///   - timeout: how long to wait for the probe to answer after the launch.
    public init(
        service: any ViewProbeService, device: ViewProbeDevice, library: URL, timeout: Duration = .seconds(20),
        pollInterval: Duration = .milliseconds(250), launch: @escaping Launch
    ) {
        self.service = service
        self.device = device
        self.library = library
        self.timeout = timeout
        self.pollInterval = pollInterval
        self.launch = launch
    }

    /// Relaunches the action's app and waits until its probe answers. Throws a
    /// `ViewSnapshotError.failed` whose message is the probe's sentence, or says the probe did
    /// not load (apps that are part of the system, or that refuse inserted libraries).
    @discardableResult
    public func relaunch(_ action: ViewSnapshotAction, progress: @escaping @Sendable (String) -> Void) async throws
        -> ViewProbeApp
    {
        let bundleID = action.subject
        let name = action.subjectName
        func matches(_ app: ViewProbeApp) -> Bool {
            app.bundleIdentifier.caseInsensitiveCompare(bundleID) == .orderedSame
        }
        progress("Relaunching \(name)…")
        // Processes that already carry the probe (an earlier relaunch) are not the new one.
        let before = Set(((try? await service.apps(on: device)) ?? []).filter(matches).map(\.processID))
        let environment: [String: String]
        do {
            environment = try service.launchEnvironment(for: device, bundleIdentifier: bundleID, library: library)
        } catch {
            throw ViewSnapshotError.failed(error.localizedDescription)
        }
        do {
            try await launch(bundleID, environment)
        } catch let error as CancellationError {
            throw error
        } catch {
            throw ViewSnapshotError.failed("Tether couldn’t relaunch \(name). \(error.localizedDescription)")
        }
        progress("Waiting for \(name)…")
        let clock = ContinuousClock()
        let deadline = clock.now + timeout
        while true {
            try Task.checkCancellation()
            if let app = ((try? await service.apps(on: device)) ?? []).first(where: {
                matches($0) && !before.contains($0.processID) && $0.state != .notResponding
            }) {
                return app
            }
            guard clock.now < deadline else { break }
            try await Task.sleep(for: pollInterval)
        }
        throw ViewSnapshotError.failed(Self.didNotLoad(name))
    }

    static func didNotLoad(_ name: String) -> String {
        "\(name) started, but Tether’s view probe didn’t load in it. Apps that are part of the system, or that refuse inserted libraries, can’t be inspected."
    }

    // MARK: Notes

    /// What every note above accessibility elements starts with: they are not the app's views.
    public static let elementsPrefix = "Showing accessibility elements cut from a screenshot, not the app’s views."

    /// The note above a snapshot of accessibility elements on a simulator whose apps could be
    /// probed: it offers to relaunch the app in front when that can help, and says why not when
    /// it cannot.
    public static func note(for app: ForegroundApp?, canRelaunch: Bool) -> ViewSnapshotNote {
        guard let app, let bundleID = app.bundleIdentifier else {
            return ViewSnapshotNote(text: "\(elementsPrefix) Open an app to inspect its views.")
        }
        if app.isSystemApp {
            return ViewSnapshotNote(
                text: "\(elementsPrefix) Tether can’t read the views of \(app.name), which is part of the system.")
        }
        guard canRelaunch else {
            return ViewSnapshotNote(
                text: "\(elementsPrefix) Tether’s view probe is missing from this build, so it can’t read \(app.name)’s views.")
        }
        return ViewSnapshotNote(
            text: "\(elementsPrefix) Relaunch \(app.name) from Tether to see its views.",
            detail: "Relaunching quits \(app.name) and opens it again with Tether’s view probe, which reads its views. Anything not saved in it is lost.",
            action: ViewSnapshotAction(kind: actionKind, title: actionTitle, subject: bundleID, subjectName: app.name))
    }

    /// Whether `snapshot` is accessibility elements standing in for views that a relaunch would
    /// show: the window then asks first (`ViewInspectorModel.LoadState.relaunchOffered`).
    public static func offer(in snapshot: ViewSnapshot) -> ViewSnapshotAction? {
        guard snapshot.content == .accessibilityElements, let action = snapshot.note?.action,
            action.kind == actionKind
        else { return nil }
        return action
    }
}
