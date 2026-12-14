import Foundation
import Observation
import TetherCore
import TetherPhysical

/// What Tether can read about a device before setting up control, as a checklist.
struct DeviceControlChecklist: Equatable, Sendable {
    enum Mark: Equatable, Sendable {
        case done
        /// Not done; the text says what to do.
        case needed(String)
        /// Tether cannot tell; the text says what it should be.
        case unknown(String)

        var isNeeded: Bool { if case .needed = self { true } else { false } }
    }

    var paired: Mark
    var developerMode: Mark
    var unlocked: Mark

    /// From the device as listed and its lock state (`isLocked` nil: unknown).
    static func make(device: DeviceDescriptor, isLocked: Bool?) -> DeviceControlChecklist {
        let reason = device.unavailabilityReason?.lowercased() ?? ""
        let booted = device.state == .booted
        let paired: Mark =
            reason.contains("paired") || reason.contains("trust")
            ? .needed("Connect it with a cable, unlock it and tap Trust.")
            : booted ? .done : .unknown("Connect it with a cable or put it on this Mac’s Wi-Fi network.")
        let developerMode: Mark =
            reason.contains("developer mode")
            ? .needed("Settings › Privacy & Security › Developer Mode, then restart the device.")
            : booted ? .done : .unknown("Settings › Privacy & Security › Developer Mode.")
        let unlocked: Mark
        if reason.contains("locked") {
            unlocked = .needed("Unlock it with its passcode.")
        } else if let isLocked {
            unlocked = isLocked ? .needed("Unlock it and keep it awake while Tether sets it up.") : .done
        } else {
            unlocked = .unknown("Keep it unlocked and awake while Tether sets it up.")
        }
        return DeviceControlChecklist(paired: paired, developerMode: developerMode, unlocked: unlocked)
    }

    /// Something Tether knows is not ready.
    var blocksSetUp: Bool {
        paired.isNeeded || developerMode.isNeeded || unlocked.isNeeded
    }
}

/// Why setting up stopped, split for the sheet: what failed, what to do, and xcodebuild's lines.
struct DeviceControlFailure: Equatable, Sendable {
    var summary: String
    var advice: String?
    var details: String?

