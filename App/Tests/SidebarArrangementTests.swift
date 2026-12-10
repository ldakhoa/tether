import CoreGraphics
import Foundation
import Testing
import TetherCore
import TetherCoreTesting
import TetherRemoteHost
@testable import Tether

private func device(_ name: String, _ kind: DeviceKind, _ state: DeviceState, os: String = "26.0") -> DeviceDescriptor {
    DeviceDescriptor(
        id: DeviceID(name), name: name, kind: kind, platform: .iOS, osVersion: os,
        modelName: name, state: state, backendID: "test"
    )
}

private func scratchDefaults() -> UserDefaults {
    let name = "SidebarArrangementTests-\(UUID().uuidString)"
    let defaults = UserDefaults(suiteName: name)!
    defaults.removePersistentDomain(forName: name)
    return defaults
}

struct SidebarArrangementTests {
    let sections = DeviceSection.sections(for: [
        device("iPhone A", .simulator, .shutdown, os: "18.0"),
        device("iPhone B", .simulator, .booted, os: "26.0"),
        device("iPhone C", .simulator, .shutdown, os: "27.0"),
        device("Old Watch", .simulator, .unavailable, os: "9.0"),
        device("My Phone", .physical, .unavailable),
        device("Pixel", .emulator, .shutdown),
    ])

    @Test func unavailableDevicesGoToTheirOwnSection() {
        let arrangement = SidebarArrangement.arrange(sections, query: "", groups: .all, order: .name)
        #expect(arrangement.available.map(\.group) == [.simulators, .emulators])
        #expect(arrangement.available.first?.devices.map(\.name) == ["iPhone B", "iPhone A", "iPhone C"])
        #expect(Set(arrangement.unavailable.map(\.name)) == ["Old Watch", "My Phone"])
    }

    @Test func sortsByOSVersionNewestFirst() {
        let arrangement = SidebarArrangement.arrange(sections, query: "", groups: .all, order: .osVersion)
        #expect(arrangement.available.first?.devices.map(\.name) == ["iPhone C", "iPhone B", "iPhone A"])
    }

    @Test func sortsByRecentUseWithRunningDevicesFirst() {
        let used: [DeviceID: Date] = [
            "iPhone C": Date(timeIntervalSinceReferenceDate: 200), "iPhone B": Date(timeIntervalSinceReferenceDate: 100),
        ]
        let arrangement = SidebarArrangement.arrange(sections, query: "", groups: .all, order: .recent, lastUsed: used)
        // B is running, C was used, A never was.
        #expect(arrangement.available.first?.devices.map(\.name) == ["iPhone B", "iPhone C", "iPhone A"])
        // With nothing recorded it is the name order.
        let fresh = SidebarArrangement.arrange(sections, query: "", groups: .all, order: .recent)
        #expect(fresh.available.first?.devices.map(\.name) == ["iPhone B", "iPhone A", "iPhone C"])
    }

    @Test func theRecentOrderAsOneListIsTheSidebarsOrder() {
        let used: [DeviceID: Date] = [
            "iPhone C": Date(timeIntervalSinceReferenceDate: 200), "My Phone": Date(timeIntervalSinceReferenceDate: 100),
        ]
        let devices = sections.flatMap(\.devices)
        let arrangement = SidebarArrangement.arrange(sections, query: "", groups: .all, order: .recent, lastUsed: used)
        let ordered = SidebarArrangement.recentOrder(of: devices.reversed(), lastUsed: used)
        #expect(ordered == arrangement.available.flatMap(\.devices) + arrangement.unavailable)
        #expect(ordered.map(\.name) == ["iPhone B", "iPhone C", "iPhone A", "Pixel", "My Phone", "Old Watch"])
    }

    @Test func showsOneKindAndHonoursTheFilter() {
        let simulators = SidebarArrangement.arrange(sections, query: "", groups: .simulators, order: .name)
        #expect(simulators.available.map(\.group) == [.simulators])
        #expect(simulators.unavailable.map(\.name) == ["Old Watch"])
        let filtered = SidebarArrangement.arrange(sections, query: "pixel", groups: .all, order: .name)
        #expect(filtered.available.flatMap(\.devices).map(\.name) == ["Pixel"])
        #expect(filtered.unavailable.isEmpty)
        #expect(DeviceGroupFilter.devices.includes(.devices) && !DeviceGroupFilter.devices.includes(.emulators))
    }
}

