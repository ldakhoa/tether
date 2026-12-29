import Foundation
import Observation
import TetherCore
import TetherLookin
import TetherViewInspector
import TetherViewProbe

/// Inspect Views…: the View Inspector window, which takes the screen of a running device apart
/// layer by layer.
///
/// On iPhone and iPad simulators it tries, in order: an app that embeds LookinServer, read
/// through the app's one Lookin client (the same one the agent's `lookin_*` tools use, because
/// LookinServer serves one client per app); the app in front, when Tether launched it with its
/// view probe (Relaunch to Inspect); and the screen's accessibility elements, each drawn with its
/// part of a screenshot, with a note offering to relaunch the app with the probe. On every other
/// device whose session reads the accessibility tree (`.uiTree`) it shows the elements. In the
/// demo it shows the app the demo's devices show (`Lakeside.viewSnapshotSource`), or in the
/// unit-test host a made-up screen (`ViewSnapshot.demoSource`).
///
/// The probe goes only into apps the person relaunches from the window; ordinary launches never
/// carry it.
@Observable
@MainActor
final class ViewInspectorUI {
    /// Where the windows' snapshots come from.
    enum Source {
        /// Apps embedding LookinServer, read through this service.
        case lookin(any LookinService)
        /// The made-up screen, for every device: the demo's devices run no real apps.
        case demo
        /// One snapshot for every device: the `--demo` app's, of the app its devices show.
        case fixed(any ViewSnapshotSource)
    }

    @ObservationIgnored let source: Source
    /// The devices' sessions, for their accessibility elements; nil leaves Lookin alone.
    @ObservationIgnored private let registry: DeviceRegistry?
    /// Tether's view probe, and the library launches insert; without either, simulators show
    /// elements with no offer to relaunch.
    @ObservationIgnored private let viewProbe: (any ViewProbeService)?
    @ObservationIgnored private let probeLibrary: URL?
    /// Off in tests, where nothing may reach the screen.
    @ObservationIgnored private let showsWindows: Bool
    @ObservationIgnored private var madeWindows: ViewInspectorWindows?

    init(
        source: Source, registry: DeviceRegistry? = nil, viewProbe: (any ViewProbeService)? = nil,
        probeLibrary: URL? = ViewProbeLibrary.locate(), showsWindows: Bool = true
    ) {
        self.source = source
        self.registry = registry
        self.viewProbe = viewProbe
        self.probeLibrary = probeLibrary
        self.showsWindows = showsWindows
    }

    /// The windows, made the first time they are needed.
    var windows: ViewInspectorWindows {
        if let madeWindows { return madeWindows }
        let windows = ViewInspectorWindows(showsWindows: showsWindows)
        madeWindows = windows
        return windows
    }

    /// The note above the canvas on devices where Lookin is not tried.
    nonisolated static let elementsNote = ViewSnapshotNote(
        text: "Showing accessibility elements cut from a screenshot, not the app’s views. Tether can’t read the views of apps on this device.")

    /// Whether Tether can inspect the device's screen now: a supported device that is running.
    static func canInspect(_ device: DeviceDescriptor, capabilities: DeviceCapabilities? = nil) -> Bool {
        isSupported(device, capabilities: capabilities) && device.isBooted
    }

    /// Whether Tether can inspect the device's screen when it runs: an iPhone or iPad simulator,
    /// whose apps may embed LookinServer, or a device whose session reads the accessibility tree.
    /// `capabilities` are the session's, when one is open (an empty set is taken as not yet
    /// known); without them, simulators and Android emulators always read the tree, and a real
    /// device only with the input driver installed, which only its session can tell.
    static func isSupported(_ device: DeviceDescriptor, capabilities: DeviceCapabilities? = nil) -> Bool {
        if triesLookin(device) { return true }
        if let capabilities, !capabilities.isEmpty { return capabilities.contains(.uiTree) }
        return device.kind == .simulator || device.kind == .emulator
    }

    /// Whether Lookin is asked first: LookinServer in a simulator app listens on this Mac's
    /// loopback; real devices would need a port forward.
    static func triesLookin(_ device: DeviceDescriptor) -> Bool {
        device.kind == .simulator && (device.platform == .iOS || device.platform == .iPadOS)
    }

    /// Opens the device's View Inspector window, or brings it forward with a new snapshot.
    @discardableResult
    func showViews(of device: DeviceDescriptor) -> ViewInspectorModel {
        let key = Self.windowKey(device)
        let model: ViewInspectorModel
        switch source {
        case .lookin(let service):
            model = windows.show(key: key, deviceName: device.name, source: self.source(for: device, lookin: service))
        case .demo:
            model = windows.show(key: key, deviceName: device.name, source: ViewSnapshot.demoSource)
        case .fixed(let snapshot):
            model = windows.show(key: key, deviceName: device.name, source: snapshot)
        }
        windows.deviceChanged(key: key, isRunning: device.isBooted)
        return model
    }

