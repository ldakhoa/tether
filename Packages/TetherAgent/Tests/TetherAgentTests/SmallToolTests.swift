import CoreGraphics
import Foundation
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting

/// `rotate`, `go_back`, `hide_keyboard`, `toggle_keyboard`, `create_simulator`, `delete_simulator` and the new
/// arguments of `launch_app` and `list_apps`, through the real core and the Swift adapters, on
/// the fake devices.
@Suite("Small tools")
struct SmallToolTests {
    @Test func rotateTurnsTheDeviceAndSaysWhereItEnded() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let phone = try await fixture.phone()

        let turned = try await client.call("rotate", ["orientation": "landscape_left"])
        #expect(!turned.isError, "\(turned.text)")
        #expect(turned.text.contains("landscape_left"), "\(turned.text)")
        #expect(phone.orientation == .landscapeLeft)
        #expect(phone.events.contains(.orientation(.landscapeLeft)))

        // A quarter turn from where it is, then back upright.
        let quarter = try await client.call("rotate", ["orientation": "right"])
        #expect(!quarter.isError, "\(quarter.text)")
        #expect(phone.orientation == .portrait)
        let back = try await client.call("rotate", ["orientation": "portrait"])
        #expect(!back.isError, "\(back.text)")
        #expect(back.text.contains("portrait"), "\(back.text)")
        #expect(phone.orientation == .portrait)

