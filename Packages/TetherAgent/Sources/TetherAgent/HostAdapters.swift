import Foundation
import Synchronization
import TetherCore
internal import TetherCoreFFI

/// The app's `DeviceRegistry` as the core's only device backend.
final class RegistryDeviceHost: FfiDeviceHost {
    private let registry: DeviceRegistry
    /// Runs before an agent's input reaches a device's screen.
    private let gate: (any ScreenGate)?
    private let jevScope: @Sendable () -> JevScope
    private let jevAPIKey: @Sendable () async throws -> String?
    private let inputObserver: AgentInputObserver?
    private let holds: (any AgentDeviceHolds)?
    /// Whether something other than a device session uses the device, such as a recording.
    private let isBusy: @Sendable (DeviceID) async -> Bool
    /// The adapter of each device's current session, so the core and the app drive one session.
    private let sessions = Mutex<[String: SessionAdapter]>([:])
    /// The simulators agents made as temporary, so a Tether that crashed deletes them at its next
    /// launch.
    private let temporary: TemporarySimulatorRecord
    /// How each simulator an agent shut down was running, so a restart starts it the same way.
    private let stoppedAs = Mutex<[String: BootOptions]>([:])

    init(
        registry: DeviceRegistry, gate: (any ScreenGate)? = nil,
        temporary: TemporarySimulatorRecord = .standard,
        jevScope: @escaping @Sendable () -> JevScope = { .off },
        jevAPIKey: @escaping @Sendable () async throws -> String? = { nil }, inputObserver: AgentInputObserver? = nil,
        holds: (any AgentDeviceHolds)? = nil, isBusy: @escaping @Sendable (DeviceID) async -> Bool = { _ in false }
    ) {
        self.registry = registry
        self.isBusy = isBusy
        self.gate = gate
        self.jevScope = jevScope
        self.jevAPIKey = jevAPIKey
        self.temporary = temporary
        self.inputObserver = inputObserver
        self.holds = holds
    }

    func capacity() async -> FfiMacCapacity? {
        await FfiMacCapacity(holds?.capacity() ?? registry.capacity.report())
    }

    func runningDevices() async -> [FfiRunningDevice] {
        let devices = await registry.refresh()
        let started = await registry.devicesStartedHere()
        var running: [FfiRunningDevice] = []
        for device in devices where device.isBooted && device.kind != .physical {
            var use = await holds?.use(of: device.id.rawValue)
            if use == nil, await isBusy(device.id) { use = Self.busy }
            let system = device.platform == .android ? "Android" : device.platform.rawValue
            running.append(FfiRunningDevice(
                id: device.id.rawValue, name: device.name, os: "\(system) \(device.osVersion)",
                registration: started.first { $0.device.id == device.id }?.token.uuidString,
                usedBy: use?.text, useId: use?.id
            ))
        }
        return running
    }

    /// The use of a device outside any session. One recording cannot be told from the next.
    private static let busy = DeviceUse("being recorded or shown in a browser", id: "busy")

    /// Whether a recording or a browser on the device ends with the use that was listed: when it
    /// was that use, or belongs to the session that was, which still goes on.
    private func endsBusy(_ useID: String?, on deviceID: String) async -> Bool {
        guard let useID else { return false }
        if useID == Self.busy.id { return true }
        return await holds?.use(of: deviceID)?.id == useID
    }

    /// Everything the list said is checked again here: the device must still be the same start of
    /// it, and nobody may use it but the one whose use was listed as `useId`.
    func shutdownStarted(deviceId: String, registration: String, useId: String?) async throws {
        let id = DeviceID(deviceId)
        let mayBeBusy = await endsBusy(useId, on: deviceId)
        try await stopping(for: .shutdownAll) {
            do {
                guard let token = UUID(uuidString: registration) else { throw DeviceKept.changed }
                let stop: @Sendable () async throws -> Void = { [registry, isBusy] in
                    if !mayBeBusy, await isBusy(id) { throw useId == nil ? DeviceKept.inUse : .takenOver }
                    try await registry.shutdownStartedHere(id, requiring: token)
                }
                if let holds {
                    try await holds.closing(deviceId, ending: useId, stop: stop)
                } else {
                    try await stop()
                }
            } catch let kept as DeviceKept {
                // The end of a session that started the device shuts it down, which is all we want.
                if kept == .changed, await registry.refresh().first(where: { $0.id == id })?.state == .shutdown { return }
                let sentence = kept == .changed ? "it stopped or started again after it was listed." : kept.sentence
                throw DeviceError.operationFailed(sentence)
            }
        }
    }

