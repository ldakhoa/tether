import Foundation
import Synchronization
import TetherCore
import Testing

@testable import TetherPhysical

/// Unpairing through a fake command runner: nothing here starts a process or touches a device.
@Suite("Unpairing")
struct UnpairTests {
    /// A stand-in for `xcrun` that records what it was asked and answers from fixtures.
    final class FakeRunner: Sendable {
        private let calls = Mutex<[[String]]>([])
        private let listing: Mutex<Data>
        private let unpairFailure: Mutex<String?>
        /// How many more `manage` commands fail with a CoreDevice error code.
        private let unknown = Mutex<(code: Int, left: Int)>((0, 0))

        init(listing: Data, unpairFailure: String? = nil) {
            self.listing = Mutex(listing)
            self.unpairFailure = Mutex(unpairFailure)
        }

        /// Every `devicectl` call so far, without the trailing `--json-output …` options.
        var commands: [[String]] {
            calls.withLock { $0 }
        }

        var unpairs: [[String]] {
            commands.filter { $0.starts(with: ["manage", "unpair"]) }
        }

        func failManaging(code: Int, times: Int) { unknown.withLock { $0 = (code, times) } }

        private func nextUnknown() -> Int? {
            unknown.withLock { unknown in
                guard unknown.left > 0 else { return nil }
                unknown.left -= 1
                return unknown.code
            }
        }

        func setListing(_ data: Data) { listing.withLock { $0 = data } }

        var runner: DeviceCtl.Runner {
            { [self] executable, arguments, _, _ in
                guard arguments.first == "devicectl", let flag = arguments.firstIndex(of: "--json-output") else {
                    return ProcessOutput(status: 0, standardOutput: Data(), standardError: Data())
                }
                let command = Array(arguments[1..<flag])
                calls.withLock { $0.append(command) }
                let output = URL(fileURLWithPath: arguments[flag + 1])
                let body: Data
                if command.starts(with: ["list", "devices"]) {
                    body = listing.withLock { $0 }
                } else if command.starts(with: ["device", "info", "lockState"]) {
                    body = try Fixture.data("lockState")
                } else if command.first == "manage", let code = nextUnknown() {
                    body = Data(
                        """
                        {"error":{"code":\(code),"domain":"com.apple.dt.CoreDeviceError",\
                        "userInfo":{"NSLocalizedDescription":{"string":"The specified device was not found."}}},\
                        "info":{"jsonVersion":5,"outcome":"failed"}}
                        """.utf8)
                } else if command.starts(with: ["manage", "unpair"]), let failure = unpairFailure.withLock({ $0 }) {
                    body = Data(
                        """
                        {"error":{"code":4000,"domain":"com.apple.dt.CoreDeviceError",\
                        "userInfo":{"NSLocalizedDescription":{"string":"\(failure)"}}},\
                        "info":{"jsonVersion":5,"outcome":"failed"}}
                        """.utf8)
                } else {
                    body = Data(#"{"info":{"jsonVersion":5,"outcome":"success"},"result":{}}"#.utf8)
                }
                try body.write(to: output)
                return ProcessOutput(status: 0, standardOutput: Data(), standardError: Data())
            }
        }
    }

    private func backend(_ runner: FakeRunner, includeSimulators: Bool = true, pairingWindow: Duration = .seconds(60)) -> PhysicalDeviceBackend {
        PhysicalDeviceBackend(
            options: PhysicalBackendOptions(includeSimulators: includeSimulators),
            deviceCtl: DeviceCtl(runner: runner.runner),
            timing: .init(
                pairingWindow: pairingWindow, pairingRetry: .milliseconds(1), unpairingCheck: .milliseconds(1))
        )
    }

    private func listing(pairing: String? = nil, for id: String = Fixture.phoneID) throws -> Data {
        let data = try Fixture.data("list-devices")
        guard let pairing else { return data }
        var root = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        var result = try #require(root["result"] as? [String: Any])
        var devices = try #require(result["devices"] as? [[String: Any]])
        for index in devices.indices where devices[index]["identifier"] as? String == id {
            var connection = devices[index]["connectionProperties"] as? [String: Any] ?? [:]
            connection["pairingState"] = pairing
            devices[index]["connectionProperties"] = connection
            if var properties = devices[index]["properties"] as? [String: Any],
                var inner = properties["connection"] as? [String: Any]
            {
                inner["pairingState"] = pairing
                properties["connection"] = inner
                devices[index]["properties"] = properties
            }
        }
        result["devices"] = devices
        root["result"] = result
        return try JSONSerialization.data(withJSONObject: root)
    }

