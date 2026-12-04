import AppKit
import Foundation
import SwiftUI
import Testing
import TetherCore
import TetherPhysical
import TetherTheme
@testable import Tether

// Every team ID, name, UDID and device here is made up.

private func scratchDefaults() -> UserDefaults {
    let name = "DeviceControlTests-\(UUID().uuidString)"
    let defaults = UserDefaults(suiteName: name)!
    defaults.removePersistentDomain(forName: name)
    return defaults
}

private func phone(_ state: DeviceState = .booted, reason: String? = nil, name: String = "Test iPhone") -> DeviceDescriptor {
    DeviceDescriptor(
        id: DeviceID("core-0001"), name: name, kind: .physical, platform: .iOS, osVersion: "27.2",
        modelName: "iPhone 17 Pro", state: state, backendID: "physical", unavailabilityReason: reason, connection: .usb
    )
}

private let teamA = SigningTeam(id: "AAAAA11111", name: "Example Studio", isPersonal: false)
private let teamB = SigningTeam(id: "BBBBB22222", name: "Jamie Doe", isPersonal: true)
private let udid = "00008000-0000000000000001"

@MainActor
private func makeModel(
    device: DeviceDescriptor = phone(),
    teams: [SigningTeam] = [teamA, teamB],
    lastSelected: String? = nil,
    xcode: Bool = true,
    defaults: UserDefaults = scratchDefaults(),
    service: FakeDeviceControlService? = nil
) -> (DeviceControlSetupModel, FakeDeviceControlService, DriverConsentStore) {
    let consent = DriverConsentStore(defaults: defaults)
    let fake = service ?? FakeDeviceControlService(udids: [device.id: udid])
    fake.locked = false
    let source = FixedSigningTeams(value: SigningTeamListing(isXcodeInstalled: xcode, teams: teams, lastSelectedTeamID: lastSelected))
    return (DeviceControlSetupModel(device: device, service: fake, teams: source, consent: consent), fake, consent)
}

/// Waits for the model's work to finish, up to two seconds.
@MainActor
private func settle(_ model: DeviceControlSetupModel) async {
    for _ in 0..<200 {
        if !model.isWorking { return }
        try? await Task.sleep(for: .milliseconds(10))
    }
}

@MainActor
struct DeviceControlSetupModelTests {
    @Test func nothingSetUpAsksForTheTeamAndTheSwitch() async {
        let (model, _, _) = makeModel()
        #expect(model.phase == .editing)
        #expect(model.blocker?.contains("Looking for Xcode") == true)
        await model.load()
        #expect(model.checklist == DeviceControlChecklist(paired: .done, developerMode: .done, unlocked: .done))
        // Two teams and no earlier choice: the person picks one.
        #expect(model.trimmedTeamID.isEmpty)
        #expect(model.blocker == "Choose the team to sign the test runner with.")
        model.teamID = teamA.id
        #expect(model.blocker?.contains("Enable UI Automation") == true)
        #expect(!model.canSetUp)
        model.confirmsUIAutomation = true
        #expect(model.blocker == nil)
        #expect(model.canSetUp)
        #expect(model.bundlePrefix == "dev.tether.driver.aaaaa11111")
        #expect(model.runnerBundleID == "dev.tether.driver.aaaaa11111.TetherDriverUITests.xctrunner")
    }

    @Test func teamMissing() async {
        let (model, _, _) = makeModel(teams: [])
        await model.load()
        model.confirmsUIAutomation = true
        #expect(model.blocker?.contains("Xcode › Settings › Accounts") == true)
        model.teamID = "short"
        #expect(model.blocker?.contains("10 letters and digits") == true)
        model.teamID = "CCCCC33333"
        #expect(model.canSetUp)
    }

    @Test func xcodeMissing() async {
        let (model, _, _) = makeModel(xcode: false)
        await model.load()
        model.teamID = teamA.id
        model.confirmsUIAutomation = true
        #expect(model.blocker?.contains("Xcode is not installed") == true)
        #expect(!model.canSetUp)
    }

    @Test func xcodesLastTeamIsTheFirstChoice() async {
        let (model, _, _) = makeModel(lastSelected: teamB.id)
        await model.load()
        #expect(model.teamID == teamB.id)
        #expect(model.selectedTeam?.isPersonal == true)
    }