    func diskShortage() async -> String? {
        registry.disk?.shortage()
    }

    func devices(refresh: Bool) async throws -> [FfiDevice] {
        let devices = refresh ? await registry.refresh() : await registry.devices()
        return devices.map(FfiDevice.init)
    }

    func boot(deviceId: String, reviewRegistration: String? = nil) async throws {
        try await bridging {
            try await registry.boot(DeviceID(deviceId), reviewRegistration: reviewRegistration, allowRunning: true)
        }
    }

    func servicesMatch(deviceId: String, profile: String, running: Bool) async throws -> Bool {
        try await bridging {
            let tier = try JSONDecoder().decode(SimulatorServiceTier.self, from: Data(profile.utf8))
            return try await registry.serviceTierMatches(tier, on: DeviceID(deviceId), running: running)
        }
    }

    func bootWithServices(deviceId: String, profile: String) async throws {
        try await bridging {
            let tier = try JSONDecoder().decode(SimulatorServiceTier.self, from: Data(profile.utf8))
            let id = DeviceID(deviceId)
            _ = try await registry.serviceTierMatches(tier, on: id, running: false)
            try await registry.boot(id, options: BootOptions(serviceTier: tier))
        }
    }

    func coldBoot(deviceId: String, reviewRegistration: String? = nil) async throws {
        // A restart keeps the service tier the emulator ran with, while this Mac still accepts it.
        let before = stoppedAs.withLock { $0.removeValue(forKey: deviceId) }
        try await bridging {
            let id = DeviceID(deviceId)
            var options = before ?? BootOptions()
            if (try? await registry.checkStart(id, options: options)) == nil { options = BootOptions() }
            options.coldBoot = true
            try await registry.boot(id, options: options, reviewRegistration: reviewRegistration)
        }
    }

    func shutdown(deviceId: String, reviewRegistration: String? = nil) async throws {
        let id = DeviceID(deviceId)
        if let device = await registry.devices().first(where: { $0.id == id }), device.kind != .physical, device.isBooted {
            let options: BootOptions? = if device.kind == .simulator {
                BootOptions(serviceTier: device.serviceTier, slimChoice: device.serviceTier == nil ? device.isSlim : nil)
            } else {
                device.serviceTier.map { BootOptions(serviceTier: $0) }
            }
            stoppedAs.withLock { $0[deviceId] = options }
        }
        try await stopping { try await registry.shutdown(id, reviewRegistration: reviewRegistration) }
    }

    /// `remember` keeps `slim` as the person's choice for this simulator (`SimulatorSlimChoices`),
    /// as the Mac app's Restart as Slim does; an agent's restart never sets it.
    func bootAs(deviceId: String, slim: Bool?, remember: Bool, reviewRegistration: String? = nil) async throws {
        let before = stoppedAs.withLock { $0.removeValue(forKey: deviceId) }
        try await bridging {
            let id = DeviceID(deviceId)
            var options = slim.map { BootOptions(slimChoice: $0, remembersSlimChoice: remember) } ?? before ?? BootOptions()
            // It ran with a tier this Mac no longer accepts: it starts as this Mac starts one.
            if slim == nil, (try? await registry.checkStart(id, options: options)) == nil { options = BootOptions() }
            try await registry.boot(id, options: options, reviewRegistration: reviewRegistration)
        }
    }

    func checkBootAs(deviceId: String, slim: Bool?) async throws {
        guard let slim else { return }
        try await bridging { try await registry.checkStart(DeviceID(deviceId), options: BootOptions(slimChoice: slim)) }
    }

