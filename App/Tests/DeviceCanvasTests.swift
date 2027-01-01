import AppKit
import Foundation
import SwiftUI
import Synchronization
import Testing
import TetherAgent
import TetherCore
import TetherCoreTesting
import TetherTheme
@testable import Tether

/// The device canvas's arithmetic: arranging a row, placing, resizing and finding devices, and
/// the viewport's fitting and zooming.
struct DeviceCanvasLayoutTests {
    @Test func arrangesARowCentredOnTheOriginWithEvenGaps() {
        let sizes = [CGSize(width: 100, height: 200), CGSize(width: 50, height: 50), CGSize(width: 300, height: 400)]
        let placements = DeviceCanvasLayout.arrange(sizes, gap: 120)
        #expect(placements.map(\.center) == [CGPoint(x: -295, y: 0), CGPoint(x: -100, y: 0), CGPoint(x: 195, y: 0)])
        #expect(placements.allSatisfy { $0.scale == 1 })
        let frames = zip(placements, sizes).map { $0.frame(for: $1) }
        #expect(frames[1].minX - frames[0].maxX == 120)
        #expect(frames[2].minX - frames[1].maxX == 120)
        #expect(frames[0].minX == -frames[2].maxX)
        #expect(DeviceCanvasLayout.arrange([]).isEmpty)
    }

    @Test func placesANewDeviceRightOfTheOthersOnTheRow() {
        let frames = [CGRect(x: -100, y: -200, width: 200, height: 400), CGRect(x: 300, y: -50, width: 100, height: 100)]
        let placement = DeviceCanvasLayout.placementForNewDevice(of: CGSize(width: 60, height: 80), beside: frames, scale: 2)
        #expect(placement.scale == 2)
        #expect(placement.center == CGPoint(x: 400 + 240 + 60, y: 0))
        #expect(DeviceCanvasLayout.placementForNewDevice(of: CGSize(width: 60, height: 80), beside: []).center == .zero)
    }

    @Test func resizingByTheCornerKeepsTheTopLeftAndTheShape() {
        let size = CGSize(width: 100, height: 200)
        let placement = DeviceCanvasPlacement(center: .zero)
        let bigger = DeviceCanvasLayout.resized(placement, size: size, draggingBottomRightTo: CGPoint(x: 150, y: 0))
        #expect(bigger.scale == 2)
        #expect(bigger.frame(for: size).origin == CGPoint(x: -50, y: -100))
        // Never smaller than the minimum side, nor larger than the maximum scale.
        let tiny = DeviceCanvasLayout.resized(placement, size: size, draggingBottomRightTo: CGPoint(x: -50, y: -100))
        #expect(max(tiny.frame(for: size).width, tiny.frame(for: size).height) == DeviceCanvasLayout.minimumSide)
        let huge = DeviceCanvasLayout.resized(placement, size: size, draggingBottomRightTo: CGPoint(x: 10_000, y: 10_000))
        #expect(huge.scale == DeviceCanvasLayout.maximumScale)
    }

    @Test func fittingCentresTheContentAsLargeAsTheAreaAllows() {
        let content = CGRect(x: 0, y: 0, width: 200, height: 100)
        let area = CGRect(x: 0, y: 40, width: 1000, height: 600)
        let fitted = DeviceCanvasViewport.fitting(content, in: area, margin: 50, maximumZoom: 10)
        #expect(fitted.zoom == 4.5)
        #expect(fitted.viewPoint(forCanvas: CGPoint(x: 100, y: 50)) == CGPoint(x: 500, y: 340))
        // A small device is not blown up past its own size.
        #expect(DeviceCanvasViewport.fitting(content, in: area, margin: 50).zoom == 1)
    }