@MainActor
struct SidebarPersistenceTests {
    @Test func remembersSelectionFilterSortAndCollapsedSections() {
        let defaults = scratchDefaults()
        let first = DeviceListModel(registry: DeviceRegistry(backends: []), store: defaults)
        first.apply(FakeBackend.sampleDevices())
        first.selection = "FAKE-IPAD"
        first.filterText = "fake"
        first.sortOrder = .osVersion
        first.groupFilter = .simulators
        first.collapsedSections = [SidebarArrangement.unavailableKey]

        let second = DeviceListModel(registry: DeviceRegistry(backends: []), store: defaults)
        #expect(second.filterText == "fake")
        #expect(second.sortOrder == .osVersion)
        #expect(second.groupFilter == .simulators)
        #expect(second.collapsedSections == [SidebarArrangement.unavailableKey])
        // The booted iPhone would be picked by default; the remembered iPad wins.
        second.apply(FakeBackend.sampleDevices())
        #expect(second.selection == "FAKE-IPAD")
    }

    /// Opening the app must not save the default order, and what early builds saved at launch
    /// (by name, under another key) is not taken for a choice.
    @Test func sortsByRecentUseUntilAnotherOrderIsChosen() {
        let defaults = scratchDefaults()
        defaults.set(DeviceSortOrder.name.rawValue, forKey: "SidebarSort")
        let model = DeviceListModel(registry: DeviceRegistry(backends: []), store: defaults)
        #expect(model.sortOrder == .recent)
        #expect(defaults.object(forKey: "SidebarSortOrder") == nil)
        model.sortOrder = .name
        #expect(DeviceListModel(registry: DeviceRegistry(backends: []), store: defaults).sortOrder == .name)
    }

    @Test func remembersWhenDevicesWereLastRunning() {
        let defaults = scratchDefaults()
        let stopped = device("Stopped", .simulator, .shutdown), running = device("Running", .simulator, .booted)
        let elsewhere = Date(timeIntervalSinceReferenceDate: 50), now = Date(timeIntervalSinceReferenceDate: 1000)
        let first = DeviceListModel(registry: DeviceRegistry(backends: []), store: defaults) { $0.name == "Stopped" ? elsewhere : nil }
        first.noteUse(of: [stopped, running], now: now)
        #expect(first.lastUsed == ["Stopped": elsewhere, "Running": now])
        // Within the minute a running device keeps its time; later it moves forward.
        first.noteUse(of: [running], now: now.addingTimeInterval(30))
        #expect(first.lastUsed["Running"] == now)
        first.noteUse(of: [running], now: now.addingTimeInterval(90))
        #expect(first.lastUsed["Running"] == now.addingTimeInterval(90))

        let second = DeviceListModel(registry: DeviceRegistry(backends: []), store: defaults) { _ in nil }
        #expect(second.lastUsed["Stopped"] == elsewhere)
    }

    /// Remote control may ask for the order of a list the window has not applied yet: a simulator
    /// that just shut down counts as used when it did.
    @Test func ordersAListItHasNotAppliedByItsOwnUse() {
        let old = device("Old", .simulator, .shutdown), justStopped = device("Stopped", .simulator, .shutdown)
        let times = ["Old": 50.0, "Stopped": 900.0]
        let model = DeviceListModel(registry: DeviceRegistry(backends: []), store: scratchDefaults()) {
            times[$0.name].map(Date.init(timeIntervalSinceReferenceDate:))
        }
        #expect(model.inRecentOrder([old, justStopped]).map(\.name) == ["Stopped", "Old"])
        // A list already applied is not noted again, so asking does not move a running device.
        let running = device("Running", .simulator, .booted)
        model.apply([old, justStopped, running])
        let before = model.lastUsed
        _ = model.inRecentOrder([old, justStopped, running], now: .now.addingTimeInterval(600))
        #expect(model.lastUsed == before)
    }