    func simulatorRuntimes() async throws -> [FfiSimulatorRuntimeCache] {
        try await bridging { try await registry.simulatorRuntimes() }.map(FfiSimulatorRuntimeCache.init)
    }

    func buildSharedCache(runtimeId: String) async throws -> FfiSimulatorRuntimeCache {
        FfiSimulatorRuntimeCache(try await bridging { try await registry.buildSharedCache(runtimeID: runtimeId) })
    }

    private final class ReviewRegistration: FfiReviewRegistration {
        let check: @Sendable () -> Bool
        init(_ check: @escaping @Sendable () -> Bool) { self.check = check }
        func current() -> Bool { check() }
    }

    func deviceRegistration(deviceId: String) async -> String? {
        let rows = await registry.reviewDevices()
        return rows.first { $0.device.id.rawValue == deviceId && $0.current() }?.registration
    }

    func reviewRegistration(deviceId: String, registration: String) async -> FfiReviewCheck? {
        guard let check = await registry.reviewCheck(for: DeviceID(deviceId), registration: registration) else { return nil }
        return FfiReviewCheck(registration: ReviewRegistration(check))
    }

    func openSession(
        deviceId: String, expectedEmulatorGeneration: String? = nil, reviewRegistration: String? = nil
    ) async throws -> FfiOpenedSession {
        let session = try await bridging {
            try await registry.session(
                for: DeviceID(deviceId), expectedEmulatorGeneration: expectedEmulatorGeneration,
                reviewRegistration: reviewRegistration
            )
        }
        let opened = sessions.withLock { sessions -> SessionAdapter in
            if let existing = sessions[deviceId], existing.session === session { return existing }
            let adapter = SessionAdapter(
                session, gate: gate, jevScope: jevScope, jevAPIKey: jevAPIKey, inputObserver: inputObserver
            )
            sessions[deviceId] = adapter
            return adapter
        }
        return FfiOpenedSession(session: opened)
    }

    func createSimulator(name: String, model: String, osVersion: String?, temporary isTemporary: Bool) async throws -> FfiDevice {
        var device = try await bridging {
            try await registry.createSimulator(name: name, model: model, osVersion: osVersion)
        }
        if isTemporary {
            // Recorded before the core is told, so a crash from here on still leaves a record.
            temporary.add(device.id.rawValue)
            // The sidebar learns it is temporary from the next device list.
            device.isTemporary = true
            await registry.refresh()
        }
        return FfiDevice(device)
    }

    func renameDevice(deviceId: String, name: String) async throws {
        try await bridging { try await registry.renameDevice(DeviceID(deviceId), to: name) }
    }

    func cloneSimulator(deviceId: String, name: String) async throws -> FfiDevice {
        FfiDevice(try await bridging { try await registry.cloneSimulator(DeviceID(deviceId), name: name) })
    }

    func eraseSimulator(deviceId: String, reviewRegistration: String? = nil) async throws {
        try await stopping { try await registry.eraseSimulator(DeviceID(deviceId), reviewRegistration: reviewRegistration) }
        sessions.withLock { _ = $0.removeValue(forKey: deviceId) }
    }

    func deleteDevice(deviceId: String, reviewRegistration: String? = nil) async throws {
        try await stopping { try await registry.deleteDevice(DeviceID(deviceId), reviewRegistration: reviewRegistration) }
        temporary.remove(deviceId)
        sessions.withLock { _ = $0.removeValue(forKey: deviceId) }
    }

    func wipeDeviceData(deviceId: String, reviewRegistration: String? = nil) async throws {
        try await stopping { try await registry.wipeDeviceData(DeviceID(deviceId), reviewRegistration: reviewRegistration) }
        sessions.withLock { _ = $0.removeValue(forKey: deviceId) }
    }

    func emulatorConfiguration(deviceId: String) async throws -> FfiEmulatorConfiguration {
        FfiEmulatorConfiguration(try await bridging { try await registry.emulatorConfiguration(DeviceID(deviceId)) })
    }

    func configureEmulator(deviceId: String, configuration: FfiEmulatorConfiguration) async throws {
        try await bridging {
            try await registry.configureEmulator(DeviceID(deviceId), EmulatorConfiguration(configuration))
        }
    }

