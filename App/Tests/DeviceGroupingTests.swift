import Testing
import TetherCore
import TetherCoreTesting
@testable import Tether

struct DeviceGroupingTests {
    private func device(_ name: String, _ kind: DeviceKind, _ state: DeviceState, os: String = "26.0", id: String? = nil) -> DeviceDescriptor {
        DeviceDescriptor(
            id: DeviceID(id ?? name), name: name, kind: kind, platform: .iOS, osVersion: os,
            modelName: name, state: state, backendID: "test"
        )
    }

    @Test func groupsByKindInFixedOrderAndSkipsEmptyGroups() {
        let sections = DeviceSection.sections(for: [
            device("Pixel", .emulator, .booted),
            device("iPhone", .simulator, .shutdown),
            device("My Phone", .physical, .booted),
        ])
        #expect(sections.map(\.group) == [.simulators, .devices, .emulators])
        #expect(DeviceSection.sections(for: [device("Pixel", .emulator, .booted)]).map(\.group) == [.emulators])
    }

    @Test func bootedFirstThenByName() {
        let sections = DeviceSection.sections(for: [
            device("iPhone 9", .simulator, .shutdown),
            device("iPhone 17", .simulator, .shutdown),
            device("iPad Air", .simulator, .booted),
            device("iPhone 10", .simulator, .unavailable),
            device("Zed", .simulator, .booted),
        ])
        // Natural ordering: 9 before 10 before 17.
        #expect(sections.first?.devices.map(\.name) == ["iPad Air", "Zed", "iPhone 9", "iPhone 10", "iPhone 17"])
    }

    @Test func sameNameNewestOSFirst() {
        let sections = DeviceSection.sections(for: [
            device("iPhone 17", .simulator, .shutdown, os: "26.0", id: "a"),
            device("iPhone 17", .simulator, .shutdown, os: "26.10", id: "b"),
            device("iPhone 17", .simulator, .shutdown, os: "26.2", id: "c"),
        ])
        #expect(sections.first?.devices.map(\.osVersion) == ["26.10", "26.2", "26.0"])
    }

    @MainActor
    @Test func listModelGroupsFakeDevicesAndSelectsBootedOne() {
        let model = DeviceListModel(registry: DeviceRegistry(backends: []))
        model.apply(FakeBackend.sampleDevices())
        #expect(model.sections.map(\.group) == [.simulators, .devices])
        #expect(model.sections[0].devices.map(\.name) == ["Fake iPhone", "Fake iPad"])
        #expect(model.selection == "FAKE-IPHONE")
        #expect(model.bootedDevices.map(\.name) == ["Fake iPhone"])
    }
}
