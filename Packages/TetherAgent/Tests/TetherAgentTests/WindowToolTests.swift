import Foundation
import Testing
import TetherAgent
import TetherCore

/// An `AgentWindowControl` that records what it was asked and answers as told.
@MainActor
final class RecordingWindow: AgentWindowControl {
    private(set) var calls: [(AgentWindowAction, DeviceID)] = []
    var refusal: String?

    func perform(_ action: AgentWindowAction, on device: DeviceID) async throws -> String {
        calls.append((action, device))
        if let refusal { throw AgentWindowRefusal(refusal) }
        return "\(action.rawValue) \(device.rawValue)"
    }
}

@Suite struct WindowToolTests {
    static let tools = [
        "select_device", "start_mirroring", "stop_mirroring", "reconnect_mirroring", "remove_device_from_list", "unpair_device",
    ]

    @Test func theToolsAreListedOnlyWithAWindow() async throws {
        let without = Fixture()
        let plain = try await without.started()
        defer { plain.close() }
        let listed = try await plain.request("tools/list")["tools"]?.array.compactMap { $0["name"]?.string } ?? []
        #expect(Self.tools.allSatisfy { !listed.contains($0) })

        let window = RecordingWindow()
        let with = Fixture(options: { $0.window = window })
        let client = try await with.started()
        defer { client.close() }
        let names = try await client.request("tools/list")["tools"]?.array.compactMap { $0["name"]?.string } ?? []
        #expect(Self.tools.allSatisfy { names.contains($0) })
    }

    @Test func aHeadlessServerOffersNoWindowTools() async throws {
        let window = RecordingWindow()
        let fixture = Fixture(options: {
            $0.window = window
            $0.headless = true
        })
        let client = try await fixture.started()
        defer { client.close() }
        let names = try await client.request("tools/list")["tools"]?.array.compactMap { $0["name"]?.string } ?? []
        #expect(!names.isEmpty)
        #expect(Self.tools.allSatisfy { !names.contains($0) })
    }

    @Test func eachToolReachesTheWindowWithItsActionAndDevice() async throws {
        let window = RecordingWindow()
        let fixture = Fixture(options: { $0.window = window })
        let client = try await fixture.started()
        defer { client.close() }
        let actions: [(String, AgentWindowAction)] = [
            ("select_device", .selectDevice),
            ("start_mirroring", .startMirroring),
            ("stop_mirroring", .stopMirroring),
            ("reconnect_mirroring", .reconnectMirroring),
            ("remove_device_from_list", .removeFromList),
        ]
        for (tool, action) in actions {
            let result = try await client.call(tool, ["device": "Fake iPhone"])
            #expect(!result.isError, "\(tool): \(result.text)")
            #expect(result.text == "\(action.rawValue) FAKE-IPHONE")
        }
        let calls = await window.calls
        #expect(calls.map(\.0) == actions.map(\.1))
        #expect(calls.allSatisfy { $0.1 == "FAKE-IPHONE" })
        // None of them asks the person.
        #expect(fixture.approvals.requests.isEmpty)
    }

    @Test func aRefusalIsTheAgentsError() async throws {
        let window = RecordingWindow()
        await MainActor.run { window.refusal = "Tether's window is closed." }
        let fixture = Fixture(options: { $0.window = window })
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("select_device", ["device": "FAKE-IPHONE"])
        #expect(result.isError)
        #expect(result.text == "Tether's window is closed.")
    }

    @Test func theCoreRefusesBeforeTheWindowIsAsked() async throws {
        let window = RecordingWindow()
        let fixture = Fixture(options: { $0.window = window })
        let client = try await fixture.started()
        defer { client.close() }
        let shutDown = try await client.call("start_mirroring", ["device": "FAKE-IPAD"])
        #expect(shutDown.isError)
        #expect(shutDown.text.contains("not running"))
        let real = try await client.call("remove_device_from_list", ["device": "FAKE-PHONE"])
        #expect(real.isError)
        #expect(real.text.contains("real device"))
        #expect(await window.calls.isEmpty)
    }

    // MARK: unpair_device

    @Test func unpairingAsksThePersonByNameAndThenReachesTheWindow() async throws {
        let window = RecordingWindow()
        let fixture = Fixture(approvals: [.decide(.allowOnce)], options: { $0.window = window })
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("unpair_device", ["device": "Fake Phone"])
        #expect(!result.isError, "\(result.text)")
        #expect(result.text == "unpairDevice FAKE-PHONE")
        let request = try #require(fixture.approvals.requests.first)
        #expect(request.tool == "unpair_device")
        #expect(request.title == "Unpair Fake Phone from this Mac?")
        #expect(request.detail?.contains("Trust") == true)
        // Asked every time, so no "always" is offered.
        #expect(request.erasesData)
        #expect(request.askedEveryTime)
        #expect(!request.canStopAsking)
        #expect(request.actionKey == "unpair_device")
        #expect(await window.calls.map(\.0) == [.unpairDevice])
    }

    @Test func decliningLeavesTheWindowAlone() async throws {
        let window = RecordingWindow()
        let fixture = Fixture(approvals: [.decide(.deny)], options: { $0.window = window })
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("unpair_device", ["device": "FAKE-PHONE"])
        #expect(result.isError)
        #expect(await window.calls.isEmpty)
    }

    @Test func allowingForTheSessionOrAlwaysNeverCoversUnpairing() async throws {
        let window = RecordingWindow()
        let fixture = Fixture(approvals: [.decide(.allowForSession), .decide(.allowAlways)], options: { $0.window = window })
        let client = try await fixture.started()
        defer { client.close() }
        for _ in 0..<3 {
            let result = try await client.call("unpair_device", ["device": "FAKE-PHONE"])
            #expect(!result.isError, "\(result.text)")
        }
        // Each call asked again.
        #expect(fixture.approvals.requests.count == 3)
        #expect(fixture.approvals.requests.allSatisfy { $0.erasesData })
    }

    @Test func aSimulatorIsRefusedWithoutAskingAnyone() async throws {
        let window = RecordingWindow()
        let fixture = Fixture(approvals: [.decide(.allowOnce)], options: { $0.window = window })
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("unpair_device", ["device": "FAKE-IPAD"])
        #expect(result.isError)
        #expect(result.text.contains("simulator or emulator"))
        #expect(fixture.approvals.requests.isEmpty)
        #expect(await window.calls.isEmpty)
    }

    @Test func aWindowRefusalAfterApprovalIsTheAgentsError() async throws {
        let window = RecordingWindow()
        await MainActor.run { window.refusal = "Fake Phone could not be unpaired: it is not reachable." }
        let fixture = Fixture(approvals: [.decide(.allowOnce)], options: { $0.window = window })
        let client = try await fixture.started()
        defer { client.close() }
        let result = try await client.call("unpair_device", ["device": "FAKE-PHONE"])
        #expect(result.isError)
        #expect(result.text == "Fake Phone could not be unpaired: it is not reachable.")
    }
}