    @Test func unpairsWithTheManageUnpairCommand() async throws {
        let runner = FakeRunner(listing: try listing())
        let backend = backend(runner)
        try await backend.unpairDevice(DeviceID(Fixture.phoneID))
        #expect(runner.unpairs == [["manage", "unpair", "--device", Fixture.phoneID]])
    }

    @Test func pairingAgainListsTheDeviceAtOnce() async throws {
        let runner = FakeRunner(listing: try listing())
        let backend = backend(runner)
        try await backend.unpairDevice(DeviceID(Fixture.phoneID))
        let unpaired = try #require(try await backend.devices().first { $0.id == DeviceID(Fixture.phoneID) })
        #expect(unpaired.canBePaired)

        try await backend.pairDevice(DeviceID(Fixture.phoneID))

        #expect(runner.commands.contains(["manage", "pair", "--device", Fixture.phoneID]))
        // The minute in which an unpaired device is held as not paired has ended with it.
        let paired = try #require(try await backend.devices().first { $0.id == DeviceID(Fixture.phoneID) })
        #expect(paired.state == .booted)
        #expect(!paired.canBePaired)
        // There is nothing left to pair, so devicectl is not asked again.
        await #expect(throws: DeviceError.self) { try await backend.pairDevice(DeviceID(Fixture.phoneID)) }
        #expect(runner.commands.filter { $0.starts(with: ["manage", "pair"]) }.count == 1)
    }

    @Test func pairingWaitsForTrustWhileTheDeviceIsUnknown() async throws {
        let runner = FakeRunner(listing: try listing(pairing: "unpaired"))
        let backend = backend(runner)
        _ = try await backend.devices()
        runner.failManaging(code: 1000, times: 3)
        try await backend.pairDevice(DeviceID(Fixture.phoneID))
        #expect(runner.commands.filter { $0.starts(with: ["manage", "pair"]) }.count == 4)
    }

    @Test func pairingThatIsNeverTrustedSaysWhatToDo() async throws {
        let runner = FakeRunner(listing: try listing(pairing: "unpaired"))
        let backend = backend(runner, pairingWindow: .milliseconds(20))
        _ = try await backend.devices()
        runner.failManaging(code: 1000, times: .max)
        do {
            try await backend.pairDevice(DeviceID(Fixture.phoneID))
            Issue.record("expected a failure")
        } catch {
            #expect(error.localizedDescription.contains("tap Trust"))
            #expect(!error.localizedDescription.contains(Fixture.phoneID))
        }
    }

    @Test func anUnpairingThatLosesTheDeviceHasWorkedOnceItIsNotListedAsPaired() async throws {
        let runner = FakeRunner(listing: try listing())
        let backend = backend(runner)
        _ = try await backend.devices()
        runner.setListing(try listing(pairing: "unpaired"))
        runner.failManaging(code: 1011, times: 1)
        try await backend.unpairDevice(DeviceID(Fixture.phoneID))
        #expect(try await backend.devices().first { $0.id == DeviceID(Fixture.phoneID) }?.isNotPaired == true)
    }

    @Test func anUnpairingThatLosesTheDeviceFailsWhileItIsListedAsPaired() async throws {
        let runner = FakeRunner(listing: try listing())
        let backend = backend(runner)
        _ = try await backend.devices()
        runner.failManaging(code: 1011, times: 1)
        await #expect(throws: DeviceError.self) { try await backend.unpairDevice(DeviceID(Fixture.phoneID)) }
        #expect(try await backend.devices().first { $0.id == DeviceID(Fixture.phoneID) }?.isNotPaired == false)
    }

    @Test func theDeviceListsAsNotPairedAfterwards() async throws {
        let runner = FakeRunner(listing: try listing())
        let backend = backend(runner)
        let before = try await backend.devices().first { $0.id == DeviceID(Fixture.phoneID) }
        #expect(before?.canBeUnpaired == true)

        try await backend.unpairDevice(DeviceID(Fixture.phoneID))

        // devicectl still lists it as paired for a moment: the list says not paired anyway.
        let after = try #require(try await backend.devices().first { $0.id == DeviceID(Fixture.phoneID) })
        #expect(after.state == .unavailable)
        #expect(after.unavailabilityReason == DeviceDescriptor.notPairedReason)
        #expect(after.isNotPaired)
        #expect(!after.canBeUnpaired)
        #expect(after.unavailabilityReason?.contains("Trust") == true)
        // The other devices are unchanged.
        let pad = try #require(try await backend.devices().first { $0.id == DeviceID(Fixture.iPadID) })
        #expect(pad.isNotPaired == false)
    }