    func duplicateEmulator(deviceId: String, name: String) async throws -> FfiDevice {
        FfiDevice(try await bridging { try await registry.duplicateDevice(DeviceID(deviceId), name: name) })
    }

    func simulatorCatalog() async throws -> FfiSimulatorCatalog {
        let catalogs = await registry.catalogs()
        guard !catalogs.isEmpty else {
            throw FfiDeviceError.BackendUnavailable(reason: "This Mac has no simulators to create devices in.")
        }
        return FfiSimulatorCatalog(catalogs)
    }
}

/// An approval provider that can say nobody is there to ask, which is not a refusal. The server
/// then asks the terminal of the `tether` command that made the call, if it has one, and otherwise
/// fails the call saying nobody was there (never that the person declined). The standalone daemon
/// is one: without a terminal of its own it has nobody to ask.
public protocol AttendanceAwareApprovalProvider: ApprovalProvider {
    /// The decision, or nil when nobody is there to ask and nothing decided ahead of time
    /// (a launch option) answers the request.
    func decideIfAttended(_ request: ApprovalRequest) async -> ApprovalDecision?
}

/// A hand-off provider that can say nobody is there to take over. As with
/// ``AttendanceAwareApprovalProvider``, the server then tries the caller's terminal.
public protocol AttendanceAwareHandoffProvider: HandoffProvider {
    /// The outcome, or nil when nobody is there to take over.
    func requestUserIfAttended(_ request: HandoffRequest) async -> HandoffOutcome?
}

final class ApprovalAdapter: FfiApprovalHost {
    private let provider: any ApprovalProvider

    init(_ provider: any ApprovalProvider) {
        self.provider = provider
    }

    /// The core cancels this task when the agent goes away or nobody answers in time.
    func decide(request: FfiApprovalRequest) async -> FfiApprovalDecision {
        let request = ApprovalRequest(
            id: UUID(coreID: request.id), client: AgentClient(request.client), tool: request.tool,
            title: request.title, detail: request.detail, deviceID: request.deviceId.map { DeviceID($0) },
            erasesData: request.erasesData, askedEveryTime: request.askedEveryTime, actionKey: request.actionKey,
            canStopAsking: request.canStopAsking
        )
        let decision: ApprovalDecision
        if let attended = provider as? any AttendanceAwareApprovalProvider {
            guard let answer = await attended.decideIfAttended(request) else { return .nobodyToAsk }
            decision = answer
        } else {
            decision = await provider.decide(request)
        }
        return switch decision {
        case .allowOnce: .allowOnce
        case .allowForSession: .allowForSession
        case .allowAlways: .allowAlways
        case .deny: .deny
        case .allowedEarlier: .allowedEarlier
        case .allowedWithoutAsking: .allowedWithoutAsking
        }
    }
}

final class HandoffAdapter: FfiHandoffHost {
    private let provider: any HandoffProvider

    init(_ provider: any HandoffProvider) {
        self.provider = provider
    }

    func requestUser(request: FfiHandoffRequest) async -> FfiHandoffOutcome {
        let reason: HandoffRequest.Reason =
            switch request.reason {
            case .agentRequest: .agentRequest
            case .deviceLocked: .deviceLocked
            case .authentication: .authentication
            }
        let request = HandoffRequest(
            id: UUID(coreID: request.id), client: request.client.map(AgentClient.init),
            deviceID: request.deviceId.map { DeviceID($0) }, reason: reason, message: request.message,
            createdAt: request.createdAt
        )
        let outcome: HandoffOutcome
        if let attended = provider as? any AttendanceAwareHandoffProvider {
            guard let answer = await attended.requestUserIfAttended(request) else { return .nobodyThere }
            outcome = answer
        } else {
            outcome = await provider.requestUser(request)
        }
        return switch outcome {
        case .done: .done
        case .declined: .declined
        case .cancelled: .cancelled
        }
    }
}

/// Serves `unlock_device`. Who may use a passcode is decided in the core before it gets here.
final class UnlockAdapter: FfiUnlockHost {
    private let provider: any DeviceUnlockProvider