    /// Splits a `DriverManager` message: "Building the input driver failed. <advice>" or
    /// "… could not start. <advice>", or "… failed: <xcodebuild's lines>".
    static func from(message: String) -> DeviceControlFailure {
        let text = message.trimmingCharacters(in: .whitespacesAndNewlines)
        for marker in ["failed. ", "could not start. "] {
            if let range = text.range(of: marker) {
                let summary = String(text[..<range.upperBound]).trimmingCharacters(in: .whitespaces)
                let advice = String(text[range.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
                return DeviceControlFailure(summary: summary, advice: advice.isEmpty ? nil : advice)
            }
        }
        if let range = text.range(of: ": "), text[..<range.lowerBound].count < 80, !text[..<range.lowerBound].contains(".") {
            let details = String(text[range.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
            return DeviceControlFailure(
                summary: String(text[..<range.lowerBound]) + ".",
                advice: "Check that the device is unlocked and connected, then try again.",
                details: details.isEmpty ? nil : details
            )
        }
        return DeviceControlFailure(summary: text, advice: nil)
    }
}

/// Set Up Control… for one real iPhone or iPad: the checklist, the signing team, building and
/// starting the runner, and Remove Control.
///
/// A device that offers live input over its own HID service needs only the person's consent:
/// the team, Xcode and Enable UI Automation then belong to an optional step, the test runner,
/// which reads the screen's elements and the foreground app and types any text. With a team,
/// the runner builds and installs in the background once control is set up; the step can also
/// be taken later, from the same sheet. A device without the service needs all of it, as the
/// runner is then its only way to take input.
@MainActor
@Observable
final class DeviceControlSetupModel: Identifiable {
    enum Phase: Equatable {
        /// The checklist and signing, before Set Up (or to change them after a removal).
        case editing
        case working(DeviceControlStage)
        case failed(DeviceControlFailure)
        /// Control is set up (now, or before the sheet opened).
        case ready
        case removing
        /// Control was removed; `warning` when the runner could not be taken off the device.
        case removed(warning: String?)
    }

    let id = UUID()
    private(set) var device: DeviceDescriptor
    private(set) var phase: Phase
    private(set) var listing: SigningTeamListing?
    private(set) var checklist: DeviceControlChecklist
    /// The person confirmed Settings › Developer › Enable UI Automation is on: Tether cannot read it.
    var confirmsUIAutomation = false
    /// The device offers live input, so the test runner is optional. Read by `load()`.
    private(set) var offersLiveInput = false
    /// Where the test runner is, on a device controlled live; nil when unknown (no session open,
    /// or no live input). Followed while control is set up.
    private(set) var runner: DeviceControlRunnerState?
    /// Adding the runner to a device already controlled live is under way.
    private(set) var isAddingRunner = false
    /// Why adding the runner later did not start.
    private(set) var runnerFailure: String?
    /// A team was stored before the sheet opened: the runner is then installed, not optional,
    /// as the team applies to every device.
    let hasStoredTeam: Bool
    /// The chosen team's ID, from the list or typed.
    var teamID: String = ""
    /// The person picked "Other…" to type a team ID.
    var typesTeamID = false
    /// The prefix the person typed; empty for the one derived from the team.
    var customBundlePrefix: String = ""

    @ObservationIgnored private let service: any DeviceControlService
    @ObservationIgnored private let teams: any SigningTeamSource
    @ObservationIgnored private let consent: DriverConsentStore
    @ObservationIgnored private var work: Task<Void, Never>?
    @ObservationIgnored private var following: Task<Void, Never>?
    @ObservationIgnored private var udid: String?
    /// Called after consent was granted or removed, so the app can update what it shows.
    @ObservationIgnored var consentChanged: () -> Void = {}

    init(device: DeviceDescriptor, service: any DeviceControlService, teams: any SigningTeamSource, consent: DriverConsentStore) {
        self.device = device
        self.service = service
        self.teams = teams
        self.consent = consent
        phase = consent.isSetUp(device.id) ? .ready : .editing
        checklist = .make(device: device, isLocked: nil)
        teamID = consent.teamID ?? ""
        hasStoredTeam = consent.teamID != nil
        customBundlePrefix = consent.customBundlePrefix ?? ""
    }

    isolated deinit {
        work?.cancel()
        following?.cancel()
    }

    // MARK: Loading

    /// Reads the teams, the lock state and the UDID. Called when the sheet appears.
    func load() async {
        offersLiveInput = await service.offersLiveInput(device)
        let loaded = await teams.listing()
        listing = loaded
        checklist = .make(device: device, isLocked: await service.isLocked(device))
        udid = await service.hardwareUDID(of: device)
        if phase == .ready { followRunner() }
        if teamID.isEmpty, offersLiveInput {
            // The runner is optional: no team until the person picks one.
        } else if teamID.isEmpty {
            // Xcode's last choice when it is one of the teams, else the only team.
            if let last = loaded.lastSelectedTeamID, loaded.teams.contains(where: { $0.id == last }) {
                teamID = last
            } else if loaded.teams.count == 1 {
                teamID = loaded.teams[0].id
            }
        } else if !loaded.teams.contains(where: { $0.id == teamID }) {
            typesTeamID = true
        }
    }

    /// The device changed in the list (connected, unlocked…).
    func update(_ device: DeviceDescriptor) {
        guard device.id == self.device.id, device != self.device else { return }
        self.device = device
        let locked: Bool? = checklist.unlocked == .done ? false : nil
        checklist = .make(device: device, isLocked: locked)
    }

    /// Reads the lock state again, for the checklist's Check Again.
    func refreshLockState() async {
        checklist = .make(device: device, isLocked: await service.isLocked(device))
    }

    // MARK: Signing

    var trimmedTeamID: String { teamID.trimmingCharacters(in: .whitespacesAndNewlines) }

    var selectedTeam: SigningTeam? {
        listing?.teams.first { $0.id == trimmedTeamID }
    }

    /// The prefix Tether will use: the typed one, else one derived from the team.
    var bundlePrefix: String {
        let typed = customBundlePrefix.trimmingCharacters(in: .whitespacesAndNewlines)
        if !typed.isEmpty { return typed }
        return trimmedTeamID.isEmpty ? DriverConfiguration.projectBundlePrefix : DriverConfiguration.defaultBundlePrefix(forTeam: trimmedTeamID)
    }

    var runnerBundleID: String {
        DriverConfiguration(projectURL: URL(filePath: "/"), derivedDataURL: URL(filePath: "/"), bundlePrefix: bundlePrefix).runnerBundleID
    }

    /// Whether set-up includes the test runner: always without live input, else when a team
    /// is chosen.
    var includesRunner: Bool {
        !offersLiveInput || !trimmedTeamID.isEmpty
    }

    /// Why Set Up is unavailable, first problem first; nil when it can start.
    var blocker: String? {
        guard listing != nil else { return "Looking for Xcode and your teams…" }
        if !offersLiveInput, let problem = xcodeProblem { return problem }
        if device.kind != .physical { return "Only real iPhones and iPads need setting up." }
        if device.state != .booted { return "\(device.name) is not available. \(UnavailabilityAdvice.advice(for: device))" }
        if includesRunner, let problem = runnerBlocker { return problem }
        if checklist.blocksSetUp { return "Finish the steps on the device first." }
        return nil
    }

    private var xcodeProblem: String? {
        guard let listing, !listing.isXcodeInstalled else { return nil }
        return offersLiveInput
            ? "Xcode is not installed. Tether builds the test runner with Xcode: install it and open it once, or choose no team."
            : "Xcode is not installed. Tether builds the test runner with Xcode: install it, open it once, and try again."
    }

    /// Why the test runner cannot be built and installed with the choices as they are; nil when
    /// it can. For a device controlled live, the optional step alone.
    var runnerBlocker: String? {
        guard let listing else { return "Looking for Xcode and your teams…" }
        if let problem = xcodeProblem { return problem }
        if trimmedTeamID.isEmpty {
            return listing.teams.isEmpty
                ? "Add your Apple Account in Xcode › Settings › Accounts, or type your team ID."
                : "Choose the team to sign the test runner with."
        }
        if !Self.isTeamID(trimmedTeamID) { return "A team ID is 10 letters and digits, as shown in Xcode › Settings › Accounts." }
        if !DriverConfiguration.isValidBundlePrefix(bundlePrefix) {
            return "The bundle ID prefix may use only letters, digits, hyphens and dots, like com.example."
        }
        if !confirmsUIAutomation { return "Turn on Enable UI Automation on the device, then turn it on here too." }
        return nil
    }

    var canSetUp: Bool {
        guard blocker == nil else { return false }
        switch phase {
        case .editing, .failed, .removed: return true
        case .working, .ready, .removing: return false
        }
    }

    static func isTeamID(_ text: String) -> Bool {
        text.count == 10 && text.allSatisfy { $0.isASCII && ($0.isUppercase || $0.isNumber) }
    }

    // MARK: Setting up

    /// Saves the team and prefix, records consent for the device, then connects to the device's
    /// input service, or, when that cannot be opened, builds, installs, starts and checks the
    /// runner. A failure takes the consent back.
    func setUp() {
        guard canSetUp, work == nil else { return }
        if includesRunner { saveSigning() }
        phase = .working(.connecting)
        let device = device
        work = Task { [weak self] in
            await self?.run(device)
        }
    }

    private func run(_ device: DeviceDescriptor) async {
        defer { work = nil }
        if udid == nil { udid = await service.hardwareUDID(of: device) }
        guard let udid else {
            phase = .failed(DeviceControlFailure(summary: "Tether can’t find \(device.name).", advice: "Connect it and unlock it, then try again."))
            return
        }
        consent.grant(udid: udid, deviceID: device.id)
        consentChanged()
        do {
            try await service.setUp(device) { [weak self] stage in
                guard let self, case .working = self.phase else { return }
                self.phase = .working(stage)
            }
            try Task.checkCancellation()
            phase = .ready
            followRunner()
        } catch {
            consent.revoke(udid: udid, deviceID: device.id)
            consentChanged()
            await service.reset(device)
            if Task.isCancelled || error is CancellationError {
                phase = .editing
            } else {
                phase = .failed(.from(message: error.localizedDescription))
            }
        }
    }

    /// Keeps the team and the prefix the person chose for the runner.
    private func saveSigning() {
        consent.teamID = trimmedTeamID
        let typed = customBundlePrefix.trimmingCharacters(in: .whitespacesAndNewlines)
        consent.customBundlePrefix = typed.isEmpty || typed == DriverConfiguration.defaultBundlePrefix(forTeam: trimmedTeamID) ? nil : typed
    }

    // MARK: The test runner, on a device controlled live

    /// Whether the sheet offers adding the runner now: control is set up live, without one.
    var offersAddingRunner: Bool {
        phase == .ready && offersLiveInput && runner == .notSetUp && !isAddingRunner
    }

    /// The optional step, taken after control was set up without a team: saves the team, then
    /// opens the device's session again with it, which builds and installs the runner in the
    /// background while live input carries on. Control stays set up whatever happens.
    func addRunner() {
        guard offersAddingRunner, runnerBlocker == nil, work == nil else { return }
        saveSigning()
        isAddingRunner = true
        runnerFailure = nil
        let device = device
        work = Task { [weak self] in
            guard let self else { return }
            defer {
                self.work = nil
                self.isAddingRunner = false
            }
            do {
                try await self.service.setUp(device) { _ in }
                self.runner = await self.service.runnerState(device)
            } catch {
                self.runnerFailure = error.localizedDescription
            }
            self.followRunner()
        }
    }

    /// Reads where the runner is every second while control is set up and the sheet is open.
    private func followRunner() {
        guard offersLiveInput, following == nil else { return }
        let device = device
        following = Task { [weak self] in
            // The model is held only while it reads, so closing the sheet ends the loop.
            while !Task.isCancelled, await self?.readRunner(device) == true {
                try? await Task.sleep(for: .seconds(1))
            }
            self?.following = nil
        }
    }

    /// Reads the runner's state once; false once control is no longer set up.
    private func readRunner(_ device: DeviceDescriptor) async -> Bool {
        guard phase == .ready else { return false }
        let state = await service.runnerState(device)
        if !isAddingRunner, state != runner { runner = state }
        return phase == .ready
    }

    /// Stops setting up; the device stays view only.
    func cancel() {
        work?.cancel()
    }

    var isWorking: Bool {
        switch phase {
        case .working, .removing: true
        default: false
        }
    }

    // MARK: Removing

    /// Forgets the consent, stops the runner and removes it from the device.
    func remove() {
        guard phase == .ready, work == nil else { return }
        phase = .removing
        let device = device
        work = Task { [weak self] in
            guard let self else { return }
            defer { self.work = nil }
            self.consent.revoke(udid: self.udid, deviceID: device.id)
            self.consentChanged()
            do {
                try await self.service.remove(device)
                self.phase = .removed(warning: nil)
            } catch {
                self.phase = .removed(
                    warning: "Tether won’t use \(device.name) any more, but couldn’t remove the test runner from it: \(error.localizedDescription) You can delete it on the device: it’s the app named TetherDriverUITests-Runner."
                )
            }
        }
    }

    /// Back to the form, to set control up again after removing it.
    func startOver() {
        guard case .removed = phase else { return }
        confirmsUIAutomation = false
        runner = nil
        runnerFailure = nil
        phase = .editing
    }
}
