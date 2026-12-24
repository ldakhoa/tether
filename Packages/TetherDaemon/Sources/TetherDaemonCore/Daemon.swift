import CryptoKit
import Foundation
import Synchronization
import TetherAgent
import TetherAndroid
import TetherCore
import TetherCoreTesting
import TetherHost
import TetherHubLink
import TetherPhysical
import TetherRecording
import TetherRemoteHost
import TetherSimulator

public enum Daemon {
    public static func run(_ options: DaemonOptions) async throws {
        // The host credential is already parsed. Children such as Android
        // emulators may outlive this process and need no Fleet client tokens.
        if options.hub != nil {
            for key in [DaemonOptions.hubTokenVariable, "TETHER_HUB_API_TOKEN", "TETHER_HUB_RUN_TOKEN", "TETHER_AUTH_TOKEN"] {
                unsetenv(key)
            }
        }

        let output = DaemonOutput(json: options.json)
        let (stops, stop) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
        // Closing the terminal stops the daemon the same way, so no device is left on its capture
        // proxy. `nohup` leaves the hangup ignored, and then it stays ignored.
        let hangsUp = unsafeBitCast(signal(SIGHUP, SIG_IGN), to: Int.self) != unsafeBitCast(SIG_IGN, to: Int.self)
        let shutdown = DaemonShutdown()
        let signals = (hangsUp ? [SIGINT, SIGTERM, SIGHUP] : [SIGINT, SIGTERM]).map { number in
            signal(number, SIG_IGN)
            let source = DispatchSource.makeSignalSource(signal: number)
            source.setEventHandler {
                shutdown.request()
                stop.finish()
            }
            source.resume()
            return source
        }
        let supervisor = watchSupervisor {
            shutdown.request()
            stop.finish()
        }
        defer {
            signals.forEach { $0.cancel() }
            supervisor?.cancel()
            stop.finish()
        }

        let scratch = options.demo && options.stateDirectory == nil
        let state = options.stateDirectory ?? (scratch
            ? FileManager.default.temporaryDirectory.appending(path: "tether-daemon-\(UUID().uuidString)")
            : URL.applicationSupportDirectory.appending(path: "Tether/standalone"))
        try FileManager.default.createDirectory(at: state, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { if scratch { try? FileManager.default.removeItem(at: state) } }

        let dedicated = options.fleetSimulator != nil || options.fleetEmulator != nil
        let workerRoot = try FleetWorkerRoot(state, dedicated: dedicated)
        defer { withExtendedLifetime(workerRoot) {} }
        // Opened once, for every generation: exactly this version, which cannot be removed while
        // this process runs.
        let baseline = try fleetBaseline(options)
        defer { withExtendedLifetime(baseline) {} }
        if FleetWorkerRelease.answers(dedicated: dedicated, warm: options.fleetWorkerWarm, pool: options.fleetWorkerPool) {
            FleetWorkerRelease.install(output: output)
        }

        if options.hub != nil, dedicated { output.hub.takePast() }

        // Keep the signal handler installed across generations. Only a completed
        // retirement of a claimed worker can request another generation.
        let limit = options.fleetWorkerLimit ?? 1
        do {
            for index in 0..<limit {
                guard !shutdown.requested, !Task.isCancelled else { break }
                if let pool = options.fleetWorkerPool, try FleetWorkerPool.draining(at: pool) {
                    output.emit("worker_drained", "Fleet worker pool is draining. No new guest will start.")
                    break
                }
                if dedicated { try workerRoot.verify(simulator: options.fleetSimulator != nil) }
                if index > 0 {
                    output.emit("replenishing", "Creating fresh device \(index + 1) of \(limit).")
                }
                guard try await serve(
                    options, state: state, baseline: baseline, output: output, stops: stops, stop: stop, shutdown: shutdown
                ) else { break }
            }
        } catch {
            await ChildProcesses.shared.stopAll()
            throw error
        }
        // What was started for a real iPhone or iPad, its test runner for one, would outlive this
        // process. Last, because ending the sessions and captures above may still need a command.
        await ChildProcesses.shared.stopAll()
        output.emit("stopped", "Tether daemon stopped.")
    }

    /// Set by a command that starts the daemon and stays its parent, such as `tether hub serve
    /// --join`, to that command's process ID.
    static let supervisorVariable = "TETHER_SUPERVISOR_PID"

    /// Stops the daemon once its supervisor is gone. A supervisor that is killed cannot stop it, and
    /// a daemon left behind would keep the Mac awake and hold the socket a restarted one needs.
    private static func watchSupervisor(_ gone: @escaping @Sendable () -> Void) -> (any DispatchSourceProcess)? {
        guard let value = getenv(supervisorVariable).map({ String(cString: $0) }) else { return nil }
        // Nothing this process starts is watched by the same supervisor.
        unsetenv(supervisorVariable)
        guard let supervisor = pid_t(value), supervisor > 1 else { return nil }
        let source = DispatchSource.makeProcessSource(identifier: supervisor, eventMask: .exit)
        source.setEventHandler(handler: gone)
        source.resume()
        // It may have ended before the source existed, and its ID may belong to another process now.
        if getppid() != supervisor { gone() }
        return source
    }

    /// The baseline the worker's device comes from, which must be for the device it was given.
    static func fleetBaseline(_ options: DaemonOptions) throws -> FleetBaseline? {
        guard let pin = options.fleetBaselinePin, let pool = options.fleetWorkerPool,
              let device = options.fleetSimulator ?? options.fleetEmulator else { return nil }
        let baseline = try FleetBaseline(pool: pool, pin: pin)
        guard baseline.spec == device.template + "@" + device.runtime else {
            throw DaemonOptionError(message: "The baseline \(baseline.id) is for another device than the one given.")
        }
        return baseline
    }

    // A rejected preflight must not strand a crash marker. Provider and
    // admission checks still run after reservation as conditions may change.
    static func reserveWorker(
        pool: URL?, state: URL, simulator: Bool, warm: Bool = false,
        syncs: () -> Bool = { SimulatorPasteboardSync.isOn() },
        checkCapacity: (URL) throws -> Void = FleetWorkerCapacity.check
    ) throws -> FleetWorkerPool? {
        guard let pool else { return nil }
        if simulator && syncs() {
            throw DaemonOptionError(message: SimulatorPasteboardSync.turnOff + " before starting a dedicated simulator.")
        }
        try checkCapacity(state)
        let reservation = try FleetWorkerPool(pool, state: state, simulator: simulator, warm: warm)
        do {
            try reservation.verifyAdmission()
            return reservation
        } catch {
            // No provider has been started. Release only our own intact slot.
            try reservation.release()
            throw error
        }
    }

    /// Watches the devices agents work on, and those on which Tether's test runner starts, until
    /// cancelled.
    @MainActor
    private static func followPrompts(
        of server: TetherAgentServer, on registry: DeviceRegistry, physical: PhysicalDeviceBackend?, for list: DaemonHandoff
    ) async {
        let monitor = PersonPromptMonitor(
            requests: list, isLocked: PersonPromptMonitor.liveLock(registry: registry), source: PersonPromptMonitor.liveSource(registry: registry)
        )
        let updates = registry.deviceUpdates()
        let booted = Task {
            for await devices in updates { monitor.devicesChanged(booted: Set(devices.filter(\.isBooted).map(\.id))) }
        }
        let runners = Task {
            guard let physical else { return }
            for await devices in physical.startingRunners() { monitor.runnersStarting(on: devices) }
        }
        for await call in server.activity() { monitor.agentActivity(call) }
        booted.cancel()
        runners.cancel()
        monitor.runnersStarting(on: [])
        monitor.setEnabled(false)
    }

    private static func nextTerminalLine() async -> String? {
        await withCheckedContinuation { continuation in
            DispatchQueue.global().async { continuation.resume(returning: readLine()) }
        }
    }

    private static func serve(
        _ options: DaemonOptions, state: URL, baseline: FleetBaseline?, output: DaemonOutput, stops: AsyncStream<Void>,
        stop: AsyncStream<Void>.Continuation, shutdown: DaemonShutdown
    ) async throws -> Bool {
        let interactive = !options.detached && isatty(STDIN_FILENO) == 1
        let approvals = DaemonApprovals(
            policy: .init(allowAll: options.allowAll, allowed: options.allowed),
            interactive: interactive, output: output
        )
        // The few of Tether's settings that mean something without the app (`DaemonAppControl`).
        let settings = DaemonAppControl(file: state.appending(path: "Settings.json"))
        // One host at a time offers a state folder's lab phones: a second one stops here, naming
        // the first, before it lists any device.
        let labLock = options.labDevices ? try HubLink.LabPhones.lock(stateDirectory: state.path) : nil
        defer { withExtendedLifetime(labLock) {} }
        let lab = Self.labPhones(options, state: state)
        let physical = options.demo || options.androidOnly || !(options.realDevices || options.labDevices)
            ? nil : DaemonPhysicalDevices(state: state, options: options, interactive: interactive, labUDIDs: lab?.listIOS) { device, backend in
                output.emit("driver_started", "Control of a real device started.",
                            fields: ["device": device.rawValue, "backend": backend.rawValue])
            }
        // Providers check the catalog and private state before consuming a
        // slot. From the first mutation onward, only retirement can free it.
        var pending: FleetWorkerPool?
        var generation = ["worker_generation": UUID().uuidString]
        // A release request sent while this generation provisions still counts once it is offered.
        let releasesBefore = FleetWorkerRelease.requests
        func reserve() throws {
            try Task.checkCancellation()
            // A preparation is not a worker of the pool: it takes no numbered slot.
            guard let reservation = try reserveWorker(
                pool: options.fleetPrepare ? nil : options.fleetWorkerPool, state: state, simulator: options.fleetSimulator != nil, warm: options.fleetWorkerWarm
            ) else { return }
            pending = reservation
            generation["worker_generation"] = reservation.generation
            generation["pool_slot"] = String(reservation.number)
            output.emit("pool_reserved", "Reserved local worker capacity.", fields: generation)
        }
        var retired = false
        var provisioned = false
        defer {
            if !retired && (pending != nil || provisioned) {
                output.emit("cleanup_unconfirmed", "Worker retirement unconfirmed. Inspect private state and any pool slot.", fields: generation)
            }
        }
        let privateSet: FleetDeviceSet?
        let slot: (any FleetWorkerSlot)?
        let copied: @Sendable (FleetBaseline.Copy) -> Void = { copy in
            output.emit(
                "baseline_copied",
                copy.cloned ? "Copied the saved device." : "Copied every file of the saved device: this volume cannot clone files.",
                fields: ["copy_ms": String(copy.milliseconds), "cloned": copy.cloned ? "true" : "false"]
            )
        }
        let registry: DeviceRegistry
        let singleUse: (@Sendable () -> Void)?
        if let spec = options.fleetSimulator {
            guard !SimulatorPasteboardSync.isOn() else {
                throw DaemonOptionError(message: SimulatorPasteboardSync.turnOff + " before starting a dedicated simulator.")
            }
            let isolated = try FleetDeviceSet(state: state) { stage in
                if options.json {
                    output.emit("simulator_boot", "Dedicated simulator boot progress.", fields: ["stage": stage.rawValue])
                }
            }
            privateSet = isolated
            let source = SimulatorBackend(
                networkRouteDirectory: state.appending(path: "NetworkRouting"), dedicatedSet: isolated,
                bootStalled: { output.bootStalled($0, stage: $1.rawValue) },
                serviceRecovery: simulatorServiceRecovery(options, output: output)
            )
            guard try await source.devices().isEmpty else {
                throw DaemonOptionError(message: "Inspect leftover simulators in \(isolated.directory.path) before restarting.")
            }
            let seed = baseline.flatMap { baseline in
                baseline.source.map { saved in
                    FleetSimulatorSeed(
                        state: state, source: saved, copy: { try baseline.copy(to: $0, create: true) },
                        importing: { try await source.importSimulator($0, from: $1, name: $2) },
                        deleting: { try await source.deleteSimulator($0, from: $1) }, copied: copied
                    )
                }
            }
            let simulator = try await FleetSimulatorSlot.create(
                on: source, templateID: spec.template, runtimeID: spec.runtime, deviceSet: isolated, seed: seed,
                beforeProvisioning: reserve
            )
            try isolated.bindDevice(simulator.created.id.rawValue)
            slot = simulator
        } else if let spec = options.fleetEmulator {
            privateSet = nil
            var copying: (@Sendable (URL) throws -> FleetBaseline.Copy)?
            if let baseline, baseline.source != nil {
                copying = { folder in
                    let copy = try baseline.copy(to: folder, create: false)
                    copied(copy)
                    return copy
                }
            }
            do {
                slot = try await FleetEmulatorSlot.create(
                    in: state, template: spec.template, runtime: spec.runtime,
                    hardware: options.fleetEmulatorHardware ?? AndroidWorkerHardware(), copying: copying,
                    beforeProvisioning: reserve, bootStalled: { output.bootStalled($0) }
                )
            } catch let undone as FleetProvisioningUndone {
                try pending?.release()
                pending = nil
                throw undone.cause
            }
        } else {
            privateSet = nil
            slot = nil
        }
        let reservation = pending
        if let slot {
            provisioned = true
            registry = DeviceRegistry(backends: [slot])
            // Seal admission synchronously, then allow the hub link to flush
            // its release reply before disconnecting the single-use worker.
            singleUse = {
                Task {
                    try? await Task.sleep(for: .seconds(2))
                    stop.yield(())
                }
            }
            output.emit("provisioned", "Created \(slot.created.name) (\(slot.created.id)).",
                        fields: generation.merging(["device": slot.created.id.rawValue]) { old, _ in old })
        } else {
            registry = DeviceRegistry(backends: backends(for: options, state: state, settings: settings, physical: physical,
                                                         lab: lab, output: output),
                                      offer: options.offer, policy: options.servicePolicy,
                                      limits: options.limits, timeouts: options.timeouts)
            singleUse = nil
        }
        defer { withExtendedLifetime(privateSet) {} }
        if let physical { settings.attach(physical, registry: registry) }
        // Overlap the first listing with service setup, but keep the inventory and
        // temporary-device cleanup complete before accepting commands.
        await registry.start()
        async let inventory = registry.refresh()

        // Isolate credentials across standalone profiles without putting paths in Keychain labels.
        let profile = SHA256.hash(data: Data(state.standardizedFileURL.path.utf8)).prefix(12).map { String(format: "%02x", $0) }.joined()
        // Real devices only, and never for the members of a hub. A build whose signature changes with
        // every build saves no passcodes: macOS would ask for the login password to read them back.
        let unlocks = !options.demo && !options.androidOnly && options.hub == nil
        let passcodes = unlocks && SecurityCodeSignatureReader().runningSigningKind().isStable
            ? MirrorPasscode(standaloneProfile: profile) : nil
        let unlock: PasscodeUnlock? = unlocks ? PasscodeUnlock(registry: registry, store: passcodes) : nil
        let passcodeAccess = SavedPasscodeAccess(file: state.appending(path: "BrowserPasscodeAccess.json")) { options.browserSavedPasscodes }
        await passcodes?.setOnForgotten { passcodeAccess.revoke(device: $0) }
        let localUnlock = interactive && !options.sessionPair ? unlock.map { TerminalUnlock(provider: $0, output: output) } : nil
        // One person per device: what a device needs is no business of whoever holds another.
        let pageWatch = options.deviceSessions || options.hub != nil ? nil : RequestWatch()
        let handoff = DaemonHandoff(interactive: interactive, output: output, unlock: localUnlock?.run, watch: pageWatch) { id in
            await registry.devices().first { $0.id == id }?.name
        }
        await unlock?.setPrompts(PasscodePrompts(list: handoff, unlockers: DeviceAutomation.unlockers(registry: registry)))
        let temporary = TemporarySimulatorRecord(fileURL: state.appending(path: "TemporarySimulators.json"))
        let recency = DeviceRecency(
            file: state.appending(path: "RecentDevices.json"),
            simulatorDevices: options.demo || options.androidOnly ? nil : privateSet?.directory ?? options.deviceSet
                ?? URL.libraryDirectory.appending(path: "Developer/CoreSimulator/Devices")
        )
        // One person per device: always on a joined Mac, on another with --device-sessions. Such a
        // Mac also says no when it is full, by readings it shares with the hub link.
        let sharing: HostSessions?
        if options.deviceSessions {
            var admission = SessionAdmission(loadLimit: options.loadLimit, agentDevices: options.agentDevices)
            admission.startTimeout = options.timeouts.longest
            if let slot {
                admission.workerReady = {
                    do {
                        try FleetWorkerCapacity.check(at: state)
                        try slot.verifyForClaim(warm: options.fleetWorkerWarm)
                        try reservation?.verifyAdmission()
                        return true
                    } catch {
                        return false
                    }
                }
            }
            // Disposable workers have provider-specific fences and retire the whole guest.
            let shutdownStore = options.hub != nil && slot == nil ? try SessionShutdownStore(state: state) : nil
            sharing = await HostSessions(
                registry: registry, grace: options.sessionGrace, fleetAgentsOnly: options.fleetAgentsOnly, afterSingleUse: singleUse,
                admission: admission, shutdownStore: shutdownStore
            )
        } else {
            sharing = nil
        }
        let sessions = sharing?.sessions
        if let lab { await sessions?.setAgentMayHoldRealDevice(lab.mayHold) }

        let jevKeys = options.demo || options.hub != nil ? JevAPIKeyStore(temporary: MemorySecureStore())
            : JevAPIKeyStore(service: Tether.bundleIdentifier + ".standalone.jev." + profile)
        let browser = await DaemonBrowser(
            options: options, registry: registry, state: state, recency: recency,
            approvals: approvals, sessions: sessions, settings: settings, jevKeys: jevKeys,
            unlock: unlock.map { unlock in
                // A page opened from a session's own link has nobody at a terminal to ask.
                BrowserUnlock(registry: registry, person: options.sessionPair ? nil : handoff, unlock: unlock, access: passcodeAccess)
            },
            requests: pageWatch.map { watch in
                BrowserRequests(
                    HostPersonRequests(registry: registry, list: handoff, passcodes: KeypadPasscodes(
                        store: passcodes, unlockers: DeviceAutomation.unlockers(registry: registry)
                    )), access: passcodeAccess, watch: watch
                )
            },
            passcodeAccess: passcodeAccess
        )
        let reviewHost = DaemonReviewHost(interactive: interactive, output: output) {
            await browser.hasConnectedBrowser
        }
        let helper = options.agentHelper()
        let host = TetherHost(
            registry: registry, approvals: approvals, handoff: handoff,
            recordingOptions: {
                RecordingOptions(
                    container: settings.recordingFormat, directory: state.appending(path: "Recordings"),
                    writeIndex: IndexedRecordingService.writesIndex
                )
            },
            networkDirectory: state.appending(path: "Network"),
            onNetworkError: { output.emit("error", "Network capture is unavailable: \($0.localizedDescription)") },
            socketURL: options.socket, serverVersion: "standalone",
            helper: helper.helper, helperEnvironment: helper.environment
        ) { agent in
            agent.screenshotsFolder = state.appending(path: "Screenshots")
            agent.downloadsFolder = state.appending(path: "Downloads")
            agent.derivedDataFolder = state.appending(path: "Builds")
            agent.cachesFolder = state.appending(path: "Caches")
            agent.app = settings
            agent.browser = browser
            agent.deviceHolds = sharing
            agent.headless = true
            agent.unlock = unlock
            agent.jevScope = { options.demo || options.hub != nil ? .off : settings.jevScope }
            agent.jevAPIKey = { try await jevKeys.apiKey() }
            agent.temporarySimulators = temporary
            agent.buildHistoryStore = state.appending(path: "BuildHistory.json")
            agent.reviews = reviewHost
            agent.reviewsFolder = state.appending(path: "Reviews", directoryHint: .isDirectory)
            // `--run-goal`, or the paired browser's last choice; never in the demo.
            agent.runGoal = settings.runGoalAtStart(options)
            agent.runGoalConfig = state.appending(path: "run-goal.json")
        }
        let server = host.agentServer
        // A removed simulator or replaced AVD must not inherit the old screen's refs.
        await registry.observeLifecycle(server)

        let initialDevices = await inventory
        if options.json, options.deviceSet != nil {
            let count = initialDevices.filter { $0.kind == .simulator }.count
            output.emit("simulator_inventory", "Found \(count) available simulators.", fields: ["count": String(count)])
            if count == 0 {
                for (backend, availability) in await registry.availability() {
                    if case .unavailable(let reason, _) = availability {
                        output.emit("backend_unavailable", reason, fields: ["backend": backend])
                    }
                }
            }
        }
        if slot == nil, let (event, sentence) = offerNotice(
            options, offered: initialDevices, missing: await registry.missingOffers()
        ) {
            output.emit(event, sentence)
        }
        let avds = try await avdsToBoot(options.bootAVDs, in: registry)
        if slot == nil { await temporary.deleteLeftovers(using: registry) }
        // Noted whether or not a browser is listening, so what the CLI boots counts too.
        let updates = registry.deviceUpdates()
        let noting = Task {
            var toldAboutCamera = false
            for await devices in updates {
                await recency.note(devices)
                // Said once, when the first real device on USB shows up without camera access.
                if physical != nil, !toldAboutCamera, DaemonPhysicalDevices.hasDeviceOnUSB(devices),
                   let notice = DaemonPhysicalDevices.cameraNotice(ScreenCaptureSources.authorization, interactive: interactive) {
                    toldAboutCamera = true
                    output.emit("camera", notice)
                }
            }
        }
        defer { noting.cancel() }
        // Prompts only the person can answer, on the devices agents work on. A hub's Mac has nobody
        // to tell.
        let prompts = options.hub == nil ? Task { await followPrompts(of: server, on: registry, physical: physical?.backend, for: handoff) } : nil
        defer { prompts?.cancel() }
        await browser.attach(server, agents: host.activity)
        var access: DaemonBrowser.Access?
        var pairing: AgentBrowserPairing?
        var hubLink: HubLink?
        do {
            if options.fleetWorkerWarm || options.fleetPrepare, let slot {
                guard !shutdown.requested else { throw CancellationError() }
                let queued = ContinuousClock.now
                let bootStart = Mutex(queued)
                try await shutdown.prepare {
                    let permit = try await reservation?.acquireWarmBoot()
                    defer { try? permit?.close() }
                    bootStart.withLock { $0 = .now }
                    try await slot.warmUp()
                }
                let began = bootStart.withLock { $0 }
                let rows = await registry.refresh()
                guard rows.count == 1, rows.first?.id == slot.created.id, rows.first?.state == .booted else {
                    throw DaemonOptionError(message: "The private Fleet device is not ready.")
                }
                guard !shutdown.requested else { throw CancellationError() }
                let duration = began.duration(to: .now).components
                let ms = duration.seconds * 1000 + duration.attoseconds / 1_000_000_000_000_000
                var fields = generation
                let wait = queued.duration(to: began).components
                fields["wait_ms"] = String(wait.seconds * 1000 + wait.attoseconds / 1_000_000_000_000_000)
                fields["boot_ms"] = String(ms)
                fields["device"] = slot.created.id.rawValue
                output.emit("warmed", "Disposable device booted.", fields: fields)
                if options.fleetPrepare {
                    try await shutdown.prepare { _ = try await settle(slot, baseline: baseline, output: output) }
                }
            }
            if options.fleetSimulator != nil, SimulatorPasteboardSync.isOn() {
                throw DaemonOptionError(message: SimulatorPasteboardSync.turnOff + " before advertising a dedicated simulator.")
            }
            try reservation?.verifyAdmission()
            if options.pair {
                pairing = try await browser.startBrowserPairing(.init())
            } else if options.web {
                access = try await browser.start()
            }
            // Asked for and reachable nowhere: say so and stop rather than serve only this Mac.
            if options.tailscale, let problem = pairing?.tailnetProblem ?? access?.tailnetProblem {
                throw DaemonOptionError(message: "--tailscale: \(problem). Connect Tailscale, or run without --tailscale.")
            }
            if let hub = options.hub, let token = options.hubToken {
                guard let sharing else { throw DaemonOptionError(message: "Joining a Fleet hub requires device sessions.") }
                hubLink = try sharing.link(
                    server: try await browser.remoteServer(), hub: hub, token: token.value,
                    agents: options.fleetAgentAccess
                        ? .init(server: server, state: state, devicePorts: HostPorts()) : nil,
                    labPhones: options.labDevices
                        ? .init(stateDirectory: state.path, autoEnroll: options.autoEnroll) : nil,
                    statement: options.statement,
                    components: options.componentInstalls.map {
                        .init(installs: $0, acceptAndroidLicenses: options.acceptAndroidLicenses,
                              stateDirectory: state.path)
                    },
                    // The supervisor of a disposable worker is what an update restarts.
                    updates: options.makesItsDevice ? nil : options.hubUpdates ? .fromHub : .local,
                    previews: options.screenPreviews ? registry : nil,
                    baseline: options.fleetBaselinePin.flatMap { pin in
                        options.fleetWorkerPool.map { .init(pool: $0.path(percentEncoded: false), pin: pin) }
                    }
                )
            }
            // Hub tools call the agent server in process. Do not expose its local socket
            // or browser pairing tools on an automation-only host.
            if !options.fleetAgentsOnly { try await server.start() }
        } catch {
            await browser.stop()
            await server.stop()
            if let slot {
                try await slot.retire()
                try reservation?.release()
                retired = true
                output.emit("retired", "Deleted \(slot.created.name) (\(slot.created.id)).", fields: generation.merging(["device": slot.created.id.rawValue]) { kept, _ in kept })
                if error is CancellationError, shutdown.requested { return false }
            }
            throw error
        }
        if let slot, options.fleetPrepare {
            output.emit(
                "started", "\(slot.created.name) is ready to set up through \(options.socket.path).",
                fields: ["socket": options.socket.path, "device": slot.created.id.rawValue]
            )
        } else if slot != nil {
            output.emit("started", "Fleet automation only. This Mac will disconnect after one device lease.")
        } else if options.fleetAgentsOnly {
            output.emit("started", "Fleet automation only. Pairing and local MCP are disabled. Device data is retained.")
        } else {
            output.emit("started", "Tether daemon listening on \(options.socket.path)", fields: ["socket": options.socket.path])
        }
        if let pairing { DaemonBrowser.reportPairing(pairing, apiOnly: options.webAPIOnly, output: output) }
        if let access { DaemonBrowser.reportAccess(access, apiOnly: options.webAPIOnly, output: output) }
        if let hubLink { output.hub.attach(hubLink) }
        let hubReport = hubLink.map { DaemonHub.report($0, awake: options.stayAwake, realDevices: options.realDevices, output: output) }
        let hubAwake = hubLink.map {
            DaemonStayAwake.follow($0.statusUpdates(), hub: $0.hub, kind: options.stayAwake, output: output)
        }
        hubLink?.setAllowsAgents(options.fleetAgentAccess, extras: options.fleetHoldExtras)
        // Gives the hub's link a few seconds to send the events reported so far, then closes it
        // and waits for the tasks that follow it. Safe to call more than once.
        let stopHubLink = { @Sendable [hubLink, hubReport, hubAwake] () async in
            guard let hubLink else { return }
            await hubLink.flushEvents(within: DaemonHubEvents.flushWait)
            await hubLink.stop()
            await hubReport?.value
            await hubAwake?.value
        }
        if let idle = options.fleetWorkerIdle {
            await sessions?.expireUnusedWorker(after: idle)
            output.emit("waiting", "Unused worker will retire after \(Int(idle)) seconds.")
        }
        let retirementMonitor: Task<FleetWorkerCapacity.Retirement?, Never>?
        if options.fleetWorkerWarm || reservation != nil, let sessions, let slot {
            // Only a started device can stop on its own; an unstarted one has nothing running.
            let stopped: (@Sendable () async -> Bool)?
            if options.fleetWorkerWarm {
                stopped = { await slot.guestStopped() }
            } else {
                stopped = nil
            }
            retirementMonitor = FleetWorkerCapacity.monitorWorker(
                sessions, device: slot.created.id.rawValue, pool: reservation, releasesBefore: releasesBefore,
                stopped: stopped
            ) {
                try slot.verifyForClaim(warm: options.fleetWorkerWarm)
            }
        } else {
            retirementMonitor = nil
        }
        // Only a device this worker started for nobody yet, and only until someone takes it.
        let idleUse: Task<Void, Never>? = !options.fleetWorkerWarm ? nil : slot.flatMap { slot in
            sessions.map { sessions in
                Task { [generation] in
                    guard let percent = await FleetIdleUse.measure(
                        claimed: { await sessions.workerClaimed }, processes: { await slot.guestProcesses() }
                    ), !Task.isCancelled else { return }
                    var fields = generation.merging(["device": slot.created.id.rawValue, "cpu": String(percent)]) { _, new in new }
                    fields["tier"] = (try? await slot.devices())?.first.flatMap(FleetIdleUse.tier)
                    output.emit("idle_cpu", "The idle device uses \(percent)% of one core.", fields: fields)
                }
            }
        }
        // In the background, and over as soon as somebody holds the device: nobody waits for it.
        let settling: Task<Void, Never>? = options.fleetWorkerWarm ? slot.map { slot in
            Task { await settle(slot, baseline: baseline, output: output) { await sessions?.workerClaimed == true } }
        } : nil
        // `tether-fleet baseline save` asks for the device to be shut down and kept.
        let saving: Task<Void, Never>? = options.fleetPrepare ? Task {
            while !Task.isCancelled {
                if FleetWorkerRelease.requests > releasesBefore {
                    stop.yield(())
                    return
                }
                do { try await Task.sleep(for: .milliseconds(200)) } catch { return }
            }
        } : nil
        let pasteboardMonitor = options.fleetSimulator == nil ? nil : shutdown.monitorPasteboard(stop: stop)
        let claimNotice = slot == nil ? nil : sessions.map {
            FleetWorkerRelease.announceClaim($0, output: output, fields: generation)
        }
        if !shutdown.requested { hubLink?.start() }
        if let notice = DaemonPasteboardNotice.notice(options: options) {
            output.emit("simulator_pasteboard_sync", notice)
        }
        if let notice = DaemonAndroidNotice.notice(options: options, availability: await registry.availability()) {
            output.emit("android_sdk", notice)
        }
        if let notice = DaemonSoundNotice.notice(options: options) {
            output.emit("device_sound", notice, fields: ["enabled": options.deviceSound ? "true" : "false"])
        }
        if options.browserSavedPasscodes, unlock != nil {
            output.emit("browser_saved_passcodes", "Every paired browser can use a passcode saved here without Touch ID.")
        }
        if options.browserNetworkCapture {
            output.emit("browser_network_capture", "Paired browsers can capture network traffic, which shows credentials as apps sent them.")
        }

        let boot: Task<Void, Never>? = avds.isEmpty ? nil : Task {
            for avd in avds {
                guard !Task.isCancelled else { return }
                do {
                    try await registry.boot(avd.id)
                    output.emit("avd_booted", "\(avd.name) is ready.", fields: ["device": avd.id.rawValue])
                } catch is CancellationError {
                    return
                } catch {
                    output.emit("error", "Android emulator \(avd.name): \(error.localizedDescription)")
                }
            }
        }

        let input: Task<Void, Never>? = interactive ? Task {
            // Read one command at a time. A local unlock can borrow the terminal
            // for a hidden read without racing the command reader.
            while let line = await nextTerminalLine() {
                let command = line.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                if command == "quit" {
                    stop.finish()
                    break
                }
                if await reviewHost.answer(command) { continue }
                if await handoff.answer(command) { continue }
                await approvals.answer(command)
            }
            await approvals.close()
            await handoff.close()
            await reviewHost.close()
        } : nil

        var iterator = stops.makeAsyncIterator()
        let retiredNormally = await iterator.next() != nil
        idleUse?.cancel()
        saving?.cancel()
        settling?.cancel()
        await settling?.value
        pasteboardMonitor?.cancel()
        retirementMonitor?.cancel()
        claimNotice?.cancel()
        await claimNotice?.value
        let retirement = await retirementMonitor?.value
        defer { try? retirement?.poolLock?.close() }
        switch retirement?.cause {
        case .drained?:
            output.emit("worker_drained", "Retiring unused device during Fleet pool drain.", fields: generation)
        case .pressure?:
            output.emit("worker_pressure", "Retiring unused warm device under critical memory pressure.", fields: generation)
        case .released?:
            output.emit("worker_released", "Retiring unused device at the supervisor's request.", fields: generation)
        case .crashed?:
            output.emit("worker_crashed", "The unused started device stopped running. Retiring it.",
                        fields: generation.merging(slot.map { ["device": $0.created.id.rawValue] } ?? [:]) { kept, _ in kept })
        case nil:
            break
        }
        let syncEnabled = await pasteboardMonitor?.value == true
        if syncEnabled {
            output.emit("simulator_pasteboard_sync", "Pasteboard sync enabled. Stopping the dedicated simulator.")
        }
        input?.cancel()
        boot?.cancel()
        await boot?.value
        await approvals.close()
        await handoff.stop()
        // First, so the hub shows this Mac as gone before its endpoints close. A disposable
        // worker keeps its control link until it has retired, so that the hub hears how it ended:
        // once its sessions end the worker is spent, so the link offers no device, and the agent
        // server below is stopped.
        let reportsRetirement = slot != nil
        if !reportsRetirement { await stopHubLink() }
        await reviewHost.close()
        await server.stop()
        await browser.stop()
        // Nobody can reach the devices now: end every session, shutting down what one started.
        await sessions?.endAll(reason: .stopped)
        for (device, error) in await host.stopCaptures() {
            output.emit("error", "\(device.rawValue) may still be set to use the capture proxy: \(error.localizedDescription)")
        }
        if let slot, options.fleetPrepare, !syncEnabled {
            // Kept on purpose, also if this fails: `save` or `prepare --discard` decides.
            retired = true
            await registry.closeSession(for: slot.created.id)
            try await keepPrepared(slot, saving: retiredNormally && !shutdown.requested, output: output, shutdown: shutdown) {
                try await settle(slot, baseline: baseline, output: output)
            }
            return false
        }
        if let slot {
            await registry.closeSession(for: slot.created.id)
            // A preparation has no sessions, and is retired only when it may hold the clipboard
            // of the person at this Mac: that must never be saved for other people.
            let unused = if options.fleetPrepare {
                true
            } else {
                await sessions?.fleetInventory().unavailable.isEmpty == true
            }
            guard unused else {
                output.emit("cleanup_unconfirmed", "Worker retirement unconfirmed. Inspect private state and any pool slot.", fields: generation.merging(["device": slot.created.id.rawValue]) { kept, _ in kept })
                retired = true
                await stopHubLink()
                throw DaemonOptionError(message: "Unconfirmed cleanup. Inspect \(slot.created.name) (\(slot.created.id)).")
            }
            output.emit("retiring", "Deleting the disposable device.", fields: generation)
            do {
                try await slot.retire()
                try reservation?.release()
            } catch {
                // Reported here rather than by the defer, while the link still runs.
                retired = true
                output.emit("cleanup_unconfirmed", "Worker retirement unconfirmed. Inspect private state and any pool slot.", fields: generation.merging(["device": slot.created.id.rawValue]) { kept, _ in kept })
                await stopHubLink()
                throw error
            }
            retired = true
            output.emit("retired", "Deleted \(slot.created.name) (\(slot.created.id)).", fields: generation.merging(["device": slot.created.id.rawValue]) { kept, _ in kept })
            await stopHubLink()
        } else {
            await temporary.deleteOwn(using: registry)
        }
        if syncEnabled {
            throw DaemonOptionError(message: SimulatorPasteboardSync.turnOff + " before restarting the dedicated worker.")
        }
        guard retiredNormally, slot != nil, let sessions else { return false }
        return await sessions.workerClaimed
    }

    /// Waits until the started guest is quiet, and reports the wait. A device that never becomes
    /// quiet is still usable, and says so.
    static func settle(_ slot: any FleetWorkerSlot, baseline: FleetBaseline?, output: DaemonOutput) async throws -> GuestSettle.Outcome {
        var fields = ["device": slot.created.id.rawValue]
        fields["baseline"] = baseline?.id
        output.emit("settle_started", "Waiting until the device is quiet.", fields: fields)
        let began = ContinuousClock.now
        do {
            let outcome = try await GuestSettle.wait { await slot.guestProcesses() }
            fields["seconds"] = String(outcome.seconds)
            fields["quiet"] = outcome.quiet ? "true" : "false"
            output.emit("settle_ended", outcome.quiet
                ? "The device is quiet." : "The device is still busy after \(outcome.seconds) seconds. It can be used.", fields: fields)
            return outcome
        } catch {
            fields["seconds"] = String(GuestSettle.seconds(began.duration(to: .now)))
            fields["quiet"] = "false"
            output.emit("settle_ended", "Stopped waiting for the device to become quiet.", fields: fields)
            throw error
        }
    }

    /// For a device that is offered already: the wait ends with the first lease.
    private static func settle(
        _ slot: any FleetWorkerSlot, baseline: FleetBaseline?, output: DaemonOutput,
        until claimed: @escaping @Sendable () async -> Bool
    ) async {
        await withTaskGroup(of: Void.self) { group in
            group.addTask { _ = try? await settle(slot, baseline: baseline, output: output) }
            group.addTask {
                while await !claimed() {
                    do { try await Task.sleep(for: .seconds(1)) } catch { return }
                }
            }
            _ = await group.next()
            group.cancelAll()
        }
    }

    /// Ends a preparation with its device shut down and in place. For a save the device becomes
    /// quiet first and `prepared` tells the waiting command that its files are complete.
    /// Returns whether the device can be saved.
    @discardableResult
    static func keepPrepared(
        _ slot: any FleetWorkerSlot, saving: Bool, output: DaemonOutput, shutdown: DaemonShutdown,
        settle: @escaping @Sendable () async throws -> GuestSettle.Outcome
    ) async throws -> Bool {
        var fields = ["device": slot.created.id.rawValue]
        let running = try await slot.devices().first?.isBooted == true
        if saving, running {
            let quiet = Mutex(false)
            // An interrupted save shuts the device down at once and keeps it.
            try? await shutdown.prepare {
                let outcome = try await settle()
                quiet.withLock { $0 = outcome.quiet }
            }
            fields["quiet"] = quiet.withLock { $0 } ? "true" : "false"
        }
        // A guest whose last writes may be missing is shut down all the same, and not saved.
        let flushed: Result<Void, any Error>
        do { flushed = .success(try await slot.flushGuest()) } catch { flushed = .failure(error) }
        if running { try await slot.shutdown(slot.created.id) }
        if saving, running { try flushed.get() }
        guard try await slot.devices().first?.state == .shutdown else {
            throw DeviceError.operationFailed("The prepared device did not shut down.")
        }
        if saving, !shutdown.requested {
            output.emit("prepared", "The device is shut down and can be saved.", fields: fields)
            return true
        } else {
            output.emit("kept", "The device is shut down and kept. Save it or discard it with tether-fleet baseline.", fields: fields)
            return false
        }
    }

    /// With `--lab-devices`, the enrolled phones of the state folder: what the real-device
    /// backends may list and the device sessions may hand to an agent.
    static func labPhones(_ options: DaemonOptions, state: URL) -> DaemonLabPhones? {
        guard options.labDevices, !options.realDevices else { return nil }
        return DaemonLabPhones(stateDirectory: state.path)
    }

    static func backends(
        for options: DaemonOptions, state: URL, settings: DaemonAppControl, physical: DaemonPhysicalDevices?,
        lab: DaemonLabPhones? = nil, output: DaemonOutput? = nil
    ) -> [any DeviceBackend] {
        // The demo's real phone stands for the real devices a Mac would list.
        func served(_ devices: [DeviceDescriptor]) -> [DeviceDescriptor] {
            devices.compactMap { device in
                if device.kind == .physical { return options.realDevices ? device : nil }
                var row = device
                row.inventoryCapabilities = [.display, .touch, .keyboard, .apps, .uiTree, .logs]
                if row.kind == .emulator { row.inventoryCapabilities?.insert(.emulatorEvents) }
                return row
            }
        }
        if options.demo {
            if options.iosOnly {
                return [FakeBackend(devices: served(FakeBackend.sampleDevices().filter { $0.platform != .android }))]
            }
            if options.androidOnly || !options.bootAVDs.isEmpty {
                let avds = [
                    DeviceDescriptor(id: "FAKE-PIXEL", name: "Fake Pixel", kind: .emulator, platform: .android,
                                     osVersion: "15", modelName: "Pixel 9", state: .booted, backendID: "fake"),
                    DeviceDescriptor(id: "FAKE-PIXEL-TABLET", name: "Fake Pixel Tablet", kind: .emulator, platform: .android,
                                     osVersion: "15", modelName: "Pixel Tablet", state: .shutdown, backendID: "fake", formFactor: .tablet),
                ]
                return [FakeBackend(devices: served(options.androidOnly ? avds : FakeBackend.sampleDevices() + avds))]
            }
            return [FakeBackend(devices: served(FakeBackend.sampleDevices()))]
        }
        let realAndroid: [any DeviceBackend] = options.realDevices
            ? [AndroidPhysicalBackend()]
            : lab.map { [AndroidPhysicalBackend(onlySerials: $0.listAndroid)] } ?? []
        let output = output ?? DaemonOutput(json: options.json)
        let emulators = AndroidBackend(idleExit: options.fleetAVDIdleExit, bootStalled: { output.bootStalled($0) })
        let android: [any DeviceBackend] = options.iosOnly ? [] : [emulators] + realAndroid
        if options.androidOnly { return android }
        // Simulators listed as real devices for a test would clash with their simulator rows.
        if !options.physicalSimulators.isEmpty, let physical { return [physical.backend] }
        let sharedProgress = options.json && options.deviceSet != nil && options.hub != nil
        let simulators = SimulatorBackend(
            deviceSetPath: options.deviceSet, networkRouteDirectory: state.appending(path: "NetworkRouting"),
            sharedBootStage: { stage in
                if sharedProgress {
                    DaemonOutput(json: true).emit("simulator_boot", "Shared simulator boot progress.", fields: ["stage": stage.rawValue])
                }
            },
            bootStalled: { output.bootStalled($0, stage: $1.rawValue) },
            bootsSlim: { settings.slimSimulators },
            serviceRecovery: simulatorServiceRecovery(options, output: output),
            createTimeout: .seconds(options.createTimeout)
        )
        return [simulators] + (physical.map { [$0.backend] } ?? []) + android
    }

    /// Names CoreSimulator's problems as events, and ends a broken service only with
    /// `--recover-simulators` (see `SimulatorServiceRecovery`).
    static func simulatorServiceRecovery(_ options: DaemonOptions, output: DaemonOutput) -> SimulatorServiceRecovery {
        SimulatorServiceRecovery(allowsRestart: options.recoverSimulators, environment: .live()) { event in
            let (name, sentence, fields) = serviceEvent(event)
            output.emit(name, sentence, fields: fields)
        }
    }

    /// The event the daemon prints for `event`: its name, sentence and fields.
    static func serviceEvent(_ event: SimulatorServiceRecovery.Event) -> (String, String, [String: String]) {
        switch event {
        case .problem(let problem, let device, let explanation):
            return ("simulator_service_problem", explanation, fields(problem, device))
        case .restarted(let problem):
            return ("simulator_service_restarted", "Tether restarted the simulator service, which was not working.", fields(problem, nil))
        case .recovered(let problem, let device):
            let sentence = device == nil ? "The simulator service works again." : "The simulator works again."
            return ("simulator_service_recovered", sentence, fields(problem, device))
        }
        func fields(_ problem: SimulatorServiceProblem, _ device: String?) -> [String: String] {
            var fields = ["problem": problem.rawValue]
            if let device { fields["device"] = device }
            return fields
        }
    }

    /// What the daemon says when the offer names devices this Mac does not have now, or leaves
    /// nothing. The names stay on this Mac's own output.
    static func offerNotice(_ options: DaemonOptions, offered: [DeviceDescriptor], missing: [String]) -> (event: String, sentence: String)? {
        guard options.offer != .everything || options.iosOnly || options.androidOnly else { return nil }
        let names = missing.map { "\u{201C}\($0)\u{201D}" }.joined(separator: ", ")
        let later = missing.isEmpty ? "" : " Not found now: \(names). Each is offered when it appears."
        if offered.isEmpty {
            return ("nothing_offered", "This Mac offers no device with these settings.\(later)")
        }
        return missing.isEmpty ? nil : ("offer_missing", "This Mac offers \(offered.count) of its devices.\(later)")
    }

    private static func avdsToBoot(_ names: [String], in registry: DeviceRegistry) async throws -> [DeviceDescriptor] {
        // Resolve every target before booting any, so a typo does not start half the list.
        var targets: [DeviceDescriptor] = []
        var seen: Set<DeviceID> = []
        for name in names {
            let device = try await registry.resolve(name)
            guard device.kind == .emulator, device.platform == .android else {
                throw DaemonOptionError(message: "\(name) is not an Android emulator.")
            }
            if !device.isBooted, seen.insert(device.id).inserted { targets.append(device) }
        }
        return targets
    }
}

/// Demo devices take a route as simulators and emulators do, so a demo capture listens on loopback
/// only and asks nothing of this Mac's network.
extension FakeSession: @retroactive NetworkRoutingSession {
    public func setNetworkRoute(_ route: NetworkRoute?) async throws {}
}

/// Signal handlers may interrupt a warm boot but must never cancel its
/// retirement. Join the provider task before attempting cleanup.
final class DaemonShutdown: Sendable {
    private struct State {
        var requested = false
        var preparation: Task<Void, Error>?
    }