    @Test func zoomingKeepsThePointUnderTheAnchorStill() {
        let viewport = DeviceCanvasViewport(zoom: 1.3, offset: CGPoint(x: 10, y: -20))
        let anchor = CGPoint(x: 240, y: 170)
        let before = viewport.canvasPoint(forView: anchor)
        let zoomed = viewport.zoomed(by: 1.7, about: anchor)
        #expect(abs(zoomed.zoom - 1.3 * 1.7) < 0.000_001)
        let after = zoomed.canvasPoint(forView: anchor)
        #expect(abs(after.x - before.x) < 0.0001 && abs(after.y - before.y) < 0.0001)
        // Pinching stops at the ends of the range.
        #expect(viewport.zoomed(by: 100, about: anchor).zoom == DeviceCanvasViewport.zoomRange.upperBound)
        #expect(DeviceCanvasViewport.zoomIn(from: DeviceCanvasViewport.zoomRange.upperBound) == nil)
        #expect(DeviceCanvasViewport.zoomOut(from: 1) == 0.8)
    }

    @Test func viewAndCanvasPointsRoundTrip() {
        let viewport = DeviceCanvasViewport(zoom: 0.4, offset: CGPoint(x: 300, y: 200))
        let point = CGPoint(x: -120, y: 75)
        #expect(viewport.canvasPoint(forView: viewport.viewPoint(forCanvas: point)) == point)
        #expect(viewport.panned(by: CGVector(dx: 5, dy: -7)).offset == CGPoint(x: 305, y: 193))
    }
}

/// Which devices stand on the canvas, what is selected, and what is kept between launches.
@MainActor
struct DeviceCanvasModelTests {
    private static func device(_ id: String, _ platform: DevicePlatform = .iOS, state: DeviceState = .booted) -> DeviceDescriptor {
        DeviceDescriptor(id: DeviceID(id), name: "Test \(id)", kind: platform == .android ? .emulator : .simulator,
                         platform: platform, osVersion: "26.0", modelName: "Test", state: state, backendID: "test")
    }

    private static let list = [
        device("a"), device("b", .iPadOS), device("c", .watchOS), device("d", .android), device("e"),
        device("f", state: .shutdown),
    ]

    private static func sizes(_ device: DeviceDescriptor) -> CGSize {
        switch device.platform {
        case .iPadOS: CGSize(width: 850, height: 1210)
        case .watchOS: CGSize(width: 230, height: 280)
        default: CGSize(width: 430, height: 900)
        }
    }

    private func make(_ list: [DeviceDescriptor] = list, store: UserDefaults? = nil, shown: Bool = false) -> (DeviceListModel, DeviceCanvasModel) {
        let devices = DeviceListModel(registry: DeviceRegistry(backends: []), store: nil)
        let canvas = DeviceCanvasModel(devices: devices, store: store, showsAtLaunch: shown)
        canvas.estimatedDrawingSize = Self.sizes
        devices.apply(list)
        canvas.devicesChanged(from: [], to: list)
        canvas.setFitArea(CGRect(x: 0, y: 50, width: 1200, height: 700))
        return (devices, canvas)
    }

    private func withDefaults(_ body: (UserDefaults) throws -> Void) throws {
        let suite = "DeviceCanvasTests-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        try body(defaults)
    }

    @Test func aPrivateComparisonUsesOnlySelectionOrderAndNeverOffersARetry() throws {
        let report = try JSONDecoder().decode(CanvasComparison.self, from: Data("""
            {"flows":[{"device":"Device 1","status":"passed","steps":[]},
                      {"device":"Device 2","status":"failed","problem":{"kind":"product"},
                       "artifacts":"test","steps":[]}]}
            """.utf8))
        #expect(report.matches(["a", "d"]))
        #expect(!report.matches(["d"]))
        #expect(report.flows.last?.failure == nil)
    }