    /// On iPhone and iPad simulators: Lookin, then the probe, then the elements offering to
    /// relaunch the app in front with the probe. The elements alone elsewhere.
    func source(for device: DeviceDescriptor, lookin service: any LookinService) -> any ViewSnapshotSource {
        let id = device.id
        let lookinDevice = LookinDevice.simulator(id.rawValue)
        guard let registry else {
            return LookinSnapshotSource(service: service, device: lookinDevice, deviceName: device.name)
        }
        guard Self.triesLookin(device) else {
            let note = Self.elementsNote
            return Self.elementSource(for: device, registry: registry, note: { _ in note })
        }
        let foregroundBundleID: @Sendable () async throws -> String? = {
            try await registry.session(for: id).foregroundApp()?.bundleID
        }
        let lookin = LookinSnapshotSource(
            service: service, device: lookinDevice, deviceName: device.name,
            foregroundBundleIdentifier: foregroundBundleID)
        var sources: [any ViewSnapshotSource] = [lookin]
        var relauncher: ProbeRelauncher?
        if let viewProbe {
            let probeDevice = ViewProbeDevice.simulator(device.id.rawValue)
            sources.append(
                ProbeSnapshotSource(
                    service: viewProbe, device: probeDevice, deviceName: device.name,
                    foregroundBundleIdentifier: foregroundBundleID))
            if let probeLibrary {
                let launch: ProbeRelauncher.Launch = { bundleID, environment in
                    let session = try await registry.session(for: id)
                    try await ViewInspectorUI.relaunch(bundleID, environment: environment, on: session)
                }
                relauncher = ProbeRelauncher(service: viewProbe, device: probeDevice, library: probeLibrary, launch: launch)
            }
        }
        let canRelaunch = relauncher != nil
        let note: ElementSnapshotSource.Note = { ProbeRelauncher.note(for: $0, canRelaunch: canRelaunch) }
        var perform: ElementSnapshotSource.Perform?
        if let relauncher {
            perform = { action, progress in try await relauncher.relaunch(action, progress: progress) }
        }
        sources.append(Self.elementSource(for: device, registry: registry, note: note, perform: perform))
        return SnapshotSourceChain(sources)
    }

    /// Quits the app and launches it again through the session's own launch, with the probe's
    /// variables added. An app given the simulator camera keeps it: the camera's library is
    /// inserted after the probe's.
    nonisolated static func relaunch(_ bundleID: String, environment: [String: String], on session: any DeviceSession)
        async throws
    {
        let options = AppLaunchOptions(environment: environment, terminateRunning: true)
        PersonInput.shared.note(session.device.id)
        if let camera = session as? any CameraFeedSession, camera.cameraFeedStatus.source != nil {
            try await camera.launchAppWithCamera(bundleID: bundleID, options: options)
        } else {
            _ = try await session.launchApp(bundleID: bundleID, options: options)
        }
    }

    /// The device's accessibility elements, read from its session, which must report `.uiTree`.
    static func elementSource(
        for device: DeviceDescriptor, registry: DeviceRegistry,
        note: @escaping ElementSnapshotSource.Note = { _ in nil }, perform: ElementSnapshotSource.Perform? = nil
    ) -> ElementSnapshotSource {
        let id = device.id
        @Sendable func session() async throws -> (any DeviceSession)? {
            let session = try await registry.session(for: id)
            return session.capabilities.contains(.uiTree) ? session : nil
        }
        return ElementSnapshotSource(
            deviceName: device.name, noteForApp: note,
            elements: { try await session()?.uiTree().screenElement },
            screenshot: {
                guard let shot = try await session()?.screenshot() else { return nil }
                return ScreenImage(image: shot.image, pointSize: shot.pointSize, scale: shot.scale)
            },
            foregroundApp: {
                guard let app = try await session()?.foregroundApp() else { return nil }
                return ForegroundApp(name: app.name, bundleIdentifier: app.bundleID, isSystemApp: app.isSystemApp)
            }, perform: perform)
    }

    /// The model of the device's open window, if any.
    func model(for device: DeviceDescriptor) -> ViewInspectorModel? {
        madeWindows?.model(key: Self.windowKey(device))
    }

    /// A device started or shut down; an open View Inspector window follows.
    func deviceChanged(_ device: DeviceDescriptor) {
        madeWindows?.deviceChanged(key: Self.windowKey(device), isRunning: device.isBooted)
    }

    /// The first view, in outline order, whose class or text is `query`; nil for "none" or an
    /// empty query. For launch arguments that open the window with a view selected.
    static func firstNode(matching query: String, in snapshot: ViewSnapshot) -> ViewSnapshotNode? {
        let query = query.trimmingCharacters(in: .whitespaces)
        guard !query.isEmpty, query.lowercased() != "none" else { return nil }
        return snapshot.nodes.first { $0.subtitle == query || $0.className == query }
    }

    /// Windows are keyed by the device's identifier, which for a simulator is also how the Lookin
    /// client names it.
    private static func windowKey(_ device: DeviceDescriptor) -> String {
        device.id.rawValue
    }
}

extension UIElement {
    /// The element as the View Inspector takes it.
    fileprivate var screenElement: ScreenElement {
        ScreenElement(
            role: role, label: label, value: value, identifier: identifier, hint: hint, frame: frame,
            isEnabled: isEnabled, traits: traits, children: children.map(\.screenElement))
    }
}