    private let state = Mutex(State())
    var requested: Bool { state.withLock { $0.requested } }

    func request() {
        let pending = state.withLock { state in
            state.requested = true
            return state.preparation
        }
        pending?.cancel()
    }

    /// Keep checking once a session is open. Finish the stream and latch
    /// shutdown even if a normal release races this check. Never replenish
    /// a worker that may have shared the Mac's clipboard.
    func monitorPasteboard(
        stop: AsyncStream<Void>.Continuation,
        syncs: @escaping @Sendable () -> Bool = { SimulatorPasteboardSync.isOn() }
    ) -> Task<Bool, Never> {
        Task {
            while !Task.isCancelled {
                if syncs() {
                    request()
                    stop.finish()
                    return true
                }
                do { try await Task.sleep(for: .seconds(1)) } catch { break }
            }
            return false
        }
    }

    func prepare(_ operation: @escaping @Sendable () async throws -> Void) async throws {
        try Task.checkCancellation()
        let task = try state.withLock { state in
            guard !state.requested else { throw CancellationError() }
            let task = Task { try await operation() }
            state.preparation = task
            return task
        }
        defer { state.withLock { $0.preparation = nil } }
        try await withTaskCancellationHandler {
            try await task.value
        } onCancel: {
            task.cancel()
        }
        guard !requested else { throw CancellationError() }
        try Task.checkCancellation()
    }
}
