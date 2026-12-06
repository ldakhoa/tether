import Foundation
import Testing
import TetherCore
@testable import Tether

struct DeviceStatusTests {
    private func device(_ state: DeviceState, reason: String? = nil, kind: DeviceKind = .simulator) -> DeviceDescriptor {
        DeviceDescriptor(
            id: "status", name: "Test Phone", kind: kind, platform: .iOS, osVersion: "27.0", modelName: "iPhone 17",
            state: state, backendID: "test", unavailabilityReason: reason
        )
    }

    @Test func liveOnlyWhileAWindowShowsTheScreen() {
        #expect(DeviceStatus.of(device(.booted), mirror: .live, isShown: true) == .live)
        #expect(DeviceStatus.of(device(.booted), mirror: .live, isShown: false) == .idle)
        #expect(DeviceStatus.of(device(.booted), mirror: nil, isShown: false) == .idle)
        #expect(DeviceStatus.of(device(.booted), mirror: .stopped, isShown: true) == .idle)
    }

    @Test func startingAndConnectingAreYellow() {
        #expect(DeviceStatus.of(device(.booting), mirror: nil, isShown: false) == .connecting)
        #expect(DeviceStatus.of(device(.shutdown), isTransitioning: true, mirror: nil, isShown: false) == .connecting)
        #expect(DeviceStatus.of(device(.booted), mirror: .connecting, isShown: true) == .connecting)
        #expect(DeviceStatus.of(device(.shuttingDown), isTransitioning: true, mirror: nil, isShown: false) == .idle)
    }

    @Test func problemsAreOrangeWhenFixableAndRedOtherwise() {
        #expect(DeviceStatus.of(device(.unavailable, reason: "Locked", kind: .physical), mirror: nil, isShown: false)
            == .needsAttention)
        #expect(DeviceStatus.of(device(.unavailable, reason: " "), mirror: nil, isShown: false) == .failed)
        #expect(DeviceStatus.of(device(.booted), mirror: .failed("Lost"), isShown: true) == .failed)
    }

    @Test func shutDownIsGrey() {
        #expect(DeviceStatus.of(device(.shutdown), mirror: nil, isShown: false) == .idle)
    }
}

struct DeviceFilterTests {
    private let phone = DeviceDescriptor(
        id: "a", name: "Work Phone", kind: .simulator, platform: .iOS, osVersion: "26.3",
        modelName: "iPhone 17", modelIdentifier: "iPhone18,3", state: .booted, backendID: "test"
    )
    private let tablet = DeviceDescriptor(
        id: "b", name: "Kitchen", kind: .simulator, platform: .iPadOS, osVersion: "27.0",
        modelName: "iPad (A16)", state: .shutdown, backendID: "test"
    )

    @Test(arguments: ["", "  ", "work", "WORK phone", "iphone 17", "iOS 26", "26.3", "iPhone18"])
    func matchesNameModelAndOS(query: String) {
        #expect(DeviceFilter.matches(phone, query: query))
    }

    @Test(arguments: ["kitchen", "ipad", "27.0", "work ipad"])
    func rejectsOtherDevices(query: String) {
        #expect(!DeviceFilter.matches(phone, query: query))
    }

    @Test func filteringDropsEmptySections() {
        let sections = DeviceSection.sections(for: [phone, tablet])
        let filtered = DeviceFilter.filter(sections, query: "ipados")
        #expect(filtered.flatMap(\.devices).map(\.id) == [tablet.id])
        #expect(DeviceFilter.filter(sections, query: "nothing matches").isEmpty)
    }
}

struct CreateSimulatorFormTests {
    private let catalogs = [
        BackendCatalog(
            backendID: "sim", displayName: "Simulators",
            catalog: DeviceCatalog(
                templates: [
                    DeviceTemplate(id: "phone-new", name: "iPhone 18 Pro", platform: .iOS),
                    DeviceTemplate(id: "phone-old", name: "iPhone 17", platform: .iOS),
                    DeviceTemplate(id: "tablet", name: "iPad (A16)", platform: .iPadOS),
                ],
                runtimes: [
                    OSRuntime(id: "ios-26-3", name: "iOS 26.3", platform: .iOS, version: "26.3",
                              supportedTemplateIDs: ["phone-old", "tablet"]),
                    OSRuntime(id: "ios-27-0", name: "iOS 27.0", platform: .iOS, version: "27.0",
                              supportedTemplateIDs: ["phone-new", "phone-old"]),
                    OSRuntime(id: "ios-26-10", name: "iOS 26.10", platform: .iOS, version: "26.10",
                              supportedTemplateIDs: ["phone-old"]),
                ]
            )
        ),
    ]