    @Test func aLockedOrUntrustedDeviceBlocksSetUp() async {
        let (model, fake, _) = makeModel()
        await model.load()
        model.teamID = teamA.id
        model.confirmsUIAutomation = true
        fake.locked = true
        await model.refreshLockState()
        #expect(model.checklist.unlocked.isNeeded)
        #expect(model.blocker == "Finish the steps on the device first.")

        let (untrusted, _, _) = makeModel(device: phone(.unavailable, reason: "Not paired with this Mac: connect it with a cable, unlock it and tap Trust."))
        await untrusted.load()
        #expect(untrusted.checklist.paired.isNeeded)
        #expect(untrusted.blocker?.contains("not available") == true)
    }

    @Test func buildingThenReadyRecordsConsentAndSigning() async {
        let defaults = scratchDefaults()
        let fake = FakeDeviceControlService(udids: [phone().id: udid])
        fake.delay = .milliseconds(50)
        let (model, _, consent) = makeModel(defaults: defaults, service: fake)
        var changes = 0
        model.consentChanged = { changes += 1 }
        await model.load()
        model.teamID = teamA.id
        model.confirmsUIAutomation = true
        model.setUp()
        #expect(model.phase == .working(.building))
        #expect(!model.canSetUp)
        await settle(model)
        #expect(model.phase == .ready)
        #expect(fake.calls == ["setUp"])
        #expect(consent.allowsDriver(onDeviceWithUDID: udid))
        #expect(consent.allowsDriver(onDeviceWithUDID: udid.lowercased()))
        #expect(consent.isSetUp(phone().id))
        #expect(consent.teamID == teamA.id)
        // The derived prefix is not stored: it follows the team.
        #expect(consent.customBundlePrefix == nil)
        #expect(changes == 1)
        // The sheet opened again shows control as set up.
        let (again, _, _) = makeModel(defaults: defaults)
        #expect(again.phase == .ready)
        #expect(again.teamID == teamA.id)
    }

    @Test func failureShowsAdviceTakesConsentBackAndTriesAgain() async {
        let fake = FakeDeviceControlService(udids: [phone().id: udid])
        fake.failures = [
            "The input driver could not start. iOS did not allow UI automation. On the device, turn on Settings › Developer › Enable UI Automation, keep the device unlocked, and start again.",
        ]
        let (model, _, consent) = makeModel(service: fake)
        await model.load()
        model.teamID = teamA.id
        model.customBundlePrefix = "com.example.tools"
        model.confirmsUIAutomation = true
        model.setUp()
        await settle(model)
        guard case .failed(let failure) = model.phase else {
            Issue.record("Expected a failure, got \(model.phase)")
            return
        }
        #expect(failure.summary == "The input driver could not start.")
        #expect(failure.advice?.contains("Enable UI Automation") == true)
        #expect(!consent.allowsDriver(onDeviceWithUDID: udid))
        #expect(fake.calls == ["setUp", "reset"])
        #expect(consent.customBundlePrefix == "com.example.tools")
        // Try Again.
        #expect(model.canSetUp)
        model.setUp()
        await settle(model)
        #expect(model.phase == .ready)
        #expect(consent.allowsDriver(onDeviceWithUDID: udid))
    }

    @Test func removeForgetsConsentAndTheRunner() async {
        let defaults = scratchDefaults()
        let consent = DriverConsentStore(defaults: defaults)
        consent.grant(udid: udid, deviceID: phone().id)
        let (model, fake, _) = makeModel(defaults: defaults)
        #expect(model.phase == .ready)
        model.remove()
        #expect(model.phase == .removing)
        await settle(model)
        #expect(model.phase == .removed(warning: nil))
        #expect(fake.calls == ["remove"])
        #expect(!consent.allowsDriver(onDeviceWithUDID: udid))
        #expect(!consent.isSetUp(phone().id))
        model.startOver()
        #expect(model.phase == .editing)
        #expect(!model.confirmsUIAutomation)
    }