    @Test func theAppOrdersRemoteControlsDevicesAsItsSidebarDoes() async throws {
        let remote = FakeRemoteControl()
        let model = AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: []), agentServer: FakeAgentServer(),
            approvals: ApprovalCenter(), remoteControl: remote
        ))
        let order = try #require(remote.deviceOrder)
        let devices = [
            device("Alpha", .simulator, .shutdown), device("Beta", .simulator, .shutdown),
            device("Gamma", .simulator, .booted),
        ]
        // Beta ran after Alpha, so Recent lists it first although the names say otherwise.
        model.devices.noteUse(of: [device("Beta", .simulator, .booted)])
        model.devices.apply(devices)
        let arrangement = model.devices.arrangement
        let ordered = await order(devices)
        #expect(ordered.map(\.name) == ["Gamma", "Beta", "Alpha"])
        #expect(ordered == arrangement.available.flatMap(\.devices) + arrangement.unavailable)
    }

    @Test func theDemoAndTestsRememberNothing() {
        let model = DeviceListModel(registry: DeviceRegistry(backends: []))
        model.apply(FakeBackend.sampleDevices())
        #expect(model.selection == "FAKE-IPHONE")
        #expect(model.sortOrder == .recent && model.groupFilter == .all && model.collapsedSections.isEmpty)
    }

    @Test func newSimulatorStartsOnTheChosenPlatform() {
        let catalog = DeviceCatalog(
            templates: [
                DeviceTemplate(id: "phone", name: "iPhone 17", platform: .iOS),
                DeviceTemplate(id: "tablet", name: "iPad Air", platform: .iPadOS),
            ],
            runtimes: []
        )
        let catalogs = [BackendCatalog(backendID: "sim", displayName: "Simulators", catalog: catalog)]
        #expect(CreateSimulatorForm.platforms(in: catalogs) == [.iOS, .iPadOS])
        #expect(CreateSimulatorForm(catalogs: catalogs, platform: .iPadOS).selectedChoice?.template.id == "tablet")
        #expect(CreateSimulatorForm(catalogs: catalogs).selectedChoice?.template.id == "phone")
    }
}

@MainActor
struct ZoomAndPhysicalSizeTests {
    @Test func eachDeviceComesBackAtItsZoom() {
        let memory = ZoomMemory(defaults: nil)
        let window = WindowState(isDeviceWindow: false, showsInspector: true)
        window.zoomMemory = memory
        window.show("A")
        window.setEffectiveScale(1)
        window.zoomIn()
        let zoomed = window.zoom
        #expect(zoomed != .fit)
        window.show("B")
        #expect(window.zoom == .fit)
        window.show("A")
        #expect(window.zoom == zoomed)
        window.fitToWindow()
        window.show("B")
        window.show("A")
        #expect(window.zoom == .fit)
    }

    @Test func zoomMemoryPersists() {
        let defaults = scratchDefaults()
        ZoomMemory(defaults: defaults).remember(.scale(1.5), for: "A")
        #expect(ZoomMemory(defaults: defaults).zoom(for: "A") == .scale(1.5))
        #expect(ZoomMemory(defaults: defaults).zoom(for: "B") == .fit)
    }

    @Test func physicalSizeMatchesTheRealScreen() {
        // A 14-inch laptop at its default 1512-point width over 302 mm: about 127 pt per inch.
        let mac = PhysicalSize.screenPointsPerInch(pointWidth: 1512, millimetreWidth: 302)!
        #expect(abs(mac - 127.2) < 0.5)
        let scale = PhysicalSize.scale(family: .phoneWithIsland, screenPointsPerInch: mac)
        // A 402-point-wide iPhone screen is 2.62 inches wide, so 333 points here.
        #expect(abs(402 * scale - 2.62 * mac) < 2)
        #expect(PhysicalSize.screenPointsPerInch(pointWidth: 1512, millimetreWidth: 0) == nil)
        let window = WindowState(isDeviceWindow: false, showsInspector: true)
        window.zoomMemory = ZoomMemory(defaults: nil)
        window.physicalSize(scale: nil)
        #expect(window.zoom == .fit)
        window.physicalSize(scale: scale)
        #expect(window.zoom == .scale(scale))
    }
}

@MainActor
struct DeviceMenuSettingsTests {
    @Test func readsAndChangesTheKeyWindowsDevice() async {
        let registry = DeviceRegistry(backends: [FakeBackend()])
        _ = await registry.refresh()
        let settings = DeviceMenuSettings()
        await settings.show("FAKE-IPHONE", isBooted: true, registry: registry)
        #expect(settings.state != nil)
        #expect(settings.supportsLocation)
        await settings.apply(.appearance(.dark))
        #expect(settings.state?.appearance == .dark)
        await settings.setLocation(GeoLocation(latitude: 1, longitude: 2))
        #expect(settings.state?.simulatedLocation == GeoLocation(latitude: 1, longitude: 2))
        await settings.show(nil, isBooted: false, registry: registry)
        #expect(settings.state == nil && !settings.supportsLocation)
        #expect(DeviceMenuSettings.nearestVolumeLevel(to: 0.6) == 0.5)
    }
}
