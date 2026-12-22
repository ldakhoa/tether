import Foundation
import Synchronization
import Testing
import TetherCore
@testable import TetherPhysical

/// A Mac that offers its enrolled lab phones lists those phones and no other: a device it was not
/// told about is never asked anything, by any command but the list itself.
@Suite struct LabListingTests {
    /// The fixture's iPhone (`A001`) is enrolled; its iPad (`A003`) is someone else's.
    static let enrolledUDID = "00000000-000000000000A001"
    static let otherID = Fixture.iPadID
    static let otherUDID = "00000000-000000000000A003"

    /// `devicectl` answering from the fixtures and writing down every command it was given.
    final class RecordingDeviceCtl: Sendable {
        let commands = Mutex<[[String]]>([])

        var runner: DeviceCtl.Runner {
            { [self] _, arguments, _, _ in
                commands.withLock { $0.append(arguments) }
                guard arguments.first == "devicectl", let flag = arguments.firstIndex(of: "--json-output") else {
                    return ProcessOutput(status: 0, standardOutput: Data(), standardError: Data())
                }
                let command = Array(arguments[1..<flag])
                let body: Data
                if command.starts(with: ["list", "devices"]) {
                    body = try Fixture.data("list-devices")
                } else if command.starts(with: ["device", "info", "lockState"]) {
                    body = try Fixture.data("lockState")
                } else {
                    body = Data(#"{"info":{"jsonVersion":5,"outcome":"success"},"result":{}}"#.utf8)
                }
                try body.write(to: URL(fileURLWithPath: arguments[flag + 1]))
                return ProcessOutput(status: 0, standardOutput: Data(), standardError: Data())
            }
        }

        /// Every command but `list devices` that names `id` or `udid` in any argument.
        func commands(naming id: String, _ udid: String) -> [[String]] {
            commands.withLock { $0 }.filter { arguments in
                !arguments.contains("list")
                    && arguments.contains { $0.localizedCaseInsensitiveContains(id) || $0.localizedCaseInsensitiveContains(udid) }
            }
        }
    }

    @Test func onlyTheEnrolledPhoneIsListedAndNoOtherDeviceIsAskedAnything() async throws {
        let enrolled = Mutex<Set<String>>([Self.enrolledUDID.lowercased()])
        let fake = RecordingDeviceCtl()
        let backend = PhysicalDeviceBackend(
            options: PhysicalBackendOptions(
                listedUDIDs: { enrolled.withLock { $0 } }, pollInterval: .seconds(3600), mirror: .screenshots
            ),
            deviceCtl: DeviceCtl(runner: fake.runner)
        )
        #expect(try await backend.devices().map(\.id) == [DeviceID(Fixture.phoneID)])
        // A guessed ID opens nothing and asks nothing.
        await #expect(throws: (any Error).self) { _ = try await backend.openSession(for: DeviceID(Self.otherID)) }
        _ = try await backend.devices()
        #expect(fake.commands(naming: Self.otherID, Self.otherUDID).isEmpty)
        // Enrolled while the backend runs: listed from the next listing, with no restart.
        enrolled.withLock { _ = $0.insert(Self.otherUDID) }
        #expect(Set(try await backend.devices().map(\.id)) == [DeviceID(Fixture.phoneID), DeviceID(Self.otherID)])
        // And unenrolled again: gone from the next listing.
        enrolled.withLock { _ = $0.remove(Self.otherUDID) }
        #expect(try await backend.devices().map(\.id) == [DeviceID(Fixture.phoneID)])
    }

    @Test func aFixedListStillWorksAsBefore() {
        let options = PhysicalBackendOptions(onlyUDIDs: ["abc"])
        #expect(options.onlyUDIDs == ["ABC"])
        #expect(PhysicalBackendOptions().onlyUDIDs == nil)
    }
}