    @Test func aDeviceDevicectlNoLongerListsStaysListedAsNotPaired() async throws {
        let runner = FakeRunner(listing: try listing())
        let backend = backend(runner)
        _ = try await backend.devices()
        try await backend.unpairDevice(DeviceID(Fixture.phoneID))

        // Now devicectl drops it from its list.
        var root = try #require(JSONSerialization.jsonObject(with: try listing()) as? [String: Any])
        var result = try #require(root["result"] as? [String: Any])
        var devices = try #require(result["devices"] as? [[String: Any]])
        devices.removeAll { $0["identifier"] as? String == Fixture.phoneID }
        result["devices"] = devices
        root["result"] = result
        runner.setListing(try JSONSerialization.data(withJSONObject: root))

        let phone = try #require(try await backend.devices().first { $0.id == DeviceID(Fixture.phoneID) })
        #expect(phone.isNotPaired)
    }

    @Test func theUnpairingIsBroadcast() async throws {
        let runner = FakeRunner(listing: try listing())
        let backend = backend(runner)
        _ = try await backend.devices()
        let changes = backend.deviceChanges()
        var iterator = changes.makeAsyncIterator()
        // The first delivery is whatever was last broadcast (maybe nothing yet): unpair, then wait
        // for the list that has the phone as not paired.
        try await backend.unpairDevice(DeviceID(Fixture.phoneID))
        var sawNotPaired = false
        for _ in 0..<5 {
            guard let devices = await iterator.next() else { break }
            if devices.first(where: { $0.id == DeviceID(Fixture.phoneID) })?.isNotPaired == true {
                sawNotPaired = true
                break
            }
        }
        #expect(sawNotPaired)
    }

    @Test func aDeviceThatIsAlreadyNotPairedIsRefusedWithoutRunningAnything() async throws {
        let runner = FakeRunner(listing: try listing(pairing: "unpaired"))
        let backend = backend(runner)
        let error = await #expect(throws: DeviceError.self) { try await backend.unpairDevice(DeviceID(Fixture.phoneID)) }
        #expect("\(String(describing: error))".contains("nothing to unpair"))
        #expect(runner.unpairs.isEmpty)
    }

    @Test func aWatchIsRefusedWithoutRunningAnything() async throws {
        let runner = FakeRunner(listing: try listing())
        let backend = backend(runner)
        await #expect(throws: DeviceError.self) { try await backend.unpairDevice(DeviceID(Fixture.watchID)) }
        #expect(runner.unpairs.isEmpty)
    }

    @Test func aSimulatorIsRefusedWithoutRunningAnything() async throws {
        let runner = FakeRunner(listing: try listing())
        let backend = backend(runner)
        let error = await #expect(throws: DeviceError.self) { try await backend.unpairDevice(DeviceID(Fixture.simulatorID)) }
        #expect("\(String(describing: error))".contains("simulator or emulator"))
        #expect(runner.unpairs.isEmpty)
    }

    @Test func anUnknownDeviceIsNotFound() async throws {
        let runner = FakeRunner(listing: try listing())
        let backend = backend(runner)
        await #expect(throws: DeviceError.deviceNotFound("nope")) { try await backend.unpairDevice(DeviceID("nope")) }
        #expect(runner.unpairs.isEmpty)
    }

    @Test func aDevicectlFailureReachesTheCallerAndLeavesTheDevicePaired() async throws {
        let runner = FakeRunner(listing: try listing(), unpairFailure: "The device disconnected.")
        let backend = backend(runner)
        let error = await #expect(throws: DeviceError.self) { try await backend.unpairDevice(DeviceID(Fixture.phoneID)) }
        let text = "\(String(describing: error))"
        #expect(text.contains("unpair Test iPhone"))
        #expect(text.contains("not reachable"))
        let phone = try #require(try await backend.devices().first { $0.id == DeviceID(Fixture.phoneID) })
        #expect(phone.canBeUnpaired)
    }
}