    init(_ provider: any DeviceUnlockProvider) { self.provider = provider }

    func unlockStatus(deviceId: String) async -> FfiUnlockStatus {
        let status = await provider.unlockStatus(of: DeviceID(deviceId), fresh: true)
        let saved: FfiSavedPasscode = switch status.saved {
        case .none: .none
        case .touchID: .touchId
        case .withoutTouchID: .withoutTouchId
        case .unavailable: .unavailable
        }
        return FfiUnlockStatus(
            canUnlock: status.canUnlock, locked: status.isLocked, saved: saved,
            touchIdAvailable: status.isTouchIDAvailable, allowedForAgents: status.isAllowedForAgents,
            asksForPasscode: status.asksForPasscode
        )
    }

    func useSavedPasscode(deviceId: String, client: FfiAgentClient, allowWithoutTouchId: Bool) async -> FfiUnlockOutcome {
        Self.outcome(await provider.useSavedPasscode(
            on: DeviceID(deviceId), for: client.name, allowingWithoutTouchID: { allowWithoutTouchId }
        ))
    }

    func enterPasscode(deviceId: String, passcode: String, remember: FfiRememberPasscode) async -> FfiUnlockOutcome {
        guard let passcode = Passcode(passcode) else { return .failed(message: "Enter the device’s passcode.") }
        let memory: PasscodeMemory = switch remember {
        case .no: .no
        case .touchId: .touchID
        case .withoutTouchId: .withoutTouchID
        }
        return Self.outcome(await provider.enterPasscode(passcode, on: DeviceID(deviceId), remembering: memory))
    }

    func forgetPasscode(deviceId: String) async -> FfiUnlockOutcome {
        do {
            try await provider.forgetPasscode(of: DeviceID(deviceId))
            return .done
        } catch {
            return .failed(message: (error as? DeviceUnlockError)?.message ?? "The saved passcode could not be removed.")
        }
    }

    private static func outcome(_ outcome: DeviceUnlockOutcome) -> FfiUnlockOutcome {
        switch outcome {
        case .unlocked: .done
        case .unlockedNotSaved: .doneNotSaved
        case .stillLocked: .stillLocked
        case .cancelled: .cancelled
        case .failed(let message): .failed(message: message)
        }
    }
}

final class RecordingAdapter: FfiRecordingHost {
    private let service: any RecordingService
    private let registry: DeviceRegistry

    init(_ service: any RecordingService, registry: DeviceRegistry) {
        self.service = service
        self.registry = registry
    }

    func startRecording(deviceId: String, path: String?, writeIndex: Bool) async throws -> FfiRecording {
        do {
            let session = try await registry.session(for: DeviceID(deviceId))
            let recording = try await service.startRecording(of: session, to: path.map { URL(filePath: $0) }, writeIndex: writeIndex)
            return FfiRecording(
                deviceId: recording.deviceID.rawValue, path: recording.url.filePath, startedAt: recording.startedAt
            )
        } catch {
            throw FfiHostError.Failed(message: error.localizedDescription)
        }
    }

    func stopRecording(deviceId: String) async throws -> FfiRecordingResult {
        do {
            let result = try await service.finishRecording(deviceID: DeviceID(deviceId))
            return FfiRecordingResult(path: result.url.filePath, indexPath: result.indexURL?.filePath)
        } catch {
            throw FfiHostError.Failed(message: error.localizedDescription)
        }
    }
    func recordingStatus(deviceId: String) async -> Bool {
        await service.activeRecordings().contains { $0.deviceID == DeviceID(deviceId) }
    }
}

/// Feeds the server's status and activity into the streams `AgentServer` hands out.
final class ObserverAdapter: FfiServerObserver {
    let statuses = Broadcaster<AgentServerStatus>(delivery: .latestOnly, replaysLatest: true, initial: .stopped)
    let activities = Broadcaster<AgentActivity>(delivery: .everyValue, replaysLatest: false)

    func statusChanged(status: FfiServerStatus) {
        statuses.send(AgentServerStatus(status))
    }

    func activity(activity: FfiActivity) {
        activities.send(AgentActivity(activity))
    }
}
