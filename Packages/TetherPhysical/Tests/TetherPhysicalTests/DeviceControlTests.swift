import Foundation
import TetherCore
import Testing

@testable import TetherPhysical

/// The consent the app and the standalone host share (`DeviceControlConsent`), kept in a file as
/// the standalone host keeps it, and what a real device offers with and without it. A fake
/// `devicectl` answers from fixtures: nothing here starts a process or touches a device.
@Suite("Device control consent")
struct DeviceControlTests {
    private func folder() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appending(path: "DeviceControlTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func consent(in folder: URL) -> DeviceControlConsent {
        DeviceControlConsent(storage: DeviceControlFile(url: folder.appending(path: "State/DeviceControl.json")), setupHint: "run tether control on", runnerHint: "add a team")
    }

    @Test func aMissingFileMeansNothingWasChosen() throws {
        let consent = consent(in: try folder())
        #expect(consent.deviceIDs.isEmpty)
        #expect(consent.teamID == nil)
        #expect(consent.customBundlePrefix == nil)
        #expect(!consent.allowsDriver(onDeviceWithUDID: "00008140-000A0B0C0D0E0F01"))
    }

    @Test func choicesAreKeptInTheFileAndReadBackByAnotherConsent() throws {
        let folder = try folder()
        let first = consent(in: folder)
        first.teamID = "  ABCDE12345 \n"
        first.customBundlePrefix = "com.example"
        first.grant(udid: "00008140-000a0b0c0d0e0f01", deviceID: DeviceID(Fixture.phoneID))

        // The file is what the next run of the host reads.
        let second = consent(in: folder)
        #expect(second.teamID == "ABCDE12345")
        #expect(second.customBundlePrefix == "com.example")
        // UDIDs compare without regard to case.
        #expect(second.allowsDriver(onDeviceWithUDID: "00008140-000A0B0C0D0E0F01"))
        #expect(second.isSetUp(DeviceID(Fixture.phoneID)))
        #expect(second.deviceIDs == [DeviceID(Fixture.phoneID)])
        #expect(!second.allowsDriver(onDeviceWithUDID: "00008140-000A0B0C0D0E0F02"))

        let text = try String(contentsOf: folder.appending(path: "State/DeviceControl.json"), encoding: .utf8)
        #expect(text.contains("ABCDE12345"))

        // Removing it by the device ID alone forgets the UDID too.
        second.revoke(udid: nil, deviceID: DeviceID(Fixture.phoneID))
        #expect(!first.allowsDriver(onDeviceWithUDID: "00008140-000A0B0C0D0E0F01"))
        #expect(first.deviceIDs.isEmpty)
        // An empty team is no team.
        second.teamID = " "
        #expect(first.teamID == nil)
    }

    @Test func theChosenTeamWinsOverTheEnvironment() throws {
        let consent = consent(in: try folder())
        let environment = [DriverConfiguration.teamVariable: "ENVTEAM000"]
        #expect(consent.configuration(projectURL: nil, environment: environment).developmentTeam == "ENVTEAM000")
        consent.teamID = "ABCDE12345"
        #expect(consent.configuration(projectURL: nil, environment: environment).developmentTeam == "ABCDE12345")
        #expect(consent.configuration(projectURL: nil, environment: [:]).developmentTeam == "ABCDE12345")
    }

    @Test func anUnreadableFileMeansNothingWasChosen() throws {
        let folder = try folder()
        let url = folder.appending(path: "State/DeviceControl.json")
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("not json".utf8).write(to: url)
        #expect(consent(in: folder).deviceIDs.isEmpty)
    }

    // MARK: A real device with and without consent

    private func backend(consent: DeviceControlConsent, onlyUDIDs: Set<String>? = nil) -> PhysicalDeviceBackend {
        PhysicalDeviceBackend(
            options: PhysicalBackendOptions(
                onlyUDIDs: onlyUDIDs, driverPolicy: .consented(consent),
                driverConfiguration: { consent.configuration(projectURL: nil, environment: [:]) },
                pollInterval: .seconds(3600), mirror: .screenshots
            ),
            deviceCtl: DeviceCtl(runner: ConnectionSwitchTests.FakeDeviceCtl(transport: "wired").runner)
        )
    }

    @Test func aDeviceThePersonDidNotNameOnlyMirrors() async throws {
        let consent = consent(in: try folder())
        let backend = backend(consent: consent)
        let phone = DeviceID(Fixture.phoneID)
        let devices = try await backend.devices()
        #expect(devices.map(\.id) == [phone])
        #expect(devices.first?.kind == .physical)

        let viewOnly = try await backend.openSession(for: phone)
        #expect(viewOnly.capabilities.contains(.display))
        #expect(!viewOnly.capabilities.contains(.touch))
        #expect(!viewOnly.capabilities.contains(.keyboard))
        #expect(!viewOnly.capabilities.contains(.uiTree))
        await viewOnly.invalidate()

        let udid = try #require(await backend.hardwareUDID(for: phone))
        consent.grant(udid: udid, deviceID: phone)
        // The runner needs a team as well: consent alone, on a phone without live input, gives
        // nothing more.
        let withoutTeam = try await backend.openSession(for: phone)
        #expect(!withoutTeam.capabilities.contains(.touch))
        await withoutTeam.invalidate()

        consent.teamID = "ABCDE12345"
        let controlled = try await backend.openSession(for: phone)
        #expect(controlled.capabilities.isSuperset(of: [.display, .touch, .multiTouch, .keyboard, .hardwareButtons, .uiTree]))
        await controlled.invalidate()
    }

    @Test func onlyTheNamedDevicesAreListed() async throws {
        let consent = consent(in: try folder())
        let everything = try await backend(consent: consent).devices()
        let udid = try #require(await backend(consent: consent).hardwareUDID(for: DeviceID(Fixture.phoneID)))
        #expect(!everything.isEmpty)
        // Named in either case, as `--physical-simulator` takes a UDID.
        #expect(try await backend(consent: consent, onlyUDIDs: [udid.lowercased()]).devices().map(\.id) == [DeviceID(Fixture.phoneID)])
        #expect(try await backend(consent: consent, onlyUDIDs: ["00000000-0000-0000-0000-00000000FFFF"]).devices().isEmpty)
    }
}