    @Test func firstTypeIsPreselectedWithItsNewestOS() {
        let form = CreateSimulatorForm(catalogs: catalogs)
        #expect(form.selectedChoice?.template.id == "phone-new")
        #expect(form.runtimes.map(\.id) == ["ios-27-0"])
        #expect(form.runtimeID == "ios-27-0")
        #expect(form.name == "iPhone 18 Pro")
        #expect(form.canCreate)
    }

    @Test func onlyOSVersionsThatSupportTheTypeAreOffered() {
        var form = CreateSimulatorForm(catalogs: catalogs)
        form.select("sim/phone-old")
        // Newest first, compared as version numbers (26.10 is newer than 26.3).
        #expect(form.runtimes.map(\.id) == ["ios-27-0", "ios-26-10", "ios-26-3"])
        #expect(form.runtimeID == "ios-27-0")
        form.select("sim/tablet")
        #expect(form.runtimes.map(\.id) == ["ios-26-3"])
        #expect(form.runtimeID == "ios-26-3")
    }

    @Test func nameFollowsTheTypeUntilEdited() {
        var form = CreateSimulatorForm(catalogs: catalogs)
        form.select("sim/tablet")
        #expect(form.name == "iPad (A16)")
        form.setName("Test Tablet")
        form.select("sim/phone-old")
        #expect(form.name == "Test Tablet")
        form.setName("   ")
        #expect(!form.canCreate)
    }

    @Test func typeWithoutAnyOSCannotBeCreated() {
        let catalog = BackendCatalog(
            backendID: "sim", displayName: "Simulators",
            catalog: DeviceCatalog(
                templates: [DeviceTemplate(id: "watch", name: "Apple Watch", platform: .watchOS)],
                runtimes: [OSRuntime(id: "ios", name: "iOS 27.0", platform: .iOS, version: "27.0")]
            )
        )
        let form = CreateSimulatorForm(catalogs: [catalog])
        #expect(form.runtimes.isEmpty)
        #expect(form.runtimeID == nil)
        #expect(!form.canCreate)
    }

    @Test func noCatalogsMeansNothingToCreate() {
        let form = CreateSimulatorForm(catalogs: [])
        #expect(form.selectedChoice == nil)
        #expect(!form.canCreate)
    }

    @Test func switchingBetweenAppleAndAndroidFiltersChoicesAndAdaptsFields() {
        let androidCatalog = BackendCatalog(
            backendID: "android", displayName: "Android Emulators",
            catalog: DeviceCatalog(
                templates: [
                    DeviceTemplate(id: "pixel-9", name: "Pixel 9 (1080 × 2424, 420 dpi)", platform: .android),
                    DeviceTemplate(id: "foldable-pixel", name: "Pixel 9 Pro Fold (2076 × 2152 · Foldable)", platform: .android),
                ],
                runtimes: [
                    OSRuntime(
                        id: "system-images/android-35/google_apis/arm64-v8a/",
                        name: "Android 15 (API 35) · Google APIs",
                        platform: .android,
                        version: "15"
                    ),
                ]
            )
        )
        var form = CreateSimulatorForm(catalogs: catalogs + [androidCatalog])
        #expect(form.availablePlatforms == [.iOS, .iPadOS, .android])
        #expect(form.selectedPlatform == .iOS)
        #expect(!form.isAndroid)
        #expect(form.sheetTitle == "New Simulator")
        #expect(form.devicePickerTitle == "Device Type")
        #expect(form.runtimePickerTitle == "OS Version")
        #expect(form.choicesForSelectedPlatform.map(\.template.id) == ["phone-new", "phone-old"])

        form.selectPlatform(.android)
        #expect(form.isAndroid)
        #expect(form.sheetTitle == "New Android Emulator")
        #expect(form.devicePickerTitle == "Device")
        #expect(form.runtimePickerTitle == "System Image")
        #expect(form.choicesForSelectedPlatform.map(\.template.id) == ["pixel-9", "foldable-pixel"])
        #expect(form.name == "Pixel 9")
        #expect(form.selectedDeviceSpecs == "1080 × 2424, 420 dpi")
        #expect(form.androidAVDIDPreview == "Pixel_9")
        #expect(form.canCreate)

        form.select("android/foldable-pixel")
        #expect(form.name == "Pixel 9 Pro Fold")
        #expect(form.selectedDeviceSpecs == "2076 × 2152 · Foldable")
        #expect(form.androidAVDIDPreview == "Pixel_9_Pro_Fold")

        form.setName("!!!")
        #expect(form.nameProblem != nil)
        #expect(!form.canCreate)

        form.setName("My Fold Test")
        #expect(form.nameProblem == nil)
        #expect(form.androidAVDIDPreview == "My_Fold_Test")
        #expect(form.canCreate)
    }
}
