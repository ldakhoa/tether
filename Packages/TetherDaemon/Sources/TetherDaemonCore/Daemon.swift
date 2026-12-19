import CryptoKit
import Foundation
import Synchronization
import TetherAgent
import TetherAndroid
import TetherCore
import TetherCoreTesting
import TetherHubLink
import TetherLookin
import TetherPhysical
import TetherPrompts
import TetherRecording
import TetherRemoteHost
import TetherSimulator
import TetherWebInspector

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

        // Keep the signal handler installed across generations. Only a completed
        // retirement of a claimed worker can request another generation.
        let limit = options.fleetWorkerLimit ?? 1
        for index in 0..<limit {
            guard !shutdown.requested, !Task.isCancelled else { break }
            if dedicated { try workerRoot.verify(simulator: options.fleetSimulator != nil) }
            if index > 0 {
                output.emit("replenishing", "Creating fresh device \(index + 1) of \(limit).")
            }
            guard try await serve(
                options, state: state, output: output, stops: stops, stop: stop, shutdown: shutdown
            ) else { break }
        }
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

    // A rejected preflight must not strand a crash marker. Provider and
    // admission checks still run after reservation as conditions may change.
    static func reserveWorker(
        pool: URL?, state: URL, simulator: Bool,
        syncs: () -> Bool = { SimulatorPasteboardSync.isOn() },
        checkCapacity: (URL) throws -> Void = FleetWorkerCapacity.check
    ) throws -> FleetWorkerPool? {
        guard let pool else { return nil }
        if simulator && syncs() {
            throw DaemonOptionError(message: SimulatorPasteboardSync.turnOff + " before starting a dedicated simulator.")
        }
        try checkCapacity(state)
        return try FleetWorkerPool(pool, state: state)
    }

    private static func serve(
        _ options: DaemonOptions, state: URL, output: DaemonOutput, stops: AsyncStream<Void>,
        stop: AsyncStream<Void>.Continuation, shutdown: DaemonShutdown
    ) async throws -> Bool {
        let interactive = !options.detached && isatty(STDIN_FILENO) == 1
        let approvals = DaemonApprovals(
            policy: .init(allowAll: options.allowAll, allowed: options.allowed),
            interactive: interactive, output: output
        )
        // The few of Tether's settings that mean something without the app (`DaemonAppControl`).
        let settings = DaemonAppControl(file: state.appending(path: "Settings.json"))
        let physical = options.demo || options.androidOnly || !options.realDevices
            ? nil : DaemonPhysicalDevices(state: state, options: options, interactive: interactive)
        // Providers check the catalog and private state before consuming a
        // slot. From the first mutation onward, only retirement can free it.
        var pending: FleetWorkerPool?
        var generation = ["worker_generation": UUID().uuidString]
        func reserve() throws {
            try Task.checkCancellation()
            guard let reservation = try reserveWorker(
                pool: options.fleetWorkerPool, state: state, simulator: options.fleetSimulator != nil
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
                networkRouteDirectory: state.appending(path: "NetworkRouting"), dedicatedSet: isolated
            )
            guard try await source.devices().isEmpty else {
                throw DaemonOptionError(message: "Inspect leftover simulators in \(isolated.directory.path) before restarting.")
            }
            let simulator = try await FleetSimulatorSlot.create(
                on: source, templateID: spec.template, runtimeID: spec.runtime, deviceSet: isolated,
                beforeProvisioning: reserve
            )
            try isolated.bindDevice(simulator.created.id.rawValue)
            slot = simulator
        } else if let spec = options.fleetEmulator {
            privateSet = nil
            slot = try await FleetEmulatorSlot.create(
                in: state, template: spec.template, runtime: spec.runtime, beforeProvisioning: reserve
            )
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
            output.emit("provisioned", "Created \(slot.created.name) (\(slot.created.id)).", fields: generation)
        } else {
            registry = DeviceRegistry(backends: backends(for: options, state: state, settings: settings, physical: physical))
            singleUse = nil
        }
        defer { withExtendedLifetime(privateSet) {} }
        if let physical { settings.attach(physical, registry: registry) }
        // Overlap the first listing with service setup, but keep the inventory and
        // temporary-device cleanup complete before accepting commands.
        await registry.start()
        async let inventory = registry.refresh()

        // The standalone host's own capture proxy. Its certificate and ports stay in the state
        // folder, so they are never the app's.
        var network: ProxyNetworkCaptureService?
        do {
            network = try ProxyNetworkCaptureService(dataDirectory: state.appending(path: "Network"))
        } catch {
            output.emit("error", "Network capture is unavailable: \(error.localizedDescription)")
        }
        let handoff = DaemonHandoff(interactive: interactive, output: output) { id in
            await registry.devices().first { $0.id == id }?.name
        }
        let temporary = TemporarySimulatorRecord(fileURL: state.appending(path: "TemporarySimulators.json"))
        let lookin = LookinClient()
        let recorder = SurfaceRecorder(options: {
            RecordingOptions(
                container: settings.recordingFormat, directory: state.appending(path: "Recordings"),
                writeIndex: IndexedRecordingService.writesIndex
            )
        })
        let recordings = IndexedRecordingService(recorder)
        let rollingBuffer = RollingBufferStore(registry: registry)
        let recency = DeviceRecency(
            file: state.appending(path: "RecentDevices.json"),
            simulatorDevices: options.demo || options.androidOnly ? nil : privateSet?.directory ?? options.deviceSet
                ?? URL.libraryDirectory.appending(path: "Developer/CoreSimulator/Devices")
        )
        // One person per device: always on a joined Mac, on another with --device-sessions. Such a
        // Mac also says no when it is full, by readings it shares with the hub link.
        let load = options.deviceSessions ? MacLoad() : nil
        let sessions: DeviceSessions?
        if let load {
            var admission = SessionAdmission(
                loadLimit: options.loadLimit, agentDevices: options.agentDevices, readings: { load.latest() }
            )
            if let slot {
                admission.workerReady = {
                    do {
                        try reservation?.verify()
                        try FleetWorkerCapacity.check(at: state)
                        try slot.verifyForClaim(warm: options.fleetWorkerWarm)
                        return true
                    } catch {
                        return false
                    }
                }
            }
            // Disposable workers have provider-specific fences and retire the whole guest.
            let shutdownStore = options.hub != nil && slot == nil ? try SessionShutdownStore(state: state) : nil
            sessions = await DeviceSessions.serving(
                registry, grace: options.sessionGrace, fleetAgentsOnly: options.fleetAgentsOnly, afterSingleUse: singleUse,
                admission: admission, shutdownStore: shutdownStore
            )
        } else {
            sessions = nil
        }

        // Isolate credentials across standalone profiles without putting paths in Keychain labels.
        let profile = SHA256.hash(data: Data(state.standardizedFileURL.path.utf8)).prefix(12).map { String(format: "%02x", $0) }.joined()
        let jevKeys = options.demo || options.hub != nil ? JevAPIKeyStore(temporary: MemorySecureStore())
            : JevAPIKeyStore(service: Tether.bundleIdentifier + ".standalone.jev." + profile)
        let browser = await DaemonBrowser(
            options: options, registry: registry, state: state, recency: recency,
            approvals: approvals, sessions: sessions, settings: settings, jevKeys: jevKeys
        )
        let reviewHost = DaemonReviewHost(interactive: interactive, output: output) {
            await browser.hasConnectedBrowser
        }
        let server = TetherAgentServer(
            registry: registry, approvals: approvals, handoff: handoff, recording: recordings,
            rollingBuffer: rollingBuffer,
            inputObserver: { deviceID, input in
                let kind = RecordingInputEvent.Kind(rawValue: input.kind.rawValue) ?? .other
                let event = RecordingInputEvent(
                    timestamp: input.timestamp, kind: kind, action: input.action, summary: input.action,
                    x: input.point.map { Double($0.x) }, y: input.point.map { Double($0.y) },
                    endTimestamp: input.endTimestamp,
                    endX: input.endPoint.map { Double($0.x) }, endY: input.endPoint.map { Double($0.y) }
                )
                await recorder.recordEvent(event, deviceID: deviceID)
                await rollingBuffer.recordEvent(event, deviceID: deviceID)
            },
            socketURL: options.socket, serverVersion: "standalone",
            options: .init(
                screenshotsFolder: state.appending(path: "Screenshots"),
                downloadsFolder: state.appending(path: "Downloads"),
                derivedDataFolder: state.appending(path: "Builds"),
                cachesFolder: state.appending(path: "Caches"),
                lookin: lookin, network: network, prompts: PromptRecognizer(), webInspector: WebInspectorClient(),
                app: settings, browser: browser, deviceHolds: sessions.map(DaemonDeviceHolds.init),
                headless: true,
                jevScope: { options.demo || options.hub != nil ? .off : settings.jevScope },
                jevAPIKey: { try await jevKeys.apiKey() }, temporarySimulators: temporary,
                buildHistoryStore: state.appending(path: "BuildHistory.json"),
                reviews: reviewHost,
                // `--run-goal`, or the paired browser's last choice; never in the demo.
                runGoal: settings.runGoalAtStart(options),
                runGoalConfig: state.appending(path: "run-goal.json")
            )
        )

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
        // Made before the browser page can start, so a browser that pairs later still gets the
        // calls agents made before it.
        let helper = options.agentHelper()
        await browser.attach(server, agents: AgentActivityFeed(
            server: server, address: options.socket, helper: helper.helper, environment: helper.environment
        ))
        var access: DaemonBrowser.Access?
        var pairing: AgentBrowserPairing?
        var hubLink: HubLink?
        do {
            if options.fleetWorkerWarm, let slot {
                guard !shutdown.requested else { throw CancellationError() }
                let began = ContinuousClock.now
                try reservation?.verify()
                try await shutdown.prepare { try await slot.warmUp() }
                let rows = await registry.refresh()
                guard rows.count == 1, rows.first?.id == slot.created.id, rows.first?.state == .booted else {
                    throw DaemonOptionError(message: "The private Fleet device is not ready.")
                }
                guard !shutdown.requested else { throw CancellationError() }
                let duration = began.duration(to: .now).components
                let ms = duration.seconds * 1000 + duration.attoseconds / 1_000_000_000_000_000
                var fields = generation
                fields["boot_ms"] = String(ms)
                output.emit("warmed", "Disposable device booted.", fields: fields)
            }
            if options.fleetSimulator != nil, SimulatorPasteboardSync.isOn() {
                throw DaemonOptionError(message: SimulatorPasteboardSync.turnOff + " before advertising a dedicated simulator.")
            }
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
                hubLink = try HubLink(
                    server: try await browser.remoteServer(), hub: hub, token: token.value, load: load,
                    agents: options.fleetAgentAccess ? server : nil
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
                output.emit("retired", "Deleted \(slot.created.name) (\(slot.created.id)).", fields: generation)
                if error is CancellationError, shutdown.requested { return false }
            }
            throw error
        }
        if slot != nil {
            output.emit("started", "Fleet automation only. This Mac will disconnect after one device lease.")
        } else if options.fleetAgentsOnly {
            output.emit("started", "Fleet automation only. Pairing and local MCP are disabled. Device data is retained.")
        } else {
            output.emit("started", "Tether daemon listening on \(options.socket.path)", fields: ["socket": options.socket.path])
        }
        if let pairing { DaemonBrowser.reportPairing(pairing, apiOnly: options.webAPIOnly, output: output) }
        if let access { DaemonBrowser.reportAccess(access, apiOnly: options.webAPIOnly, output: output) }
        let hubReport = hubLink.map { DaemonHub.report($0, awake: options.stayAwake, realDevices: options.realDevices, output: output) }
        let hubAwake = hubLink.map {
            DaemonStayAwake.follow($0.statusUpdates(), hub: $0.hub, kind: options.stayAwake, output: output)
        }
        hubLink?.setAllowsAgents(options.fleetAgentAccess)
        if let idle = options.fleetWorkerIdle {
            await sessions?.expireUnusedWorker(after: idle)
            output.emit("waiting", "Unused worker will retire after \(Int(idle)) seconds.")
        }
        let pressureMonitor: Task<FleetWorkerCapacity.Retirement?, Never>?
        if options.fleetWorkerWarm, let sessions, let slot {
            pressureMonitor = FleetWorkerCapacity.monitorWarmWorker(
                sessions, device: slot.created.id.rawValue, pool: reservation
            ) {
                try slot.verifyForClaim(warm: true)
            }
        } else {
            pressureMonitor = nil
        }
        let pasteboardMonitor = options.fleetSimulator == nil ? nil : shutdown.monitorPasteboard(stop: stop)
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
            let (lines, writer) = AsyncStream<String>.makeStream()
            Thread.detachNewThread {
                while let line = readLine() {
                    let command = line.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                    if case .terminated = writer.yield(command) { break }
                    if command == "quit" { break }
                }
                writer.finish()
            }
            for await command in lines {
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
        pasteboardMonitor?.cancel()
        pressureMonitor?.cancel()
        let pressureRetirement = await pressureMonitor?.value
        defer { try? pressureRetirement?.poolLock?.close() }
        if pressureRetirement != nil {
            output.emit("worker_pressure", "Retiring unused warm device under critical memory pressure.", fields: generation)
        }
        let syncEnabled = await pasteboardMonitor?.value == true
        if syncEnabled {
            output.emit("simulator_pasteboard_sync", "Pasteboard sync enabled. Stopping the dedicated simulator.")
        }
        input?.cancel()
        boot?.cancel()
        await boot?.value
        await approvals.close()
        await handoff.close()
        // First, so the hub shows this Mac as gone before its endpoints close.
        await hubLink?.stop()
        await hubReport?.value
        await hubAwake?.value
        await reviewHost.close()
        await server.stop()
        await browser.stop()
        // Nobody can reach the devices now: end every session, shutting down what one started.
        await sessions?.endAll(reason: .stopped)
        for (device, error) in await network?.stopAllCaptures() ?? [:] {
            output.emit("error", "\(device.rawValue) may still be set to use the capture proxy: \(error.localizedDescription)")
        }
        await rollingBuffer.stopAll()
        await recorder.stopAll()
        await lookin.disconnectAll()
        if let slot {
            await registry.closeSession(for: slot.created.id)
            guard let sessions, await sessions.fleetInventory().unavailable.isEmpty else {
                throw DaemonOptionError(message: "Unconfirmed cleanup. Inspect \(slot.created.name) (\(slot.created.id)).")
            }
            try await slot.retire()
            try reservation?.release()
            retired = true
            output.emit("retired", "Deleted \(slot.created.name) (\(slot.created.id)).", fields: generation)
        } else {
            await temporary.deleteOwn(using: registry)
        }
        if syncEnabled {
            throw DaemonOptionError(message: SimulatorPasteboardSync.turnOff + " before restarting the dedicated worker.")
        }
        guard retiredNormally, slot != nil, let sessions else { return false }
        return await sessions.workerClaimed
    }

    static func backends(
        for options: DaemonOptions, state: URL, settings: DaemonAppControl, physical: DaemonPhysicalDevices?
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
        let android: [any DeviceBackend] = [AndroidBackend(idleExit: options.fleetAVDIdleExit)] + (options.realDevices ? [AndroidPhysicalBackend()] : [])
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
            bootsSlim: { settings.slimSimulators }
        )
        return [simulators] + (physical.map { [$0.backend] } ?? []) + android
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