    @Test func removeWarnsWhenTheRunnerStaysOnTheDevice() async {
        let defaults = scratchDefaults()
        DriverConsentStore(defaults: defaults).grant(udid: udid, deviceID: phone().id)
        let fake = FakeDeviceControlService(udids: [phone().id: udid])
        fake.removeFailure = "Test iPhone is not connected."
        let (model, _, consent) = makeModel(defaults: defaults, service: fake)
        model.remove()
        await settle(model)
        guard case .removed(let warning) = model.phase else {
            Issue.record("Expected removed, got \(model.phase)")
            return
        }
        #expect(warning?.contains("TetherDriverUITests-Runner") == true)
        #expect(!consent.isSetUp(phone().id))
    }
}

struct DeviceControlPartsTests {
    @Test func consentIsKeptPerDevice() {
        let defaults = scratchDefaults()
        let consent = DriverConsentStore(defaults: defaults)
        #expect(!consent.allowsDriver(onDeviceWithUDID: udid))
        consent.grant(udid: udid, deviceID: DeviceID("core-0001"))
        consent.grant(udid: "00008000-0000000000000002", deviceID: DeviceID("core-0002"))
        #expect(consent.allowsDriver(onDeviceWithUDID: udid))
        #expect(consent.deviceIDs == [DeviceID("core-0001"), DeviceID("core-0002")])
        // Another store on the same preferences agrees: it is what the backend reads.
        #expect(DriverConsentStore(defaults: defaults).allowsDriver(onDeviceWithUDID: "00008000-0000000000000002"))
        consent.revoke(udid: nil, deviceID: DeviceID("core-0001"))
        #expect(!consent.allowsDriver(onDeviceWithUDID: udid))
        #expect(consent.deviceIDs == [DeviceID("core-0002")])
        consent.revoke(udid: "00008000-0000000000000002", deviceID: DeviceID("core-0002"))
        #expect(defaults.object(forKey: Preferences.controlledDevices) == nil)
        #expect(consent.setupHint.contains("Set Up Control…"))
    }

    @Test func signingChoiceIsKept() {
        let defaults = scratchDefaults()
        let consent = DriverConsentStore(defaults: defaults)
        #expect(consent.teamID == nil)
        consent.teamID = "AAAAA11111"
        consent.customBundlePrefix = " com.example.tools "
        let configuration = consent.configuration(projectURL: URL(filePath: "/tmp/Copy/Driver/TetherDriver.xcodeproj"))
        #expect(configuration.developmentTeam == "AAAAA11111")
        #expect(configuration.bundlePrefix == "com.example.tools")
        #expect(configuration.projectURL.path == "/tmp/Copy/Driver/TetherDriver.xcodeproj")
        consent.customBundlePrefix = ""
        #expect(defaults.object(forKey: Preferences.driverBundlePrefix) == nil)
        #expect(consent.configuration(projectURL: nil).bundlePrefix == "dev.tether.driver.aaaaa11111")
    }

    @Test func teamsFromXcodesPreferences() {
        let value: [String: Any] = [
            "account-1": [
                ["teamID": "BBBBB22222", "teamName": "Jamie Doe", "isFreeProvisioningTeam": true, "teamType": "Individual"],
                ["teamID": "AAAAA11111", "teamName": "Example Studio", "isFreeProvisioningTeam": false, "teamType": "Company/Organization"],
            ],
            // The same team on a second account is listed once.
            "account-2": [["teamID": "AAAAA11111", "teamName": "Example Studio"], ["teamName": "No ID"]],
        ]
        let teams = XcodeAccountTeams.teams(from: value)
        #expect(teams == [teamA, teamB])
        #expect(teams[1].title == "Jamie Doe (Personal Team)")
        #expect(teams[0].title == "Example Studio (AAAAA11111)")
        #expect(XcodeAccountTeams.teams(from: nil).isEmpty)
        #expect(XcodeAccountTeams.teams(from: "garbage").isEmpty)
    }

    @Test func checklist() {
        #expect(DeviceControlChecklist.make(device: phone(), isLocked: nil).unlocked == .unknown("Keep it unlocked and awake while Tether sets it up."))
        let developer = DeviceControlChecklist.make(device: phone(.unavailable, reason: "Developer Mode is off: turn it on in Settings › Privacy & Security › Developer Mode, then restart the device."), isLocked: nil)
        #expect(developer.developerMode.isNeeded)
        #expect(!developer.paired.isNeeded)
        let locked = DeviceControlChecklist.make(device: phone(.unavailable, reason: "Locked since it restarted: unlock it once with the passcode."), isLocked: nil)
        #expect(locked.unlocked.isNeeded)
        #expect(locked.blocksSetUp)
    }