    @Test func comparisonRequiresTheLocalListenerToStillBeRunning() async throws {
        let folder = URL(filePath: "/tmp/tether-canvas-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: folder) }
        let socket = folder.appending(path: "mcp.sock")
        let listener = TetherAgentServer(
            registry: DeviceRegistry(backends: []), approvals: FixedApprovalProvider(.deny),
            socketURL: socket, serverVersion: "test"
        )
        let stopped = ServerModel(server: listener, address: socket)
        #expect(stopped.clientEndpoint == .stopped)
        #expect(CanvasComparison.unavailableReason(stopped.clientEndpoint) != nil)
        try await listener.start()
        let active = ServerModel(server: listener, address: socket)
        #expect(active.clientEndpoint == .listening(socket))
        #expect(CanvasComparison.unavailableReason(active.clientEndpoint) == nil)
        await listener.stop()
        // Even before the observed status updates, dispatch must check the listener.
        #expect(active.isRunning)
        #expect(active.clientEndpoint == .stopped)
        let outcome = try await CanvasComparison.dispatch(
            endpoint: active.clientEndpoint, file: folder.appending(path: "fixture.yaml"),
            ids: ["a", "d"], failure: nil, registrations: ["a": "first", "d": "second"]
        ) { _ in
            Issue.record("A stopped listener cannot accept a comparison")
            return ProcessOutcome(status: 1)
        }
        #expect(outcome == nil)
    }

    @Test func comparingUsesOnlyTheBundledClientAndExactLocalTargets() async throws {
        let socket = URL.temporaryDirectory.appending(path: "test.sock")
        let file = URL.temporaryDirectory.appending(path: "fixture.yaml")
        let rows = ["a": "first", "d": "second"]
        let requests = Mutex<[ProcessRequest]>([])
        let run: ProcessRunner = { command in
            requests.withLock { $0.append(command) }
            return ProcessOutcome(status: 0)
        }
        _ = try await CanvasComparison.dispatch(
            endpoint: .listening(socket), file: file, ids: ["a", "d"], failure: nil, registrations: rows, run: run
        )
        _ = try await CanvasComparison.dispatch(
            endpoint: .listening(socket), file: file, ids: ["d"], failure: "failure.json",
            registrations: ["d": "second"], run: run
        )
        let commands = requests.withLock { $0 }
        try #require(commands.count == 2)
        for command in commands {
            #expect(command.executable == CommandLineToolInstaller.bundledTool(inAppBundle: Bundle.main.bundleURL))
            #expect(command.arguments.dropFirst(3).prefix(3) == ["--no-launch", "--socket", socket.path(percentEncoded: false)])
            #expect(!command.inheritEnvironment)
        }
        let request = commands[0]
        let snapshot = try #require(request.environment["TETHER_CANVAS_REGISTRATIONS"])
        #expect(try JSONDecoder().decode([String: String].self, from: Data(snapshot.utf8)) == rows)
        #expect(request.arguments.suffix(6) == ["--device", "a", "--device", "d", "--each-device", "--exact-devices"])
        let retry = commands[1]
        #expect(retry.arguments.suffix(5) == ["--device", "d", "--rerun-failed", "failure.json", "--after-reset"])
    }

    @Test func aComparisonChecksTheWholePairBeforeAddingEitherDevice() {
        let (devices, canvas) = make()
        let rows = Self.list.map { CanvasComparison.Row(device: $0, registration: $0.id.rawValue, current: { true }) }
        func start(_ id: DeviceID, registration: String? = nil) {
            let second = CanvasComparison.Choice(id: id, registration: registration ?? id.rawValue)
            canvas.startComparison([rows[0].choice, second], rows: rows)
        }
        for second: DeviceID in ["a", "c", "missing"] {
            start(second)
            #expect(canvas.members.isEmpty)
        }
        #expect(canvas.comparisonPair(["a", "f"])?.filter { !$0.isBooted }.map(\.id) == ["f"])
        start("f", registration: "previous")
        start("d", registration: "previous")
        #expect(canvas.members.isEmpty)
        start("d")
        #expect(canvas.members == ["a", "d"])
        devices.apply(Self.list.filter { $0.id != "d" })
        #expect(canvas.comparisonPair(["a", "d"]) == nil)
    }

    @Test func aStoppedSelectionSurvivesOnlyTheSameRegistrationStarting() {
        let stopped = CanvasComparison.Row(device: Self.device("a", state: .shutdown), registration: "first", current: { true })
        let choice = stopped.choice
        let running = CanvasComparison.Row(device: Self.device("a"), registration: "first", current: { true })
        let stale = CanvasComparison.Row(device: Self.device("a"), registration: "first", current: { false })
        let replacement = CanvasComparison.Row(device: Self.device("a"), registration: "second", current: { true })
        #expect(stopped.matches(choice))
        #expect(running.matches(choice))
        #expect(!stale.matches(choice))
        #expect(!replacement.matches(choice))
        #expect(replacement.matches(replacement.choice))
    }

    @Test func showingAnEmptyCanvasTakesUpToFourRunningDevicesInSidebarOrder() {
        let (devices, canvas) = make()
        canvas.show()
        let running = devices.bootedDevices.map(\.id)
        #expect(canvas.members == Array(running.prefix(4)))
        #expect(canvas.members.count == 4)
        #expect(!canvas.members.contains("f"))
        #expect(canvas.members.allSatisfy { canvas.placements[$0] != nil })
        #expect(devices.selection.map(canvas.contains) == true)
    }

    @Test func aCanvasShownBeforeAnyDeviceRunsTakesThemWhenTheyArrive() {
        let devices = DeviceListModel(registry: DeviceRegistry(backends: []), store: nil)
        let canvas = DeviceCanvasModel(devices: devices, store: nil, showsAtLaunch: true)
        #expect(canvas.isShown && canvas.members.isEmpty)
        devices.apply(Self.list)
        canvas.devicesChanged(from: [], to: Self.list)
        #expect(canvas.members.count == 4)
    }

    @Test func addingPutsADeviceRightOfTheOthersAndSelectsIt() throws {
        let (devices, canvas) = make()
        canvas.add("a")
        canvas.add("b")
        #expect(canvas.isShown)
        #expect(canvas.members == ["a", "b"])
        #expect(devices.selection == "b")
        let a = try #require(canvas.frame(of: "a"))
        let b = try #require(canvas.frame(of: "b"))
        #expect(b.minX - a.maxX == DeviceCanvasLayout.gap)
        // Adding one already there only selects it.
        canvas.add("a")
        #expect(canvas.members == ["a", "b"])
        #expect(devices.selection == "a")
        // A device this Mac does not list is not added.
        canvas.add("missing")
        #expect(canvas.members == ["a", "b"])
    }

    @Test func aDeviceDroppedOnTheCanvasGoesWhereItWasDropped() throws {
        let (devices, canvas) = make()
        canvas.add("a")
        let viewport = canvas.viewport
        canvas.add("b", centeredAt: CGPoint(x: 900, y: -300))
        #expect(canvas.members == ["a", "b"])
        #expect(devices.selection == "b")
        let b = try #require(canvas.frame(of: "b"))
        #expect(CGPoint(x: b.midX, y: b.midY) == CGPoint(x: 900, y: -300))
        // The canvas does not move under the pointer that dropped it.
        #expect(canvas.viewport == viewport)
    }

    @Test func clickingTheEmptySpaceSelectsNothingAndKeepsTheCanvas() {
        let (devices, canvas) = make()
        canvas.add("a")
        canvas.add("b")
        canvas.deselect()
        #expect(devices.selection == nil)
        canvas.selectionChanged(to: nil)
        #expect(canvas.isShown)
        #expect(canvas.members == ["a", "b"])
        // A new device list does not select a device again.
        devices.apply(Self.list)
        canvas.devicesChanged(from: Self.list, to: Self.list, previousSelection: nil)
        #expect(devices.selection == nil)
        canvas.select("a")
        #expect(devices.selection == "a")
        // Leaving the canvas with nothing selected shows its first device.
        canvas.deselect()
        canvas.hide()
        #expect(devices.selection == "a")
    }

    @Test func theArrowKeysGoAroundTheDevicesAndOpenAloneLeavesTheCanvas() {
        let (devices, canvas) = make()
        canvas.add("a")
        canvas.add("b")
        canvas.select("a")
        canvas.selectNeighbour(offset: 1)
        #expect(devices.selection == "b")
        canvas.selectNeighbour(offset: 1)
        #expect(devices.selection == "a")
        canvas.selectNeighbour(offset: -1)
        #expect(devices.selection == "b")
        canvas.deselect()
        canvas.selectNeighbour(offset: 1)
        #expect(devices.selection == "a")
        canvas.openAlone("b")
        #expect(!canvas.isShown)
        #expect(devices.selection == "b")
        #expect(canvas.members == ["a", "b"])
    }

    @Test func offersRunningDevicesThenStoppedOnesToStart() {
        let (_, canvas) = make()
        canvas.add("a")
        let candidates = canvas.candidates
        #expect(!candidates.running.map(\.id).contains("a"))
        #expect(Set(candidates.running.map(\.id)) == ["b", "c", "d", "e"])
        #expect(candidates.stopped.map(\.id) == ["f"])
    }

    @Test func removingTheSelectedDeviceSelectsItsNeighbour() {
        let (devices, canvas) = make()
        canvas.add("a")
        canvas.add("b")
        canvas.add("c")
        devices.selection = "b"
        canvas.remove("b")
        #expect(canvas.members == ["a", "c"])
        #expect(canvas.placements["b"] == nil)
        #expect(devices.selection == "a")
        #expect(canvas.isShown)
    }

    @Test func aDeviceThatGoesAwayLeavesTheCanvas() {
        let (devices, canvas) = make()
        canvas.add("a")
        canvas.add("e")
        let next = Self.list.filter { $0.id != "e" }
        let previousSelection = devices.selection
        devices.apply(next)
        canvas.devicesChanged(from: Self.list, to: next, previousSelection: previousSelection)
        #expect(canvas.members == ["a"])
        // The selection went to another device on the canvas, and the canvas stays.
        #expect(devices.selection == "a")
        #expect(canvas.isShown)
    }

    @Test func aDeviceNotListedYetStaysOnTheList() throws {
        try withDefaults { defaults in
            let (_, first) = make(store: defaults)
            first.add("a")
            first.add("zz-later")  // not listed: not added
            #expect(first.members == ["a"])
            // A kept device whose backend has not reported yet is kept, not drawn.
            let (_, second) = make([Self.device("e")], store: defaults)
            #expect(second.members == ["a"])
            #expect(second.shownDevices.isEmpty)
        }
    }

    @Test func choosingAnotherDeviceInTheSidebarLeavesTheCanvas() {
        let (devices, canvas) = make()
        canvas.add("a")
        canvas.add("b")
        devices.selection = "b"
        canvas.selectionChanged(to: "b")
        #expect(canvas.isShown)
        canvas.selectionChanged(to: nil)
        #expect(canvas.isShown)
        devices.selection = "e"
        canvas.selectionChanged(to: "e")
        #expect(!canvas.isShown)
        // Showing it again moves the selection to a device on it.
        canvas.show()
        #expect(devices.selection == "a")
    }

    @Test func keepsItsDevicesPlacesAndStateBetweenLaunches() throws {
        try withDefaults { defaults in
            let (_, first) = make(store: defaults)
            first.add("b")
            first.add("c")
            first.move("c", by: CGVector(dx: 40, dy: -25))
            first.resize("b", draggingBottomRightTo: CGPoint(x: 0, y: 0))
            first.endInteraction()

            // At the next launch the device list restores a selection that is not on the
            // canvas: the canvas keeps showing and selects one of its own.
            let devices = DeviceListModel(registry: DeviceRegistry(backends: []), store: nil)
            let second = DeviceCanvasModel(devices: devices, store: defaults)
            second.estimatedDrawingSize = Self.sizes
            #expect(second.isShown)
            #expect(second.members == ["b", "c"])
            #expect(second.placements == first.placements)
            devices.selection = "e"
            devices.apply(Self.list)
            second.devicesChanged(from: [], to: Self.list)
            second.selectionChanged(to: "e")
            #expect(second.isShown)
            #expect(devices.selection == "b")

            second.hide()
            let (_, third) = make(store: defaults)
            #expect(!third.isShown)
            #expect(third.members == ["b", "c"])
        }
    }

    @Test func turningADeviceKeepsItsCentreAndScale() throws {
        let (_, canvas) = make()
        canvas.add("a")
        canvas.add("b")
        canvas.arrange()
        canvas.setDrawingSize(CGSize(width: 430, height: 900), for: "a", isLive: true)
        let before = try #require(canvas.frame(of: "a"))
        let placement = canvas.placements["a"]
        canvas.setDrawingSize(CGSize(width: 900, height: 430), for: "a", isLive: true)
        let after = try #require(canvas.frame(of: "a"))
        #expect(canvas.placements["a"] == placement)
        #expect(after.midX == before.midX && after.midY == before.midY)
        #expect(after.width == before.height)
    }

    @Test func theFirstLiveScreenRearrangesARowNobodyMoved() throws {
        let (_, canvas) = make()
        canvas.add("a")
        canvas.add("b")
        canvas.arrange()
        // The live screen is wider than the estimate: the row makes room.
        canvas.setDrawingSize(CGSize(width: 1300, height: 900), for: "a", isLive: true)
        let a = try #require(canvas.frame(of: "a"))
        let b = try #require(canvas.frame(of: "b"))
        #expect(b.minX - a.maxX == DeviceCanvasLayout.gap)
    }

    @Test func zoomCommandsKeepTheMiddleAndFitShowsEverything() throws {
        let (devices, canvas) = make()
        canvas.add("a")
        canvas.add("b")
        canvas.add("c")
        canvas.fitIfNeeded()
        let area = canvas.fitArea
        let bounds = try #require(canvas.contentBounds)
        #expect(area.contains(canvas.viewport.viewRect(forCanvas: bounds)))

        let middle = CGPoint(x: area.midX, y: area.midY)
        let before = canvas.viewport.canvasPoint(forView: middle)
        canvas.zoomIn()
        let after = canvas.viewport.canvasPoint(forView: middle)
        #expect(abs(after.x - before.x) < 0.001 && abs(after.y - before.y) < 0.001)

        devices.selection = "c"
        canvas.actualSize()
        let c = try #require(canvas.placements["c"])
        #expect(abs(canvas.zoom * c.scale - 1) < 0.0001)
        let shown = canvas.viewport.viewPoint(forCanvas: c.center)
        #expect(abs(shown.x - middle.x) < 0.001 && abs(shown.y - middle.y) < 0.001)

        canvas.zoomToFit()
        #expect(area.contains(canvas.viewport.viewRect(forCanvas: bounds)))
    }

    @Test func choosingADeviceOutOfViewBringsItIn() throws {
        let (devices, canvas) = make()
        canvas.add("a")
        canvas.add("b")
        canvas.fitIfNeeded()
        canvas.pan(by: CGVector(dx: -5000, dy: 0))
        let a = try #require(canvas.frame(of: "a"))
        #expect(!canvas.viewport.viewRect(forCanvas: a).intersects(canvas.fitArea))
        devices.selection = "a"
        canvas.selectionChanged(to: "a")
        #expect(canvas.viewport.viewRect(forCanvas: a).intersects(canvas.fitArea))
    }

    @Test func aResizedWindowKeepsAFittedCanvasFitted() throws {
        let (_, canvas) = make()
        canvas.add("a")
        canvas.add("b")
        canvas.fitIfNeeded()
        canvas.setFitArea(CGRect(x: 0, y: 50, width: 600, height: 500))
        let bounds = try #require(canvas.contentBounds)
        #expect(canvas.fitArea.contains(canvas.viewport.viewRect(forCanvas: bounds)))
    }

    @Test func titleSubtitleCountsTheDevicesAndNamesTheSelectedOne() {
        let (devices, canvas) = make()
        canvas.add("a")
        #expect(canvas.subtitle == "1 device · Test a")
        canvas.add("c")
        devices.selection = "c"
        #expect(canvas.subtitle == "2 devices · Test c")
    }

    @Test func theWindowsZoomCommandsZoomTheCanvasWhileItShows() {
        let (_, canvas) = make()
        canvas.add("a")
        canvas.fitIfNeeded()
        let window = WindowState(isDeviceWindow: false, showsInspector: true)
        window.deviceCanvas = canvas
        #expect(window.showsDeviceCanvas)
        let zoom = canvas.zoom
        window.zoomIn()
        #expect(canvas.zoom == zoom * DeviceCanvasViewport.zoomStep)
        #expect(window.zoom == .fit)
        canvas.hide()
        window.zoomIn()
        #expect(window.zoom != .fit)
    }
}

/// Renders the device canvas with three devices (one stopped, showing Start), for review. The
/// images, light and dark, are written only when `TETHER_SNAPSHOT_DIR` names a folder; otherwise
/// the test only checks that the canvas renders, in light.
@MainActor
struct DeviceCanvasSnapshotTests {
    private static let folder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"].map {
        URL(filePath: $0, directoryHint: .isDirectory)
    }

