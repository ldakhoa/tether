import CoreGraphics
import Foundation
import Testing
import TetherAgent
import TetherAgentTesting
import TetherCore
import TetherCoreTesting

/// `rotate`, `go_back`, `hide_keyboard`, `create_simulator`, `delete_simulator` and the new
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