    @Test func failureMessagesAreSplit() {
        let built = DeviceControlFailure.from(message: "Building the input driver failed. Xcode has no Apple Account for this team on this Mac.")
        #expect(built == DeviceControlFailure(summary: "Building the input driver failed.", advice: "Xcode has no Apple Account for this team on this Mac."))
        let raw = DeviceControlFailure.from(message: "Building the input driver failed: error: something odd\nerror: and more")
        #expect(raw.summary == "Building the input driver failed.")
        #expect(raw.details == "error: something odd\nerror: and more")
        #expect(raw.advice != nil)
        #expect(DeviceControlFailure.from(message: "Timed out waiting for the input driver to start.").summary == "Timed out waiting for the input driver to start.")
    }

    @Test func controlState() {
        #expect(DeviceControlState.of(phone(), isSetUp: false) == .viewOnly)
        #expect(DeviceControlState.of(phone(), isSetUp: true) == .setUp)
        #expect(DeviceControlState.viewOnlyAdvice.contains("Set Up Control…"))
        let simulator = DeviceDescriptor(
            id: "SIM", name: "iPhone", kind: .simulator, platform: .iOS, osVersion: "27.2", modelName: "iPhone", state: .booted, backendID: "simulator")
        #expect(DeviceControlState.of(simulator, isSetUp: false) == .notApplicable)
    }
}

struct DriverProjectCopyTests {
    private func folder() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appending(path: "DriverProjectCopyTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func makeSource(in root: URL) throws -> URL {
        let source = root.appending(path: "Bundle/DriverProject", directoryHint: .isDirectory)
        let project = source.appending(path: "Driver/TetherDriver.xcodeproj", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        try Data("// project".utf8).write(to: project.appending(path: "project.pbxproj"))
        let shared = source.appending(path: "Sources/TetherPhysical/Driver", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: shared, withIntermediateDirectories: true)
        try Data("// wire".utf8).write(to: shared.appending(path: "DriverWire.swift"))
        return source
    }

    @Test func copiesOnceAndRefreshesForANewVersion() throws {
        let root = try folder()
        defer { try? FileManager.default.removeItem(at: root) }
        let source = try makeSource(in: root)
        let destination = root.appending(path: "Support/DriverProject", directoryHint: .isDirectory)
        let copy = DriverProjectCopy(source: source, destination: destination, version: "1.0 (1)")
        #expect(!copy.isCurrent)

        let project = try copy.prepare()
        #expect(project.path(percentEncoded: false).hasSuffix("Support/DriverProject/Driver/TetherDriver.xcodeproj/"))
        #expect(FileManager.default.fileExists(atPath: project.appending(path: "project.pbxproj").path))
        #expect(FileManager.default.fileExists(atPath: destination.appending(path: "Sources/TetherPhysical/Driver/DriverWire.swift").path))
        #expect(copy.isCurrent)

        // xcodebuild leaves files next to the project; the same version keeps the copy as it is.
        let leftover = destination.appending(path: "Driver/build-marker")
        try Data().write(to: leftover)
        _ = try copy.prepare()
        #expect(FileManager.default.fileExists(atPath: leftover.path))

        // A new version of the app replaces it.
        let newer = DriverProjectCopy(source: source, destination: destination, version: "1.1 (2)")
        #expect(!newer.isCurrent)
        _ = try newer.prepare()
        #expect(!FileManager.default.fileExists(atPath: leftover.path))
        #expect(newer.isCurrent)
        // Nothing is left from staging.
        let siblings = try FileManager.default.contentsOfDirectory(atPath: destination.deletingLastPathComponent().path)
        #expect(siblings == ["DriverProject"])
    }

    @Test func fingerprintChangesWithTheSources() throws {
        let root = try folder()
        defer { try? FileManager.default.removeItem(at: root) }
        let source = try makeSource(in: root)
        let before = DriverProjectCopy.fingerprint(of: source)
        try Data("// project, changed".utf8).write(to: source.appending(path: "Driver/TetherDriver.xcodeproj/project.pbxproj"))
        #expect(DriverProjectCopy.fingerprint(of: source) != before)
    }

    @Test func aBundleWithoutTheProjectHasNoCopy() {
        // The test bundle carries no driver project.
        #expect(DriverProjectCopy.live(bundle: Bundle(for: BundleMarker.self)) == nil)
    }
}

private final class BundleMarker {}

/// Renders the Set Up Control sheet in its main states, light and dark, for review. The images
/// are written only when `TETHER_SNAPSHOT_DIR` names a folder (from `xcodebuild`, set
/// `TEST_RUNNER_TETHER_SNAPSHOT_DIR`); otherwise the test only checks that they render.
@MainActor
struct DeviceControlSnapshotTests {
    private static let folder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"].map {
        URL(filePath: $0, directoryHint: .isDirectory)
    }