        await #expect(throws: MCPError.self) { try await client.call("rotate", ["orientation": "sideways"]) }
    }

    @Test func goBackSwipesInFromTheLeftEdgeWhenTheTreeShowsNoBackButton() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let phone = try await fixture.phone()

        // With no app in front (the Home Screen) there is nothing to go back from.
        let refused = try await client.call("go_back")
        #expect(refused.isError && refused.text.hasPrefix("No app is in front"), "\(refused.text)")
        _ = try await client.call("launch_app", ["bundle_id": "com.example.Notes"])

        let result = try await client.call("go_back")
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("swiped in from the left edge"), "\(result.text)")
        let touches = phone.events.compactMap { event -> CGPoint? in
            if case .touch(.began, let point) = event { point } else { nil }
        }
        #expect(touches.first?.x == 2)
    }

    @Test func goBackTapsTheNavigationBarsBackButton() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let phone = try await fixture.phone()
        phone.setUITree(
            UIElement(
                role: "Application", label: "Settings", frame: CGRect(x: 0, y: 0, width: 402, height: 874),
                children: [
                    UIElement(role: "Button", label: "Settings", identifier: "BackButton", frame: CGRect(x: 16, y: 62, width: 44, height: 44))
                ]))
        let result = try await client.call("go_back")
        #expect(!result.isError, "\(result.text)")
        #expect(result.text.contains("back button"), "\(result.text)")
        #expect(phone.events.contains(.touch(.began, CGPoint(x: 38, y: 84))))
    }

    @Test func hideKeyboardSaysWhetherOneWasUp() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let phone = try await fixture.phone()

        phone.setKeyboardShown(true)
        let hidden = try await client.call("hide_keyboard")
        #expect(!hidden.isError, "\(hidden.text)")
        #expect(hidden.text == "Hid the keyboard of Fake iPhone.", "\(hidden.text)")

        let none = try await client.call("hide_keyboard")
        #expect(!none.isError, "\(none.text)")
        #expect(none.text.contains("No keyboard was showing"), "\(none.text)")
    }

    @Test func toggleKeyboardReachesTheSimulator() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let phone = try await fixture.phone()

        let toggled = try await client.call("toggle_keyboard")
        #expect(!toggled.isError, "\(toggled.text)")
        #expect(phone.events.contains(.toggleKeyboard))
    }

    /// The clipboard tools reach the session through the bridge; the fake device's clipboard is
    /// its own, never this Mac's.
    @Test func theClipboardToolsReachTheSession() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        _ = try await fixture.phone()

        let set = try await client.call("set_clipboard", ["text": "Xin chào"])
        #expect(!set.isError, "\(set.text)")
        let copied = try await client.call("copy_selection", ["format": "json"])
        #expect(!copied.isError, "\(copied.text)")
        #expect(copied.text.contains("Lakeside Cabin"), "\(copied.text)")
        let cut = try await client.call("copy_selection", ["cut": true])
        #expect(cut.text == "Lakeside Cabin", "\(cut.text)")
    }

    @Test func listAppsCanShowOnlyTheRunningOnes() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let phone = try await fixture.phone()

        phone.setRunningApps(["com.example.Notes"])
        let running = try await client.call("list_apps", ["running_only": true])
        #expect(!running.isError, "\(running.text)")
        #expect(running.text.contains("com.example.Notes"), "\(running.text)")
        #expect(!running.text.contains("com.apple.mobilesafari"), "\(running.text)")

        // Without the flag, and with include_system, the list is as before.
        let all = try await client.call("list_apps")
        #expect(all.text.contains("com.example.Notes") && !all.text.contains("com.apple.mobilesafari"), "\(all.text)")
        let system = try await client.call("list_apps", ["include_system": true])
        #expect(system.text.contains("com.apple.mobilesafari"), "\(system.text)")

        phone.setRunningApps(nil)
        let unknown = try await client.call("list_apps", ["running_only": true])
        #expect(unknown.isError)
    }

    @Test func launchAppFindsAnAppByNameAndTakesAnEnvironment() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }
        let phone = try await fixture.phone()

        let byName = try await client.call("launch_app", ["name": "notes demo", "environment": ["MODE": "test"]])
        #expect(!byName.isError, "\(byName.text)")
        #expect(phone.events.contains(.launch("com.example.Notes")))

        await #expect(throws: MCPError.self) { try await client.call("launch_app") }
        let unknown = try await client.call("launch_app", ["name": "No Such App"])
        #expect(unknown.isError)
    }

    @Test func listSimulatorModelsGivesEachTypeOnlyTheVersionsThatRunIt() async throws {
        let fixture = Fixture()
        let client = try await fixture.started()
        defer { client.close() }

        let text = try await client.call("list_simulator_models")
        #expect(!text.isError, "\(text.text)")
        #expect(text.text.contains("- iPad (A16): 26.3"), "\(text.text)")
        #expect(text.text.contains("- iPhone 17: 27.0, 26.3"), "\(text.text)")

        let json = try await client.call("list_simulator_models", ["format": "json"])
        let object = try #require(try JSONSerialization.jsonObject(with: Data(json.text.utf8)) as? [String: Any])
        let models = try #require(object["models"] as? [[String: Any]])
        let iPad = try #require(models.first { $0["name"] as? String == "iPad (A16)" })
        #expect(iPad["platform"] as? String == "iPadOS")
        #expect(iPad["runtimes"] as? [String] == ["fake.ios-26-3"])
        #expect(fixture.approvals.requests.isEmpty)
    }

    /// An Android backend beside the simulators, as the app has when the Mac has an Android SDK.
    private static func androidBackend(images: Bool) -> FakeBackend {
        let all = FakeBackend.sampleCatalogWithAndroid
        let catalog = DeviceCatalog(
            templates: all.templates.filter { $0.platform == .android },
            runtimes: images ? all.runtimes.filter { $0.platform == .android } : [])
        return FakeBackend(id: "android", displayName: "Android", devices: [], catalog: catalog)
    }

    @Test func listSimulatorModelsListsAndroidAndCreateSimulatorMakesAnEmulator() async throws {
        let fixture = Fixture(registryBackends: { [$0, Self.androidBackend(images: true)] })
        let client = try await fixture.started()
        defer { client.close() }

        let json = try await client.call("list_simulator_models", ["format": "json"])
        let object = try #require(try JSONSerialization.jsonObject(with: Data(json.text.utf8)) as? [String: Any])
        let models = try #require(object["models"] as? [[String: Any]])
        let pixel = try #require(models.first { $0["id"] as? String == "pixel-9" })
        #expect(pixel["name"] as? String == "Pixel 9")
        #expect(pixel["platform"] as? String == "android")
        #expect(pixel["hardware"] as? String == "1080 × 2424, 420 dpi")
        #expect(pixel["runtimes"] as? [String] == ["system-images/android-36/google_apis/arm64-v8a/"])
        #expect((object["unavailable"] as? [Any])?.isEmpty == true)

        let created = try await client.call("create_simulator", ["name": "Test Pixel", "model": "Pixel 9"])
        #expect(!created.isError, "\(created.text)")
        #expect(created.text.hasPrefix("Created the Android emulator \"Test Pixel\" (Pixel 9 on Android 16), id Test_Pixel."), "\(created.text)")
        let taken = try await client.call("create_simulator", ["name": "Test/Pixel", "model": "pixel-9"])
        #expect(taken.isError)
        #expect(taken.text.contains("AVD ID Test_Pixel already exists"), "\(taken.text)")
        #expect(fixture.approvals.requests.isEmpty)
    }

    @Test func bootDeviceWithColdBootReachesTheRegistryAsAColdBoot() async throws {
        let emulator = DeviceDescriptor(
            id: "Test_Pixel", name: "Test Pixel", kind: .emulator, platform: .android, osVersion: "16",
            modelName: "Pixel 9", state: .shutdown, backendID: "android")
        let android = FakeBackend(id: "android", displayName: "Android", devices: [emulator])
        let fixture = Fixture(registryBackends: { [$0, android] })
        let client = try await fixture.started()
        defer { client.close() }

        let result = try await client.call("boot_device", ["device": "Test Pixel", "cold_boot": true])
        #expect(!result.isError, "\(result.text)")
        #expect(android.bootOptions["Test_Pixel"]?.coldBoot == true)
        _ = try await client.call("shutdown_device", ["device": "Test Pixel"])
        _ = try await client.call("boot_device", ["device": "Test Pixel"])
        #expect(android.bootOptions["Test_Pixel"]?.coldBoot == false)
    }

    @Test func wipeEmulatorDataAsksThePersonAndWipesOnlyWhenAllowed() async throws {
        let emulator = DeviceDescriptor(
            id: "Test_Pixel", name: "Test Pixel", kind: .emulator, platform: .android, osVersion: "16",
            modelName: "Pixel 9", state: .shutdown, backendID: "android")
        let declined = FakeBackend(id: "android", displayName: "Android", devices: [emulator])
        let denying = Fixture(approvals: [.decide(.deny)], registryBackends: { [$0, declined] })
        let refused = try await denying.started()
        let answer = try await refused.call("wipe_emulator_data", ["device": "Test Pixel"])
        refused.close()
        #expect(answer.isError)
        #expect(answer.text.hasPrefix("The user declined to "), "\(answer.text)")
        #expect(declined.wiped.isEmpty)

        let android = FakeBackend(id: "android", displayName: "Android", devices: [emulator])
        let fixture = Fixture(approvals: [.decide(.allowOnce)], registryBackends: { [$0, android] })
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("wipe_emulator_data", ["device": "Test Pixel"])
        #expect(!result.isError, "\(result.text)")
        #expect(android.wiped == ["Test_Pixel"])
        let request = try #require(fixture.approvals.requests.first)
        #expect(request.title == "Wipe the data of the emulator Test Pixel?")
    }

    @Test func editEmulatorAndDuplicateEmulatorReachTheRegistryWithoutAsking() async throws {
        let emulator = DeviceDescriptor(
            id: "Test_Pixel", name: "Test Pixel", kind: .emulator, platform: .android, osVersion: "16",
            modelName: "Pixel 9", state: .shutdown, backendID: "android")
        let android = FakeBackend(id: "android", displayName: "Android", devices: [emulator])
        let fixture = Fixture(registryBackends: { [$0, android] })
        let client = try await fixture.started()
        defer { client.close() }

        let read = try await client.call("edit_emulator", ["device": "Test Pixel", "format": "json"])
        let settings = try #require(try JSONSerialization.jsonObject(with: Data(read.text.utf8)) as? [String: Any])
        #expect(settings["memory_mb"] as? Int == 2048)
        #expect(settings["storage_mb"] as? Int == 6144)
        #expect(settings["boot"] as? String == "quick")

        let edited = try await client.call(
            "edit_emulator", ["device": "Test Pixel", "memory_mb": 3072, "cores": 2, "boot": "cold", "name": "Renamed"])
        #expect(!edited.isError, "\(edited.text)")
        let saved = try await android.emulatorConfiguration("Test_Pixel")
        #expect(saved == EmulatorConfiguration(name: "Renamed", memoryMB: 3072, cores: 2, storageMB: 6144, bootOption: .coldBoot))

        let copy = try await client.call("duplicate_emulator", ["device": "Test_Pixel", "name": "Test Copy"])
        #expect(!copy.isError, "\(copy.text)")
        #expect(copy.text.contains("id Test_Copy."), "\(copy.text)")
        #expect(try await android.devices().contains { $0.id == "Test_Copy" && $0.state == .shutdown })
        let taken = try await client.call("duplicate_emulator", ["device": "Test_Pixel", "name": "test copy"])
        #expect(taken.isError && taken.text.contains("already exists"), "\(taken.text)")
        #expect(fixture.approvals.requests.isEmpty)
    }

    @Test func listSimulatorModelsSaysWhyAndroidCannotBeMadeWithoutASystemImage() async throws {
        let fixture = Fixture(registryBackends: { [$0, Self.androidBackend(images: false)] })
        let client = try await fixture.started()
        defer { client.close() }

        let text = try await client.call("list_simulator_models")
        #expect(text.text.hasSuffix("Android: \(DeviceCatalog.noAndroidSystemImage)"), "\(text.text)")
        let json = try await client.call("list_simulator_models", ["format": "json"])
        let object = try #require(try JSONSerialization.jsonObject(with: Data(json.text.utf8)) as? [String: Any])
        let unavailable = try #require(object["unavailable"] as? [[String: String]])
        #expect(unavailable == [["platform": "android", "reason": DeviceCatalog.noAndroidSystemImage]])
    }

    @Test func createSimulatorAsksNobodyAndDeleteSimulatorAsksByName() async throws {
        let fixture = Fixture(approvals: [.decide(.allowOnce)])
        let client = try await fixture.started()
        defer { client.close() }

        let created = try await client.call(
            "create_simulator", ["name": "Made By Tool", "model": "iPhone 17", "os_version": "26.3"])
        #expect(!created.isError, "\(created.text)")
        #expect(created.text.contains("Made By Tool") && created.text.contains("FAKE-NEW-1"), "\(created.text)")
        #expect(fixture.approvals.requests.isEmpty)
        let made = try #require(await fixture.registry.devices().first { $0.name == "Made By Tool" })
        #expect(made.state == .shutdown)
        #expect(made.osVersion == "26.3")

        let unknownModel = try await client.call("create_simulator", ["name": "x", "model": "iPhone 99"])
        #expect(unknownModel.isError)
        #expect(unknownModel.text.contains("iPhone 17"), "\(unknownModel.text)")

        let deleted = try await client.call("delete_simulator", ["device": "FAKE-NEW-1"])
        #expect(!deleted.isError, "\(deleted.text)")
        let request = try #require(fixture.approvals.requests.first)
        #expect(request.title == "Delete the simulator Made By Tool?")
        #expect(request.detail?.contains("erased") == true)
        #expect(await fixture.registry.devices().contains { $0.name == "Made By Tool" } == false)
    }

    @Test func cloningAndErasingReachTheSimulatorBackendAndEveryEraseAsks() async throws {
        let fixture = Fixture(approvals: [.decide(.allowForSession), .decide(.deny)])
        let client = try await fixture.started()
        defer { client.close() }

        let cloned = try await client.call("clone_simulator", ["device": "Fake iPad", "name": "Test Copy"])
        #expect(!cloned.isError, "\(cloned.text)")
        let copy = try #require(await fixture.registry.devices().first { $0.name == "Test Copy" })
        #expect(copy.id != "FAKE-IPAD" && copy.state == .shutdown && copy.platform == .iPadOS)
        #expect(cloned.text.contains(copy.id.rawValue))
        let running = try await client.call("erase_simulator", ["device": "FAKE-IPHONE"])
        #expect(running.isError && running.text.contains("shutdown_device"))
        #expect(fixture.approvals.requests.isEmpty)

        let erased = try await client.call("erase_simulator", ["device": "Test Copy"])
        #expect(!erased.isError, "\(erased.text)")
        let refused = try await client.call("erase_simulator", ["device": "Test Copy"])
        #expect(refused.isError && refused.text.contains("declined"))
        #expect(fixture.backend.wiped == [copy.id])
        #expect(await fixture.registry.devices().contains(copy))
        let requests = fixture.approvals.requests
        #expect(requests.count == 2)
        #expect(requests.allSatisfy { $0.deviceID == copy.id && $0.erasesData && $0.askedEveryTime })
    }

    @Test func aTemporarySimulatorIsRecordedAndItsMakerDeletesItWithoutAsking() async throws {
        let record = TemporarySimulatorRecord(
            fileURL: FileManager.default.temporaryDirectory
                .appending(path: "TemporaryAgent-\(UUID().uuidString)/TemporarySimulators.json"))
        defer { try? FileManager.default.removeItem(at: record.fileURL.deletingLastPathComponent()) }
        let fixture = Fixture(approvals: [.decide(.deny)], options: { $0.temporarySimulators = record })
        let client = try await fixture.started()
        defer { client.close() }

        let created = try await client.call(
            "create_simulator", ["name": "Throwaway", "model": "iPhone 17", "temporary": true])
        #expect(!created.isError, "\(created.text)")
        #expect(created.text.contains("temporary") && created.text.contains("without asking"), "\(created.text)")
        #expect(record.ids == ["FAKE-NEW-1"])
        #expect(await fixture.registry.devices().contains { $0.name == "Throwaway" })

        // The connection that made it deletes it early without asking anyone, even with approvals denied.
        let deleted = try await client.call("delete_simulator", ["device": "FAKE-NEW-1"])
        #expect(!deleted.isError, "\(deleted.text)")
        #expect(fixture.approvals.requests.isEmpty)
        #expect(await fixture.registry.devices().contains { $0.name == "Throwaway" } == false)
        #expect(record.ids.isEmpty)
    }

    @Test func closingTheConnectionDeletesItsTemporarySimulatorsAndNoOthers() async throws {
        let record = TemporarySimulatorRecord(
            fileURL: FileManager.default.temporaryDirectory
                .appending(path: "TemporaryAgent-\(UUID().uuidString)/TemporarySimulators.json"))
        defer { try? FileManager.default.removeItem(at: record.fileURL.deletingLastPathComponent()) }
        let fixture = Fixture(approvals: [.decide(.deny)], options: { $0.temporarySimulators = record })
        let first = try await fixture.started()
        let second = try await fixture.connect(name: "second")
        defer { second.close() }

        let kept = try await second.call("create_simulator", ["name": "Kept", "model": "iPhone 17"])
        #expect(!kept.isError, "\(kept.text)")
        let throwaway = try await first.call(
            "create_simulator", ["name": "Throwaway", "model": "iPhone 17", "temporary": true])
        #expect(!throwaway.isError, "\(throwaway.text)")
        #expect(await fixture.registry.devices().contains { $0.name == "Throwaway" })

        first.close()
        let gone = await eventually { await fixture.registry.devices().contains { $0.name == "Throwaway" } == false }
        #expect(gone, "closing the connection deletes its temporary simulator")
        #expect(await fixture.registry.devices().contains { $0.name == "Kept" })
        #expect(await fixture.registry.devices().contains { $0.id == "FAKE-IPAD" })

        // Another connection still asks before deleting a simulator it did not make as temporary.
        let ask = try await second.call("delete_simulator", ["device": "FAKE-IPAD"])
        #expect(ask.isError)
        #expect(fixture.approvals.requests.count == 1)
    }

    @Test func aDeclinedDeletionDeletesNothing() async throws {
        let fixture = Fixture(approvals: [.decide(.deny)])
        let client = try await fixture.started()
        defer { client.close() }

        let result = try await client.call("delete_simulator", ["device": "FAKE-IPAD"])
        #expect(result.isError)
        #expect(result.text.hasPrefix("The user declined to "), "\(result.text)")
        #expect(await fixture.registry.devices().contains { $0.id == "FAKE-IPAD" })

        await #expect(throws: MCPError.self) { try await client.call("delete_simulator") }
        let physical = try await client.call("delete_simulator", ["device": "FAKE-PHONE"])
        #expect(physical.isError)
        #expect(fixture.approvals.requests.count == 1, "only the simulator was asked about")
    }
}