    @Test func canvasRenders() throws {
        let model = AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: []), agentServer: FakeAgentServer(), approvals: ApprovalCenter()
        ))
        let list = [
            DeviceDescriptor(id: "00000000-0000-0000-0000-00000000A001", name: "Test iPhone", kind: .simulator, platform: .iOS,
                             osVersion: "26.0", modelName: "iPhone 17", modelIdentifier: "iPhone18,3", state: .booted, backendID: "test"),
            DeviceDescriptor(id: "00000000-0000-0000-0000-00000000A002", name: "Test iPad", kind: .simulator, platform: .iPadOS,
                             osVersion: "26.0", modelName: "iPad (A16)", modelIdentifier: "iPad15,7", state: .shutdown, backendID: "test"),
            DeviceDescriptor(id: "00000000-0000-0000-0000-00000000A003", name: "Test Watch", kind: .simulator, platform: .watchOS,
                             osVersion: "26.0", modelName: "Apple Watch", state: .booted, backendID: "test"),
        ]
        model.devices.apply(list)
        let canvas = model.deviceCanvas
        for device in list { canvas.add(device.id) }
        model.devices.selection = list[2].id
        let window = WindowState(isDeviceWindow: false, showsInspector: false)
        window.deviceCanvas = canvas
        let view = DeviceCanvasView(canvas: canvas, window: window).environment(model)
        for scheme in Self.folder == nil ? [ColorScheme.light] : [.light, .dark] {
            try render(view, scheme: scheme, size: CGSize(width: 900, height: 560), name: "device-canvas-\(scheme == .dark ? "dark" : "light")")
        }
    }

    private func render(_ view: some View, scheme: ColorScheme, size: CGSize, name: String) throws {
        let themes = ThemeStore(storage: InMemoryThemeStorage())
        let hosting = NSHostingView(rootView: view
            .tetherTheme(themes, tintsControls: false)
            .environment(\.colorScheme, scheme)
            .frame(width: size.width, height: size.height))
        hosting.frame = CGRect(origin: .zero, size: size)
        hosting.wantsLayer = true
        let appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        let window = NSWindow(contentRect: hosting.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = appearance
        window.contentView = hosting
        defer { window.contentView = nil }
        hosting.layoutSubtreeIfNeeded()
        RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.5))
        hosting.layoutSubtreeIfNeeded()
        hosting.displayIfNeeded()
        let layer = try #require(hosting.layer)
        let bitmap = try #require(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(size.width * 2), pixelsHigh: Int(size.height * 2),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
        ))
        let context = try #require(NSGraphicsContext(bitmapImageRep: bitmap)).cgContext
        context.scaleBy(x: 2, y: 2)
        if hosting.isFlipped {
            context.translateBy(x: 0, y: size.height)
            context.scaleBy(x: 1, y: -1)
        }
        appearance?.performAsCurrentDrawingAppearance { layer.render(in: context) }
        let data = try #require(bitmap.representation(using: .png, properties: [:]))
        #expect(data.count > 1000)
        guard let folder = Self.folder else { return }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try data.write(to: folder.appending(path: "\(name).png"))
    }
}