    @Test func sheetRendersInItsStates() async throws {
        // Nothing set up yet, Xcode's last team chosen.
        let (editing, _, _) = makeModel(lastSelected: teamA.id)
        await editing.load()
        // Ready to go: the switch confirmed.
        let (confirmed, _, _) = makeModel(lastSelected: teamA.id)
        await confirmed.load()
        confirmed.confirmsUIAutomation = true
        // No team in Xcode.
        let (noTeam, _, _) = makeModel(teams: [])
        await noTeam.load()
        // Building.
        let slow = FakeDeviceControlService(udids: [phone().id: udid])
        slow.delay = .seconds(30)
        let (working, _, _) = makeModel(lastSelected: teamA.id, service: slow)
        await working.load()
        working.confirmsUIAutomation = true
        working.setUp()
        // Failed with advice.
        let failing = FakeDeviceControlService(udids: [phone().id: udid])
        failing.failures = ["The input driver could not start. iOS did not allow UI automation. On the device, turn on Settings › Developer › Enable UI Automation, keep the device unlocked, and start again. Without that switch, iOS asks for the passcode each time and gives up after a minute."]
        let (failed, _, _) = makeModel(lastSelected: teamA.id, service: failing)
        await failed.load()
        failed.confirmsUIAutomation = true
        failed.setUp()
        await settle(failed)
        // Ready, then removed.
        let defaults = scratchDefaults()
        DriverConsentStore(defaults: defaults).grant(udid: udid, deviceID: phone().id)
        let (ready, _, _) = makeModel(defaults: defaults)
        let removedDefaults = scratchDefaults()
        DriverConsentStore(defaults: removedDefaults).grant(udid: udid, deviceID: phone().id)
        let (removed, _, _) = makeModel(defaults: removedDefaults)
        removed.remove()
        await settle(removed)

        let states: [(String, DeviceControlSetupModel)] = [
            ("editing", editing), ("confirmed", confirmed), ("no-team", noTeam),
            ("building", working), ("failed", failed), ("ready", ready), ("removed", removed),
        ]
        for (name, model) in states {
            for scheme in [ColorScheme.light, .dark] {
                try renderInWindow(
                    DeviceControlSheet(setup: model).background(Color(nsColor: .windowBackgroundColor)),
                    scheme: scheme, width: 500,
                    name: "device-control-\(name)-\(scheme == .dark ? "dark" : "light")"
                )
            }
        }
        working.cancel()
    }

    /// A form is drawn by AppKit, which `ImageRenderer` leaves out: render a hosting view's layer
    /// instead, in a window that is never ordered in.
    private func renderInWindow(_ view: some View, scheme: ColorScheme, width: CGFloat, name: String) throws {
        let themes = ThemeStore(storage: InMemoryThemeStorage())
        let hosting = NSHostingView(rootView: view
            .tetherTheme(themes, tintsControls: false)
            .environment(\.colorScheme, scheme)
            .frame(width: width))
        // As tall as the sheet would be.
        let size = CGSize(width: width, height: ceil(hosting.fittingSize.height))
        hosting.frame = CGRect(origin: .zero, size: size)
        hosting.wantsLayer = true
        let appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        let window = NSWindow(contentRect: hosting.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = appearance
        window.contentView = hosting
        defer { window.contentView = nil }
        hosting.layoutSubtreeIfNeeded()
        RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.3))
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
