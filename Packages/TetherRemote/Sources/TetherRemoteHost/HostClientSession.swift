#if os(macOS)
import CoreGraphics
import Foundation
import OSLog
import TetherCore
import TetherRemoteKit

/// One connected client: its handshake, its subscriptions and streams, and the input it sends.
///
/// Browser input is serial per device, so touches reach each device in the order the person made
/// them even while a slow command (a boot, a screenshot) is still running. Moves that pile up
/// behind a slow delivery are coalesced to the newest (`HostInputQueue`), so the device never
/// falls further and further behind the pointer. Tool calls run in tasks of their own, off that
/// queue and off this actor, so video and input keep flowing while one runs.
actor HostClientSession {
    nonisolated let id = UUID()
    let link: HostLink
    let registry: DeviceRegistry
    let server: RemoteControlServer
    /// The client came through the browser's WebSocket; only browsers are offered tools.
    nonisolated let isBrowser: Bool
    var microphone: BrowserMicrophone?
    var microphoneStart: Task<Void, Never>?
    var microphoneWatch: Task<Void, Never>?
    var lastMicrophoneID: UInt32 = 0
    private let liveCounts: HostLiveCounts
    /// The protocol version the session settled on.
    private(set) var version: UInt16 = 1
    private var mediaUpload: BrowserMediaUpload?
    private var mediaImportTask: Task<Void, Never>?
    private var appUpload: BrowserAppUpload?
    /// The app being installed, from the question to the person until the installer returns.
    private var appInstall: (deviceID: String, task: Task<Void, Never>)?
    private var toolCalls: [UUID: Task<Void, Never>] = [:]
    /// The tool calls in `toolCalls` that run on when the connection closes: a page reload only
    /// stops waiting for them. On a Mac that keeps sessions they belong to the device session,
    /// whose end withdraws them; without sessions they run to their own end or time limit. The
    /// page's Unlock keypad is the exception.
    private var callsOutlivingConnection: Set<UUID> = []
    /// The page's wait for a change in what the devices need their person for. Not one of the
    /// `toolCalls`: a page always has one open. A newer one ends it, and so does the connection.
    private var requestWait: (id: UUID, request: UInt32, task: Task<Void, Never>)?
    private let logWatch = BrowserLogWatch()
    private var replays: [String: (request: UInt32, call: UUID)] = [:]
    /// Cancel can withdraw only this connection's setup on the named device, never
    /// a request from another page or an earlier opening of the sheet.
    private var controlSetups: [String: (request: UInt32, call: UUID)] = [:]

    /// Whether this client streams the device, opens it or installs an app on it now.
    func uses(_ deviceID: String) -> Bool {
        streams.values.contains { $0.deviceID == deviceID } || starting[deviceID] != nil
            || appInstall?.deviceID == deviceID
    }

    private(set) var clientID: String?
    private(set) var clientName: String?
    private var deviceTask: Task<Void, Never>?
    private var agentTask: Task<Void, Never>?
    /// Follows the registry closing sessions, so a stream does not outlive its session.
    private var closingTask: Task<Void, Never>?
    private(set) var streams: [UInt32: StreamPipeline] = [:]
    /// The session access each stream was let in with, and the handler that ends the stream when
    /// that access is revoked.
    private var streamAccess: [UInt32: (grant: SessionAccessGrant, handler: UUID)] = [:]
    /// A late move or lift belongs to the grant that admitted the fingers.
    var touchAccess: [String: (grant: SessionAccessGrant, fingers: Set<UInt8>)] = [:]
    /// Preparing an encoder or opening an emulator can take many refreshes. Keep reading
    /// browser pings and input while it runs, preserving replacement order on each device.
    private var starting: [String: Task<Void, Never>] = [:]
    private var nextStreamID: UInt32 = 1
    private var sessions: [String: any DeviceSession] = [:]
    private let input: HostInputQueue
    private var inputTask: Task<Void, Never>?
    /// The newest fold each device was asked for, by its request, from when the request arrives
    /// until it is applied. An earlier one still waiting or under way gives way to it.
    private var newestFold: [String: UInt32] = [:]
    private var runningFolds: [String: Task<ReplyResult, any Error>] = [:]
    /// The reason each device last refused input, as told to the client. A gesture refused for
    /// one reason is reported once, not once per touch; a device that takes input again forgets it.
    private var refusedInput: [String: String] = [:]
    private var closed = false
    /// Set when the last message is on its way and the connection closes once it is sent.
    private var flushing = false
    /// When the client last sent anything.
    private var lastHeard = ContinuousClock.now
    private var stopReading = false
    /// Set by the client's first `Listen`: from then on it is told about device sound.
    var soundAsked = false
    var soundReportNumber: UInt64 = 0
    /// The client's sound on its way out (see `SoundGate`).
    nonisolated let soundGate: SoundGate
    var isClosed: Bool { closed }

    init(link: HostLink, registry: DeviceRegistry, server: RemoteControlServer, isBrowser: Bool = false) {
        self.link = link
        self.registry = registry
        self.server = server
        self.isBrowser = isBrowser
        input = HostInputQueue(parallelism: isBrowser ? 9 : 1)
        self.liveCounts = server.liveCounts
        self.soundGate = SoundGate(link: link)
        liveCounts.add(.sessions)
    }

    deinit {
        liveCounts.remove(.sessions)
    }

    /// Reads until the connection ends. Closes it if the handshake does not finish in time, or,
    /// given a `silenceLimit`, if the established client then sends nothing for that long.
    ///
    /// A browser page pings every second while it runs. One that falls silent is frozen in a
    /// background tab, or on a computer that went to sleep, and its streams and 3D renders would
    /// otherwise keep running here until it wakes, if it ever does.
    func run(handshakeTimeout: Duration, silenceLimit: Duration? = nil) async {
        let input = self.input
        inputTask = Task { [weak self] in
            await input.run { [weak self] message, grant in await self?.applyInput(message, grant: grant) }
        }
        let closings = registry.sessionClosings()
        closingTask = Task { [weak self] in
            for await deviceID in closings { await self?.sessionClosed(deviceID.rawValue) }
        }
        let link = self.link
        let timeout = Task {
            try? await Task.sleep(for: handshakeTimeout)
            if !Task.isCancelled && !link.isEstablished { link.channel.close() }
        }
        let watchdog = silenceLimit.map { limit in
            Task { [weak self] in await self?.closeWhenSilent(for: limit) }
        }
        defer {
            timeout.cancel()
            watchdog?.cancel()
        }
        do {
            for try await data in link.channel.incoming() {
                lastHeard = .now
                let events = try link.receive(data)
                for event in events {
                    if closed { break }
                    await handle(event)
                }
                if closed || stopReading { break }
            }
        } catch {
            // A protocol or network error ends the session; nothing to tell a peer that broke it.
        }
        await shutDown()
    }

    private func closeWhenSilent(for limit: Duration) async {
        while !Task.isCancelled && !closed {
            let silent = ContinuousClock.now - lastHeard
            if silent >= limit && link.isEstablished {
                link.channel.close()
                return
            }
            try? await Task.sleep(for: max(limit - silent, limit / 10))
        }
    }

    /// Closes the connection because the client lost its access: its pairing was revoked or
    /// remote access stopped. That withdraws every call it has under way, unlike a connection
    /// that only ends (see `callsOutlivingConnection`).
    func close(reason: GoodbyeReason) async {
        guard !closed else { return }
        for call in toolCalls.values { call.cancel() }
        requestWait?.task.cancel()
        requestWait = nil
        link.send(.goodbye(reason: reason))
        flushing = true
        link.channel.closeAfterFlush()
        await shutDown()
    }

    private func shutDown() async {
        guard !closed else { return }
        closed = true
        stopMicrophone()
        deviceTask?.cancel()
        agentTask?.cancel()
        closingTask?.cancel()
        mediaUpload = nil
        mediaImportTask?.cancel()
        appUpload = nil
        appInstall?.task.cancel()
        for (callID, call) in toolCalls where !callsOutlivingConnection.contains(callID) { call.cancel() }
        toolCalls.removeAll()
        requestWait?.task.cancel()
        requestWait = nil
        server.callsOutlived(callsOutlivingConnection, of: clientID ?? "")
        callsOutlivingConnection.removeAll()
        await logWatch.stop()
        replays.removeAll()
        controlSetups.removeAll()
        input.finish()
        inputTask?.cancel()
        for fold in runningFolds.values { fold.cancel() }
        newestFold.removeAll()
        for task in starting.values { task.cancel() }
        starting.removeAll()
        await server.deviceSound.unregister(id)
        for stream in streams.values { await stream.stop() }
        streams.removeAll()
        for id in Array(streamAccess.keys) { forgetAccess(of: id) }
        touchAccess.removeAll()
        sessions.removeAll()
        if !flushing { link.channel.close() }
        server.sessionEnded(self)
    }

    // MARK: Events

    private func handle(_ event: HostEvent) async {
        switch event {
        case .clientPaired(let client):
            await server.beforeRecordingPairing?()
            server.clientPaired(client, browser: isBrowser, generation: link.pairedGeneration)
        case .established(let clientID, let clientName, let version):
            self.clientID = clientID
            self.clientName = clientName
            self.version = version
            server.beforeEstablishing?()
            if let refusal = server.sessionEstablished(self, clientID: clientID) {
                await close(reason: refusal)
                return
            }
            await joinDeviceSessions()
        case .rejected:
            // The refusal is queued; let it reach the client before closing.
            flushing = true
            stopReading = true
            link.channel.closeAfterFlush()
        case .message(let message):
            await handle(message)
        }
    }

    private func handle(_ incoming: ClientMessage) async {
        // A comparison start uses the same admission, queue and recovery as Boot.
        // It also carries the registration the page saw before it asked to start.
        let message: ClientMessage
        let registration: String?
        if isBrowser, version >= 16, case .callTool(let requestID, let deviceID, "flow_boot", let json) = incoming {
            guard let args = try? JSONDecoder().decode([String: String].self, from: Data(json.utf8)),
                  args.count == 1, let token = args["registration"], !token.isEmpty else {
                link.send(.reply(requestId: requestID, result: .failed(RemoteError(code: .failed, message: "Choose the device again."))))
                return
            }
            message = .boot(requestId: requestID, deviceId: deviceID)
            registration = token
        } else {
            message = incoming
            registration = nil
        }
        let captureAdmission: BrowserNetworkCapture.Admission?
        if case .callTool(_, _, let tool, _) = message, isBrowser, BrowserNetworkCapture.changesCapture(tool) {
            captureAdmission = server.admitBrowserCaptureChange(on: id)
        } else {
            captureAdmission = nil
        }
        guard case .allowed(let grant) = await admitsUnderSessions(message) else { return }
        switch message {
        case .subscribeDevices:
            subscribeDevices()
        case .boot(let requestID, let deviceID):
            let registry = self.registry
            let link = self.link
            let sessions = server.deviceSessions
            let call = RemoteToolCall(clientID: clientID ?? "", clientName: clientName ?? "Browser", deviceID: deviceID,
                                      tool: "boot_device", argumentsJSON: "{}")
            Task {
                let recovery = isBrowser ? await EmulatorNetworkRecovery.prepare(call, connection: id, server: server, registry: registry) : nil
                // On a Mac that keeps sessions, a start waits for its turn: one device starts at a
                // time. The device list shows the device starting, with why it waits.
                if let sessions, case .refused(let sentence) = await sessions.beginBrowserStart(deviceID, connection: id, grant: grant) {
                    link.send(.reply(requestId: requestID, result: .failed(RemoteError(code: .busy, message: sentence))))
                    return
                }
                do {
                    try await registry.boot(DeviceID(deviceID), reviewRegistration: registration)
                    try await recovery?.restore()
                    link.send(.reply(requestId: requestID, result: .done))
                } catch {
                    link.send(.reply(requestId: requestID, result: .failed(RemoteError(error))))
                }
                await sessions?.endBrowserStart(deviceID, connection: id)
            }
        case .shutdown(let requestID, let deviceID):
            await starting[deviceID]?.value
            guard !closed else { return }
            // The session may have ended while the stream started, and the device be someone
            // else's now: the shutdown goes ahead only under the access it was let in with.
            let holds = server.deviceSessions
            let withdrawal = SessionWithdrawal()
            var work: SessionWorkTicket?
            if let holds, let grant {
                work = await holds.beginWork(
                    on: deviceID, under: grant, limit: RemoteToolLimits.timeout, withdraw: withdrawal.withdraw
                )
                guard work != nil, !closed else {
                    if let work { await holds.endWork(work) }
                    if !closed {
                        link.send(.reply(requestId: requestID, result: .failed(RemoteError(
                            code: .busy, message: "The device session ended before the device could shut down."
                        ))))
                    }
                    return
                }
            }
            if microphone?.deviceID == deviceID { stopMicrophone() }
            let id = DeviceID(deviceID)
            for (streamID, stream) in streams where stream.deviceID == deviceID {
                await stream.stop()
                streams[streamID] = nil
                forgetAccess(of: streamID)
            }
            sessions[deviceID] = nil
            let registry = self.registry
            let link = self.link
            withdrawal.attach(Task {
                do {
                    try Task.checkCancellation()
                    try await registry.shutdown(id)
                    link.send(.reply(requestId: requestID, result: .done))
                } catch {
                    link.send(.reply(requestId: requestID, result: .failed(RemoteError(error))))
                }
                if let holds, let work { await holds.endWork(work) }
            })
        case .startStream(let requestID, let request), .previewStream(let requestID, let request):
            if isBrowser {
                await startBrowserStream(requestID: requestID, request: request, grant: grant)
            } else {
                await startStream(requestID: requestID, request: request, grant: grant)
            }
        case .stopStream(let streamID):
            guard let stream = streams[streamID] else { return }
            if microphone?.streamID == streamID { stopMicrophone() }
            if let replay = replays[stream.deviceID] { toolCalls[replay.call]?.cancel() }
            await stream.stop(allowQueuedTouches: true)
            // Keep the touch coordinates until all earlier input has been handled.
            input.send(message, to: stream.deviceID)
        case .requestKeyframe(let streamID):
            await streams[streamID]?.requestKeyframe()
        case .feedback(let feedback):
            await streams[feedback.streamId]?.feedback(feedback)
        case .videoAck(let streamID, let sequence):
            streams[streamID]?.acknowledged(sequence)
        case .ping(let nonce, let clientTime):
            link.send(.pong(nonce: nonce, clientTimeUs: clientTime, hostTimeUs: RemoteClock.nowMicros()))
        case .goodbye:
            link.channel.close()
        case .setPosture(let requestID, let deviceID, _):
            // The hinge follows the newest angle asked for, as it does under the Mac app's
            // slider: a fold still easing toward an earlier one stops where it is, and the next
            // starts from there at the speed it had.
            newestFold[deviceID] = requestID
            runningFolds[deviceID]?.cancel()
            input.send(message, to: deviceID, grant: grant)
        case .touches(let deviceID, _), .button(let deviceID, _), .text(let deviceID, _), .key(let deviceID, _):
            for stream in streams.values where stream.deviceID == deviceID { stream.inputArrived() }
            input.send(message, to: deviceID, grant: grant)
        case .setOrientation(_, let deviceID, _), .screenshot(_, let deviceID):
            input.send(message, to: deviceID, grant: grant)
        case .foldableTouches(let streamID, _, _):
            guard let stream = streams[streamID] else { return }
            stream.inputArrived()
            input.send(message, to: stream.deviceID, grant: grant)
        case .listTools(let requestID):
            listTools(requestID: requestID)
        case .callTool(let requestID, let deviceID, let tool, let argumentsJSON):
            callTool(requestID: requestID, deviceID: deviceID, tool: tool, argumentsJSON: argumentsJSON,
                     grant: grant, captureAdmission: captureAdmission)
        case .mediaUploadChunk(let requestID, let deviceID, let fileExtension, let offset, let totalBytes, let data):
            receiveMediaChunk(requestID: requestID, deviceID: deviceID, fileExtension: fileExtension,
                              offset: Int(offset), totalBytes: Int(totalBytes), data: data, grant: grant)
        case .configureFoldableModel(let streamID, let enabled, let viewWidth, let viewHeight, let pixelsPerPoint, let appearance):
            await streams[streamID]?.configureFoldableModel(
                enabled: enabled, viewWidth: viewWidth, viewHeight: viewHeight, pixelsPerPoint: pixelsPerPoint, appearance: appearance
            )
        case .foldableModelAck(let streamID, let sequence):
            await streams[streamID]?.ackFoldableModel(sequence: sequence)
        case .subscribeAgents:
            subscribeAgents()
        case .appUploadChunk(let requestID, let deviceID, let fileName, let offset, let totalBytes, let data):
            await receiveAppChunk(requestID: requestID, deviceID: deviceID, fileName: fileName,
                                  offset: Int(offset), totalBytes: Int(totalBytes), data: data, grant: grant)
        case .cancelAppUpload(let deviceID):
            cancelAppUpload(deviceID: deviceID)
        case .showDevices(let devices), .showDeviceViews(let devices, _):
            if let microphone, !devices.contains(microphone.deviceID) { stopMicrophone() }
            for (device, replay) in replays where !devices.contains(device) { toolCalls[replay.call]?.cancel() }
            await handleSessionMessage(message)
        case .endSession, .takeOver, .takeOverExact, .resumeSession:
            await handleSessionMessage(message)
        case .listen(let deviceID):
            await listen(to: deviceID)
        case .microphone(let streamID, let microphoneID, let active):
            await setMicrophone(streamID: streamID, microphoneID: microphoneID, active: active)
        case .microphonePacket(let microphoneID, let data):
            receiveMicrophonePacket(microphoneID, data: data)
        }
    }

    /// Asked before the first bytes of an upload, which the Mac keeps on its disk until it is complete.
    private func checkDisk() throws {
        if let shortage = registry.disk?.shortage() { throw RemoteToolRefusal(shortage) }
    }

    private func receiveMediaChunk(
        requestID: UInt32, deviceID: String, fileExtension: String, offset: Int, totalBytes: Int, data: Data,
        grant: SessionAccessGrant?
    ) {
        do {
            guard isBrowser, clientID != nil, version >= 5 else {
                throw RemoteToolRefusal("Media import requires a paired browser.", code: .unsupported)
            }
            guard streams.values.contains(where: { $0.deviceID == deviceID }) else {
                throw RemoteToolRefusal("Open a simulator mirror before importing media.")
            }
            guard mediaImportTask == nil else {
                throw RemoteToolRefusal("Wait for the current media import to finish.", code: .busy)
            }
            if offset == 0 {
                try checkDisk()
                mediaUpload = try BrowserMediaUpload(deviceID: deviceID, fileExtension: fileExtension, totalBytes: totalBytes)
            }
            guard mediaUpload != nil else { throw RemoteToolRefusal("Start the media upload again.") }
            try mediaUpload?.append(deviceID: deviceID, fileExtension: fileExtension, offset: offset, totalBytes: totalBytes, chunk: data)
            guard let complete = mediaUpload, complete.isComplete else {
                link.send(.reply(requestId: requestID, result: .done))
                return
            }
            mediaUpload = nil
            let withdrawal = SessionWithdrawal()
            let task = Task { await finishMediaImport(complete, requestID: requestID, grant: grant, withdrawal: withdrawal) }
            withdrawal.attach(task)
            mediaImportTask = task
        } catch {
            mediaUpload = nil
            let refusal = error as? RemoteToolRefusal
            link.send(.reply(requestId: requestID, result: .failed(RemoteError(
                code: refusal?.code ?? .failed, message: refusal?.message ?? error.localizedDescription
            ))))
        }
    }

    private func finishMediaImport(
        _ upload: BrowserMediaUpload, requestID: UInt32, grant: SessionAccessGrant?, withdrawal: SessionWithdrawal
    ) async {
        defer { mediaImportTask = nil }
        let holds = server.deviceSessions
        var work: SessionWorkTicket?
        let result: ReplyResult
        do {
            // The import belongs to the session, as an app install does: it is withdrawn when the
            // session ends, and the next holder waits for one already under way.
            if let holds, let grant {
                work = await holds.beginWork(
                    on: upload.deviceID, under: grant, limit: RemoteToolLimits.timeout, withdraw: withdrawal.withdraw
                )
                guard work != nil else { throw RemoteToolRefusal("The device session changed. Import the media again.") }
            }
            try await upload.importMedia(using: deviceSession(upload.deviceID))
            result = .done
        } catch where withdrawal.isWithdrawn {
            result = .failed(RemoteError(code: .failed, message: Self.withdrawn))
        } catch let refusal as RemoteToolRefusal {
            result = .failed(RemoteError(code: refusal.code, message: refusal.message))
        } catch {
            result = .failed(RemoteError(code: .failed, message: "The simulator could not import the media."))
            server.log("browser media import failed: \(error.localizedDescription)")
        }
        if let holds, let work { await holds.endWork(work) }
        if !closed { link.send(.reply(requestId: requestID, result: result)) }
    }

    // MARK: App installs

    private func receiveAppChunk(
        requestID: UInt32, deviceID: String, fileName: String, offset: Int, totalBytes: Int, data: Data,
        grant: SessionAccessGrant?
    ) async {
        do {
            guard isBrowser, clientID != nil, version >= 9 else {
                throw RemoteToolRefusal("Installing an app needs a paired browser.", code: .unsupported)
            }
            guard server.browserToolRunner is any RemoteAppInstaller else {
                throw RemoteToolRefusal("Installing apps from a browser is turned off on the Mac.", code: .unsupported)
            }
            guard appInstall == nil else {
                throw RemoteToolRefusal("Wait for the current app installation to finish.", code: .busy)
            }
            if offset == 0 {
                appUpload = nil
                try checkDisk()
                let sessionID = await server.deviceSessions?.installSession(id, deviceID)
                if sessionID == nil, let clientID, server.sessionPerson(forClient: clientID)?.memberID != nil {
                    throw RemoteToolRefusal("Open a device session before installing a build.")
                }
                // No mirror is required: the page's tools reach a booted device without one too,
                // and a tab in the background has stopped its stream.
                guard let device = await registry.devices().first(where: { $0.id.rawValue == deviceID }),
                      device.isBooted, !closed
                else {
                    throw RemoteToolRefusal("Start the device before installing an app on it.")
                }
                appUpload = try BrowserAppUpload(
                    device: device, fileName: fileName, totalBytes: totalBytes, folders: server.uploadFolders, sessionID: sessionID)
            }
            guard let upload = appUpload else { throw RemoteToolRefusal("Start the app upload again.") }
            try upload.append(
                deviceID: deviceID, fileName: fileName, offset: offset, totalBytes: totalBytes, chunk: data)
            guard upload.isComplete else {
                link.send(.reply(requestId: requestID, result: .done))
                return
            }
            appUpload = nil
            let file = try upload.finish()
            let withdrawal = SessionWithdrawal()
            let task = Task {
                await finishAppInstall(upload, file: file, requestID: requestID, grant: grant, withdrawal: withdrawal)
            }
            withdrawal.attach(task)
            appInstall = (deviceID, task)
        } catch {
            appUpload = nil
            link.send(.reply(requestId: requestID, result: .failed(Self.installFailure(error))))
        }
    }

    private func finishAppInstall(
        _ upload: BrowserAppUpload, file: URL, requestID: UInt32, grant: SessionAccessGrant?, withdrawal: SessionWithdrawal
    ) async {
        // The file stays until the installer has returned, even when the client has gone.
        defer {
            withExtendedLifetime(upload) {}
            appInstall = nil
        }
        let holds = server.deviceSessions
        var work: SessionWorkTicket?
        let result: ReplyResult
        do {
            try Task.checkCancellation()
            guard let installer = server.browserToolRunner as? any RemoteAppInstaller, let clientID else {
                throw RemoteToolRefusal("Installing apps from a browser is turned off on the Mac.", code: .unsupported)
            }
            if let sessionID = upload.sessionID, await holds?.installSession(id, upload.deviceID) != sessionID {
                throw RemoteToolRefusal("The device session changed. Start the installation again.")
            }
            // The install belongs to the session: it is withdrawn when the session ends, and the
            // next holder waits for one already under way.
            if let holds, let grant {
                work = await holds.beginWork(
                    on: upload.deviceID, under: grant, limit: RemoteToolLimits.installTimeout, withdraw: withdrawal.withdraw
                )
                guard work != nil else { throw RemoteToolRefusal("The device session changed. Start the installation again.") }
            }
            PersonInput.shared.note(DeviceID(upload.deviceID))
            try await installer.installUploadedApp(
                clientID: clientID, clientName: clientName ?? "Browser", deviceID: upload.deviceID, file: file)
            if let sessionID = upload.sessionID {
                await server.deviceSessions?.installed(upload.installation, deviceID: upload.deviceID, sessionID: sessionID)
            }
            result = .done
            server.log("browser app install: \(upload.fileName)")
        } catch {
            result = .failed(withdrawal.isWithdrawn ? RemoteError(code: .failed, message: Self.withdrawn) : Self.installFailure(error))
            server.log("browser app install of \(upload.fileName) failed: \(error.localizedDescription)")
        }
        if let holds, let work { await holds.endWork(work) }
        if !closed { link.send(.reply(requestId: requestID, result: result)) }
    }

    /// What a client is told about a call that the end of its device session withdrew.
    static let withdrawn = "The device session ended, so the call was withdrawn."

    /// Gives up the upload to `deviceID`, and withdraws the question about installing it. An
    /// install that has already started finishes, and its request then says so.
    private func cancelAppUpload(deviceID: String) {
        if appUpload?.deviceID == deviceID { appUpload = nil }
        if appInstall?.deviceID == deviceID { appInstall?.task.cancel() }
    }

    private static func installFailure(_ error: any Error) -> RemoteError {
        if let refusal = error as? RemoteToolRefusal {
            return RemoteError(code: refusal.code, message: refusal.message)
        }
        if error is CancellationError {
            return RemoteError(code: .failed, message: "The install was cancelled.")
        }
        // An installer's own output can run long; the page shows it in a line.
        return RemoteError(code: .failed, message: String(error.localizedDescription.prefix(1000)))
    }

    // MARK: Tools

    /// Answers with the tools this client may call: none unless it is a browser and tools are on.
    private func listTools(requestID: UInt32) {
        guard version >= 2 else {
            // A version 1 client cannot have sent this; answer in words it knows.
            link.send(.reply(requestId: requestID, result: .failed(RemoteError(code: .unsupported, message: "Tools need a newer app."))))
            return
        }
        guard isBrowser, let runner = server.browserToolRunner else {
            link.send(.reply(requestId: requestID, result: .tools(tools: [])))
            return
        }
        let link = self.link
        let server = self.server
        let supportsReviewRegistration = version >= 16
        let offersAppUpload = version >= 9 && runner is any RemoteAppInstaller
        let connection = id
        let member = clientID.flatMap { server.sessionPerson(forClient: $0)?.memberID }
        Task {
            var tools = await runner.tools().filter {
                server.offersToBrowser($0.name) && ($0.name != "save_review" || supportsReviewRegistration)
            }
            if let sessions = server.deviceSessions, !(await sessions.mayManageDevices(connection)) {
                tools.removeAll { DeviceSessions.managementTools.contains($0.name) }
            } else if member != nil, server.deviceSessions != nil, tools.contains(where: { $0.name == "delete_simulator" }) {
                tools.append(RemoteTool(name: DeviceSessions.deleteFree, title: "Delete Free Device"))
            }
            let asking = await runner.askingTools()
            if server.simulatorNetwork != nil, tools.contains(where: { $0.name == "set_device_setting" }),
               !asking.contains("set_device_setting") {
                tools.append(RemoteTool(name: BrowserSimulatorNetwork.tool, title: "Simulator Network"))
                if BrowserSimulatorNetwork.mayRestartApps(tools: tools, asking: asking) {
                    tools.append(RemoteTool(name: BrowserSimulatorNetwork.appCapability, title: "Tell the App It Is Offline"))
                }
            }
            if offersAppUpload { tools.append(RemoteTool(name: BrowserAppUpload.capability, title: "Add Apps")) }
            if member != nil, server.deviceSessions != nil, await runner.allowsAppLogs() {
                tools.append(RemoteTool(name: BrowserLogWatch.tool, title: "Follow App Logs"))
            }
            if runner is any RemoteFlowRunner { tools.append(RemoteTool(name: "flow_step", title: "Replay Flow Step")) }
            link.send(.reply(requestId: requestID, result: .tools(tools: tools)))
        }
    }

    private func callTool(
        requestID: UInt32, deviceID: String, tool requested: String, argumentsJSON: String, grant: SessionAccessGrant?,
        captureAdmission: BrowserNetworkCapture.Admission?
    ) {
        let deletingFree = requested == DeviceSessions.deleteFree
        let tool = deletingFree ? "delete_simulator" : requested
        let link = self.link
        func refuse(_ code: RemoteErrorCode, _ message: String) {
            link.send(.reply(requestId: requestID, result: .failed(RemoteError(code: code, message: message))))
        }
        guard version >= 2, isBrowser else {
            return refuse(.unsupported, "Debugging tools are offered to a browser only.")
        }
        guard tool.utf8.count <= RemoteToolLimits.maxToolName,
              deviceID.utf8.count <= RemoteToolLimits.maxDeviceID
        else {
            return refuse(.failed, "The tool or device name is not valid.")
        }
        guard argumentsJSON.utf8.count <= RemoteToolLimits.maxArgumentsBytes else {
            return refuse(.failed, "The arguments are larger than \(RemoteToolLimits.maxArgumentsBytes / 1024) KB.")
        }
        // Older pages cannot distinguish two guests with the same ID. Keep their
        // read tools available, but require a fresh page before accepting a write.
        if tool == "save_review", version < 16 {
            return refuse(.unsupported, "Reload the browser page to submit a review.")
        }
        if tool == "flow_cancel" || tool == RemoteToolLimits.cancelControlSetup {
            struct Stop: Decodable { let requestId: UInt32 }
            guard let stop = try? JSONDecoder().decode(Stop.self, from: Data(argumentsJSON.utf8)) else {
                return refuse(.failed, "Specify the request to stop.")
            }
            let running = tool == "flow_cancel" ? replays[deviceID] : controlSetups[deviceID]
            if let running, running.request == stop.requestId { toolCalls[running.call]?.cancel() }
            link.send(.reply(requestId: requestID, result: .tool(RemoteToolLimits.reply(RemoteToolOutput(text: "{}")))))
            return
        }
        guard let runner = server.browserToolRunner else {
            return refuse(.unsupported, "Debugging tools in the browser are turned off on the Mac.")
        }
        if BrowserNetworkCapture.changesCapture(tool), captureAdmission == nil {
            return refuse(.unsupported, server.browserNetworkCaptureRefusal)
        }
        if tool == RemoteToolLimits.personRequests, RemoteToolLimits.isWait(argumentsJSON) {
            return waitForRequests(requestID, deviceID: deviceID, argumentsJSON: argumentsJSON, on: runner)
        }
        // Calls of this browser's closed pages count too: reloading does not lift the limit.
        guard toolCalls.count + server.outlivedCalls(of: clientID ?? "") < RemoteToolLimits.maxConcurrentCalls else {
            return refuse(.busy, "Too many tool calls are running; wait for one to finish.")
        }
        let call = RemoteToolCall(
            clientID: clientID ?? "", clientName: clientName ?? "Browser", deviceID: deviceID, tool: tool,
            argumentsJSON: argumentsJSON
        )
        let callID = UUID()
        let server = self.server
        let sessionID = id
        let registry = self.registry
        if tool == BrowserLogWatch.tool {
            guard let runner = runner as? any RemoteAppLogRunner,
                  let clientID, server.sessionPerson(forClient: clientID)?.memberID != nil,
                  let holds = server.deviceSessions, let permission = server.replayAccess,
                  let session = sessions[deviceID], session.device.id.rawValue == deviceID,
                  let request = try? JSONDecoder().decode(BrowserLogWatch.Request.self, from: Data(argumentsJSON.utf8)) else {
                return refuse(.unsupported, "Follow app logs on a running Fleet device.")
            }
            toolCalls[callID] = Task { [self] in
                do {
                    try await runner.validateLogDevice(deviceID)
                    guard await runner.allowsAppLogs(), holds.deviceScope(deviceID) == .full,
                          let access = await holds.currentAccess(sessionID, deviceID),
                          !self.closed, self.sessions[deviceID] === session else { throw CancellationError() }
                    var scoped = request
                    if scoped.bundleID != nil {
                        let permitted = await runner.allowsProcessTracking()
                        if !server.offersToBrowser("list_apps") || !permitted { scoped.bundleID = nil }
                    }
                    let text = try await logWatch.read(scoped, session: session, access: access, tools: permission)
                    guard await holds.currentAccess(sessionID, deviceID) === access, !self.closed,
                          self.sessions[deviceID] === session, !session.remoteAccessEnded, !Task.isCancelled else { throw CancellationError() }
                    var sent = false
                    access.whileValid {
                        permission.whileValid {
                            link.send(.reply(requestId: requestID, result: .tool(RemoteToolLimits.reply(RemoteToolOutput(text: text)))))
                            sent = true
                        }
                    }
                    if !sent { throw CancellationError() }
                } catch {
                    if !Task.isCancelled {
                        link.send(.reply(requestId: requestID, result: .failed(RemoteError(code: .failed, message: "App log access ended."))))
                    }
                }
                toolCallEnded(callID)
            }
            return
        }
        if tool == BrowserSimulatorNetwork.tool {
            guard let (network, permission) = server.simulatorNetwork, let sessions = server.deviceSessions,
                  !deviceID.isEmpty else {
                return refuse(.unsupported, "Simulator network control is not enabled on this Mac.")
            }
            toolCalls[callID] = Task { [weak self] in
                let result: ReplyResult
                do {
                    guard await runner.tools().contains(where: { $0.name == "set_device_setting" }),
                          !(await runner.askingTools()).contains("set_device_setting"),
                          sessions.deviceScope(deviceID) == .full,
                          let access = await sessions.currentAccess(sessionID, deviceID),
                          let session = await self?.sessions[deviceID], !Task.isCancelled else {
                        throw RemoteToolRefusal("Only the holder of a live simulator can change its network.")
                    }
                    try BrowserSimulatorNetwork.checkMayRestartApp(
                        call.argumentsJSON, tools: await runner.tools(), asking: await runner.askingTools())
                    let output = try await network.run(call, session: session, access: access, tools: permission)
                    result = .tool(RemoteToolLimits.reply(output))
                } catch let refusal as RemoteToolRefusal {
                    result = .failed(RemoteError(code: refusal.code, message: refusal.message))
                } catch {
                    result = .failed(RemoteError(code: .failed, message: error.localizedDescription))
                }
                if !Task.isCancelled { link.send(.reply(requestId: requestID, result: result)) }
                await self?.toolCallEnded(callID)
            }
            return
        }
        if tool == "flow_step" {
            guard !deviceID.isEmpty, let replay = runner as? any RemoteFlowRunner, let permission = server.replayAccess else {
                return refuse(.unsupported, "Flow replay needs a supported device.")
            }
            guard replays[deviceID] == nil else { return refuse(.busy, "A step is already running on this device.") }
            let preparing = argumentsJSON.wholeMatch(of: /[ \t\r\n]*\{[ \t\r\n]*"mode"[ \t\r\n]*:[ \t\r\n]*"prepare_network"[ \t\r\n]*\}[ \t\r\n]*/) != nil
            let keyboard = argumentsJSON.wholeMatch(of: /[ \t\r\n]*\{[ \t\r\n]*"mode"[ \t\r\n]*:[ \t\r\n]*"prepare_keyboard"[ \t\r\n]*\}[ \t\r\n]*/) != nil
            let session = sessions[deviceID]
            replays[deviceID] = (requestID, callID)
            let withdrawal = SessionWithdrawal()
            let task = Task { [weak self] in
                let holds = server.deviceSessions
                let access = await holds?.currentAccess(sessionID, deviceID)
                let permitted: @Sendable () -> Bool = {
                    permission.isValid && (access?.isValid ?? (holds == nil))
                }
                // The step belongs to the session: it is withdrawn when the session ends, and the
                // next holder waits for one that is acting on the device.
                var work: SessionWorkTicket?
                if let holds, let access {
                    work = await holds.beginWork(
                        on: deviceID, under: access, limit: RemoteToolLimits.askingTimeout, withdraw: withdrawal.withdraw
                    )
                }
                let result: ReplyResult
                do {
                    guard holds == nil || work != nil else { throw CancellationError() }
                    let text = try await withTimeout(RemoteToolLimits.askingTimeout, what: "Replay") {
                        try Task.checkCancellation()
                        guard permitted() else { throw CancellationError() }
                        if keyboard {
                            guard access != nil, server.deviceSessions?.deviceScope(deviceID) == .full,
                                  let session, session.device.id.rawValue == deviceID,
                                  session.device.kind == .simulator, session.device.state == .booted,
                                  session.device.platform == .iOS || session.device.platform == .iPadOS,
                                  await runner.allowsReplaySettings() else { throw CancellationError() }
                            try await Self.prepareKeyboard(session, permitted: permitted)
                            return #"{"status":"keyboard-ready"}"#
                        }
                        if preparing {
                            guard let access, server.deviceSessions?.deviceScope(deviceID) == .full else { throw CancellationError() }
                            if let recovery = await EmulatorNetworkRecovery.prepare(call, connection: sessionID, server: server, registry: registry) {
                                guard permitted() else { throw CancellationError() }
                                try await recovery.restore()
                            } else if let session, let (network, tools) = server.simulatorNetwork,
                                      await runner.tools().contains(where: { $0.name == "set_device_setting" }),
                                      !(await runner.askingTools()).contains("set_device_setting") {
                                try await network.prepareReplay(call, session: session, access: access, tools: tools)
                            } else {
                                throw RemoteToolRefusal("Network recovery is unavailable.")
                            }
                            return #"{"status":"network-ready"}"#
                        }
                        return try await replay.replay(call, permitted: permitted)
                    }
                    guard !Task.isCancelled, permitted() else { throw CancellationError() }
                    result = .tool(RemoteToolLimits.reply(RemoteToolOutput(text: text)))
                } catch {
                    result = .failed(RemoteError(code: .failed, message: "Replay stopped or the step was refused."))
                }
                if let holds, let work { await holds.endWork(work) }
                await self?.finishReplay(deviceID, result)
            }
            withdrawal.attach(task)
            toolCalls[callID] = task
            return
        }
        let settingUpControl = tool == RemoteToolLimits.setUpControl
        if settingUpControl {
            guard controlSetups[deviceID] == nil else { return refuse(.busy, "Control setup is already in progress on this device.") }
            controlSetups[deviceID] = (requestID, callID)
        }
        let withdrawal = SessionWithdrawal()
        let task = Task.detached { [weak self] in
            let result: ReplyResult
            do {
                guard await runner.tools().contains(where: { $0.name == tool }) else {
                    throw RemoteToolRefusal("\"\(tool.prefix(64))\" is not one of the tools a browser may call.")
                }
                // A tool that acts on the Mac is never handed a device; every other tool needs one.
                if await runner.hostTools().contains(tool) {
                    guard deviceID.isEmpty else {
                        throw RemoteToolRefusal("\(tool) acts on the Mac, not on a device: the call must name no device.")
                    }
                } else if deviceID.isEmpty {
                    throw RemoteToolRefusal("The tool or device name is not valid.")
                }
                let asks = await runner.askingTools().contains(tool)
                let limit = RemoteToolLimits.limit(for: tool, asks: asks, start: server.deviceSessions?.startLimit)
                var limited = call
                limited.limit = limit
                let request = limited
                // A restart or an erase turns the device on again: on a Mac that keeps sessions it
                // waits for its turn to start, as a boot does.
                let sessions = await Self.startsDevice(tool, deviceID, registry) ? server.deviceSessions : nil
                let recovery = sessions == nil ? nil : await EmulatorNetworkRecovery.prepare(
                    call, connection: sessionID, server: server, registry: registry
                )
                if let sessions, case .refused(let sentence) = await sessions.beginBrowserStart(deviceID, connection: sessionID, grant: grant) {
                    throw RemoteToolRefusal(sentence)
                }
                // The call belongs to the device session it was let in under. Checked again here,
                // just before the call reaches the device: the session may have ended while the
                // call waited. Its end withdraws the call, and the next holder waits for one that
                // already reached the device.
                let holds = deviceID.isEmpty ? nil : server.deviceSessions
                let work: SessionWorkTicket?
                if let holds, let grant {
                    work = await holds.beginWork(on: deviceID, under: grant, limit: limit, withdraw: withdrawal.withdraw)
                    if work == nil {
                        await sessions?.endBrowserStart(deviceID, connection: sessionID)
                        throw RemoteToolRefusal("The device session ended before the call could run.", code: .busy)
                    }
                } else {
                    work = nil
                }
                let output: RemoteToolOutput
                do {
                    output = try await withTimeout(limit, what: tool) {
                        if tool == "save_review" {
                            struct Target: Decodable { let device_registration: String }
                            guard let target = try? JSONDecoder().decode(Target.self, from: Data(argumentsJSON.utf8)),
                                  let current = await registry.reviewCheck(
                                    for: DeviceID(deviceID), registration: target.device_registration
                                  ), current() else {
                                throw RemoteToolRefusal("The device changed. Start the review again.")
                            }
                        }
                        return try await server.runBrowserTool(
                            request, session: sessionID, work: work, on: runner,
                            deletingFree: deletingFree, captureAdmission: captureAdmission
                        )
                    }
                    if !output.isError { try await recovery?.restore() }
                } catch {
                    if let holds, let work { await holds.endWork(work) }
                    await sessions?.endBrowserStart(deviceID, connection: sessionID)
                    throw error
                }
                if let holds, let work { await holds.endWork(work) }
                await sessions?.endBrowserStart(deviceID, connection: sessionID)
                result = .tool(RemoteToolLimits.reply(output))
                // A page asks for the lock state every few seconds while it shows the device.
                if tool != RemoteToolLimits.passcodeKeypad || output.isError {
                    server.log("tool: \(tool)\(output.isError ? " reported an error" : "")")
                }
            } catch where withdrawal.isWithdrawn {
                result = .failed(RemoteError(code: .failed, message: Self.withdrawn))
                server.log("tool: \(tool) withdrawn: the device session ended")
            } catch let refusal as RemoteToolRefusal {
                result = .failed(RemoteError(code: refusal.code, message: refusal.message))
                server.log("tool: \(tool) refused: \(refusal.message)")
            } catch is CancellationError {
                result = .failed(RemoteError(code: .failed, message: "The call was cancelled."))
            } catch {
                result = .failed(RemoteError(code: .failed, message: error.localizedDescription))
                server.log("tool: \(tool) failed: \(error.localizedDescription)")
            }
            // End the setup before answering so a retry can run immediately. The page
            // still needs the original reply after Cancel or a session withdrawal.
            await self?.toolCallEnded(callID, setupOn: settingUpControl ? deviceID : nil)
            if !Task.isCancelled || withdrawal.isWithdrawn || settingUpControl {
                link.send(.reply(requestId: requestID, result: result))
            }
            server.outlivedCallEnded(callID)
        }
        withdrawal.attach(task)
        toolCalls[callID] = task
        // The keypad's Touch ID prompt asks on behalf of the person at the page. Once the page is
        // gone, no finger at the Mac should unlock the device for it.
        if tool != RemoteToolLimits.passcodeKeypad { callsOutlivingConnection.insert(callID) }
    }

    private func waitForRequests(_ requestID: UInt32, deviceID: String, argumentsJSON: String, on runner: any RemoteToolRunner) {
        if let older = requestWait {
            older.task.cancel()
            link.send(.reply(requestId: older.request, result: .failed(RemoteError(code: .failed, message: "A newer call took over the wait."))))
        }
        let tool = RemoteToolLimits.personRequests
        let call = RemoteToolCall(
            clientID: clientID ?? "", clientName: clientName ?? "Browser", deviceID: deviceID, tool: tool, argumentsJSON: argumentsJSON
        )
        let id = UUID()
        let task = Task.detached { [weak self] in
            let result: ReplyResult
            do {
                guard deviceID.isEmpty, await runner.hostTools().contains(tool), await runner.tools().contains(where: { $0.name == tool }) else {
                    throw RemoteToolRefusal("\(tool) is not available on this Mac.")
                }
                let output = try await withTimeout(RemoteToolLimits.timeout, what: tool) { try await runner.call(call) }
                result = .tool(RemoteToolLimits.reply(output))
            } catch let refusal as RemoteToolRefusal {
                result = .failed(RemoteError(code: refusal.code, message: refusal.message))
            } catch {
                result = .failed(RemoteError(code: .failed, message: "The wait ended."))
            }
            await self?.requestWaitEnded(id, result)
        }
        requestWait = (id, requestID, task)
    }

    private func requestWaitEnded(_ id: UUID, _ result: ReplyResult) {
        guard let wait = requestWait, wait.id == id else { return }
        requestWait = nil
        // Browser tools may have been turned off on the Mac meanwhile.
        let isOff = server.browserToolRunner == nil
        link.send(.reply(requestId: wait.request, result: isOff
            ? .failed(RemoteError(code: .unsupported, message: "Debugging tools in the browser are turned off on the Mac.")) : result))
    }

    private static func prepareKeyboard(_ session: any DeviceSession, permitted: @Sendable () -> Bool) async throws {
        func check() throws {
            try Task.checkCancellation()
            guard permitted(), !session.remoteAccessEnded else { throw CancellationError() }
        }
        try check()
        if try await session.hasRecentKeyboard() {
            try check()
            try await session.resetRecentKeyboard()
            try check()
            guard try await !session.hasRecentKeyboard() else { throw RemoteToolRefusal("Check the simulator keyboard language.") }
        }
        try check()
    }

    private func toolCallEnded(_ id: UUID, setupOn deviceID: String? = nil) {
        if let deviceID, controlSetups[deviceID]?.call == id { controlSetups[deviceID] = nil }
        toolCalls[id] = nil
        callsOutlivingConnection.remove(id)
    }

    private func finishReplay(_ deviceID: String, _ result: ReplyResult) {
        guard let replay = replays.removeValue(forKey: deviceID), !closed else { return }
        toolCallEnded(replay.call)
        link.send(.reply(requestId: replay.request, result: result))
    }

    /// Whether a browser's `tool` call starts the device: booting one that is off, or restarting
    /// or erasing one that runs.
    private static func startsDevice(_ tool: String, _ deviceID: String, _ registry: DeviceRegistry) async -> Bool {
        guard ["boot_device", "restart_device", "erase_device"].contains(tool), !deviceID.isEmpty,
              let device = await registry.devices().first(where: { $0.id.rawValue == deviceID })
        else { return false }
        // Match tether-core's starts_device. The simulator backend can wait for
        // a shutdown to finish and then boot within this same tool request.
        if tool == "boot_device" { return device.state == .shutdown || device.state == .shuttingDown }
        return device.state == .booted
    }

    // MARK: Agents

    /// Sends a browser on version 6 or later the host's MCP server and its recent activity, then
    /// every change. The request has no reply: anyone else, or a host with no feed, gets nothing.
    private func subscribeAgents() {
        guard agentTask == nil, isBrowser, version >= 6, let feed = server.agentFeed else { return }
        let link = self.link
        let server = self.server
        let me = clientID.flatMap(AgentClient.id(fromCoreID:))
        agentTask = Task {
            // Before the snapshot, so a call made in between arrives as a change (the page
            // replaces an entry it has by id).
            let updates = feed.updates()
            // Calls from paired clients (this browser's debugging tools, another browser's) are
            // in the list but do not count as an agent driving the device.
            @Sendable func driving() -> [String] {
                feed.driving(excluding: Set(server.pairedClients.compactMap { AgentClient.id(fromCoreID: $0.id) }))
            }
            @Sendable func remote(_ activity: AgentActivity) -> RemoteActivity {
                AgentActivityFeed.remote(activity, byThisClient: me != nil && activity.client.id == me)
            }
            var sent = driving()
            link.send(.agents(RemoteAgents(
                server: feed.server, driving: sent, replaces: true,
                activity: feed.entries.map { remote($0.activity) }, setup: feed.setup
            )))
            for await change in updates {
                let now = driving()
                var activity: [RemoteActivity] = []
                switch change {
                case .activity(let changed): activity = [remote(changed)]
                case .status: break
                case .expired: guard now != sent else { continue }
                }
                sent = now
                link.send(.agents(RemoteAgents(server: feed.server, driving: now, replaces: false, activity: activity, setup: [])))
            }
        }
    }

    private func subscribeDevices() {
        guard deviceTask == nil else { return }
        let updates = registry.deviceUpdates()
        let registered = isBrowser && version >= 16
        let drawsDevices = isBrowser && version >= 17
        let registry = self.registry
        let link = self.link
        let server = self.server
        let sessions = server.deviceSessions
        deviceTask = Task { [weak self] in
            // A registry nobody started yet has an empty list; ask the backends once.
            if await registry.devices().isEmpty { _ = await registry.refresh() }
            // The devices, and on a Mac that keeps sessions the starts waiting for their turn:
            // the list is sent again when either changes.
            enum Change { case devices([DeviceDescriptor]), waits([String: StartWait]) }
            let (changes, continuation) = AsyncStream<Change>.makeStream()
            let relays = [
                Task {
                    for await devices in updates { continuation.yield(.devices(devices)) }
                    continuation.finish()
                },
                Task {
                    guard let sessions else { return }
                    for await waits in await sessions.startWaitUpdates() { continuation.yield(.waits(waits)) }
                },
            ]
            defer { relays.forEach { $0.cancel() } }
            var devices: [DeviceDescriptor]?
            var waits: [String: StartWait] = [:]
            var appearances: Set<RemoteDeviceAppearance> = []
            /// Goes out before the list, so the page draws a new device right from the start.
            func sendAppearances(of devices: [DeviceDescriptor]) {
                let current = Set(devices.compactMap(RemoteDeviceAppearance.init))
                guard drawsDevices, current != appearances else { return }
                appearances = current
                link.send(.deviceAppearances(devices: Array(current)))
            }
            for await change in changes {
                switch change {
                case .devices(let list): devices = list
                case .waits(let list): waits = list
                }
                guard var devices else { continue }
                if registered {
                    // Even a queued wait update must not combine an old row with a new guest.
                    let snapshot = await registry.reviewDevices()
                    devices = snapshot.map(\.device)
                    let ordered = await server.ordered(devices)
                    // A new row has no old registration to invalidate. Check the list
                    // too, and reconcile streams against the same list the page sees.
                    guard await registry.devices() == devices, !Task.isCancelled,
                          snapshot.allSatisfy({ $0.current() }) else { continue }
                    let rows = Dictionary(uniqueKeysWithValues: snapshot.map { ($0.device.id, $0) })
                    let inventory = ordered.compactMap { device -> RegisteredRemoteDevice? in
                        guard let row = rows[device.id], row.device == device else { return nil }
                        return RegisteredRemoteDevice(
                            device: RemoteDevice(row.device, waiting: waits[row.device.id.rawValue]),
                            registrationId: row.registration
                        )
                    }
                    sendAppearances(of: ordered)
                    link.send(.registeredDevices(devices: inventory))
                } else {
                    let ordered = await server.ordered(devices)
                    sendAppearances(of: ordered)
                    link.send(.devices(devices: ordered.map { RemoteDevice($0, waiting: waits[$0.id.rawValue]) }))
                }
                if case .devices = change { await self?.devicesChanged(devices) }
            }
        }
    }

    /// A session is only valid while its device stays booted, as in the registry and the Mac's
    /// mirror windows: once a device stops, its streams end and its session is let go, so the
    /// next stream after it starts again opens a new one.
    private func devicesChanged(_ devices: [DeviceDescriptor]) async {
        for deviceID in Array(sessions.keys) {
            let device = devices.first { $0.id.rawValue == deviceID }
            guard device?.isBooted != true else { continue }
            let reason = device.map { "\($0.name) is not running." } ?? "The device is no longer available."
            await retireClosedSession(deviceID, reason: reason)
        }
    }

    /// The registry can finish closing a session before a slow device list
    /// reaches the page. Retire the picture even if the device is gone.
    private func sessionClosed(_ deviceID: String) async {
        guard sessions[deviceID] != nil else { return }
        let reason: String
        if let device = await registry.devices().first(where: { $0.id.rawValue == deviceID }) {
            reason = device.isBooted
                ? "Tether reopened its connection to \(device.name). Try again to show it."
                : "\(device.name) is not running."
        } else {
            reason = "The device is no longer available."
        }
        await retireClosedSession(deviceID, reason: reason)
    }

    /// A close notification carries only an ID. A newer stream under that ID
    /// may have opened before we processed the notification.
    private func retireClosedSession(_ deviceID: String, reason: String) async {
        guard let previous = sessions[deviceID],
              await registry.registrationCheck(for: previous) == nil,
              sessions[deviceID] === previous else { return }
        sessions[deviceID] = nil
        await endStreams(of: deviceID, reason: reason)
    }

    /// Stops the device's streams and tells the client why.
    func endStreams(of deviceID: String, reason: String) async {
        // Detach the old streams before waiting. A replacement may start
        // during either the log reader shutdown or an encoder's stop.
        let ending = streams.filter { $0.value.deviceID == deviceID }
        for streamID in ending.keys {
            streams[streamID] = nil
            forgetAccess(of: streamID)
        }
        if microphone?.deviceID == deviceID { stopMicrophone() }
        if let replay = replays[deviceID] { toolCalls[replay.call]?.cancel() }
        await logWatch.stop(deviceID: deviceID)
        for (streamID, stream) in ending {
            await stream.stop()
            link.send(.streamEnded(streamId: streamID, reason: reason))
        }
    }

    /// Ends the stream when the session access it was let in with is revoked: the holder's when
    /// their session ends, changes hands or is no longer shown, a watcher's when someone else takes
    /// the agent's device or they may no longer watch it.
    private func watchAccess(_ grant: SessionAccessGrant, of streamID: UInt32) {
        let handler = UUID()
        streamAccess[streamID] = (grant, handler)
        grant.whenRevoked(handler) { [weak self, weak grant] in
            // Read now: a revocation stores its sentence before it runs this.
            let reason = grant?.revocationReason
            Task { await self?.accessEnded(of: streamID, reason: reason) }
        }
    }

    private func forgetAccess(of streamID: UInt32) {
        guard let access = streamAccess.removeValue(forKey: streamID) else { return }
        access.grant.removeHandler(access.handler)
    }

    /// The stream's access was revoked. `reason` is the sentence the revocation gave, the one
    /// `DeviceSessions` also tells the client through `endStreams` when it tells one: whichever
    /// of the two reaches the stream first, the client reads the same sentence.
    private func accessEnded(of streamID: UInt32, reason: String?) async {
        streamAccess[streamID] = nil
        guard let stream = streams.removeValue(forKey: streamID) else { return }
        if microphone?.streamID == streamID { stopMicrophone() }
        await stream.stop()
        if !closed {
            let name = sessions[stream.deviceID]?.device.name ?? "this device"
            link.send(.streamEnded(streamId: streamID, reason: reason ?? "You no longer have access to \(name)."))
        }
    }

    private func startBrowserStream(requestID: UInt32, request: StreamRequest, grant: SessionAccessGrant?) async {
        let id = request.deviceId
        // Bound work even when the caller sends more requests than a full canvas.
        if let previous = starting[id] {
            await previous.value
        } else if starting.count >= 9 {
            await starting.values.first?.value
        }
        guard !closed else { return }
        starting[id] = Task {
            defer { starting[id] = nil }
            await startStream(requestID: requestID, request: request, grant: grant)
        }
    }

    private func startStream(requestID: UInt32, request: StreamRequest, grant: SessionAccessGrant?) async {
        do {
            guard !closed else { return }
            guard server.allowsLiveView else { throw DeviceError.operationFailed("Live views are turned off on this Mac.") }
            guard grant?.isValid != false else { throw DeviceError.operationFailed("The device session ended.") }
            let codecs: [VideoCodec] = request.codecs.isEmpty ? [.h264] : request.codecs.filter {
                $0 == .h264 || (version >= 5 && $0 == .mjpeg)
            }
            guard let preferredCodec = codecs.first else {
                throw DeviceError.unsupported("any video format this device can decode")
            }
            let session = try await deviceSession(request.deviceId)
            guard !closed else { return }
            guard grant?.isValid != false else { throw DeviceError.operationFailed("The device session ended.") }
            guard let display = session.display else { throw DeviceError.unsupported("a live display") }
            let streamID = nextStreamID
            nextStreamID += 1
            // A client starting a stream of a device it already streams (the browser does, to
            // change the picture's size) gets the bitrate the running one found the link carries,
            // instead of starting low and climbing for half a minute.
            var startBitrate: UInt32?
            if let running = streams.values.first(where: { $0.deviceID == request.deviceId }) {
                startBitrate = await running.currentBitrate
            }
            let reportsFoldableModel = version >= 4 && isBrowser && StreamPipeline.isAppleFoldable(session.device)
            let fleetMember = clientID.flatMap { server.sessionPerson(forClient: $0)?.memberID }
            let videoSettings = fleetMember == nil ? server.browserVideo : server.browserVideo.forFleet()
            var ended: (@Sendable () -> Void)?
            if reportsFoldableModel {
                ended = { [weak self] in
                    Task { await self?.replacementEnded(streamID, of: request.deviceId) }
                }
            }
            let pipeline = StreamPipeline(
                streamID: streamID, deviceID: request.deviceId, session: session, display: display, link: link,
                maxFPS: Int(request.maxFps), maxLongSide: Int(request.maxLongSide),
                preferredCodec: preferredCodec, allowsMjpeg: codecs.contains(.mjpeg),
                reportsPosture: version >= 3,
                acknowledgesFrames: version >= 18,
                reportsFoldableModel: reportsFoldableModel,
                startBitrate: startBitrate,
                videoSettings: isBrowser ? videoSettings : nil,
                statisticsLog: server.logsStreamStatistics ? server.log : nil,
                liveCounts: liveCounts,
                access: grant,
                ended: ended
            )
            let info = try await pipeline.prepare()
            guard !closed else { await pipeline.stop(); return }
            guard !session.remoteAccessEnded else {
                await pipeline.stop()
                throw DeviceError.operationFailed("The Mac stopped sharing this device.")
            }
            if reportsFoldableModel {
                for stream in streams.values where stream.deviceID == request.deviceId {
                    await stream.retireFoldableModel(for: streamID)
                }
            }
            // Shutdown, a registry refresh or a reconnect may have retired this session
            // while the encoder was being prepared. Never publish a stream for it.
            guard let current = await registry.registrationCheck(for: session),
                  !closed, grant?.isValid != false, !session.remoteAccessEnded,
                  sessions[request.deviceId] === session, current() else {
                await pipeline.stop()
                throw DeviceError.operationFailed("The device's connection changed while starting the stream.")
            }
            streams[streamID] = pipeline
            if let grant { watchAccess(grant, of: streamID) }
            link.send(.reply(requestId: requestID, result: .streamStarted(info)))
            await pipeline.run()
            if server.microphones.enabled { await reportMicrophone(pipeline) }
        } catch {
            if !closed { link.send(.reply(requestId: requestID, result: .failed(RemoteError(error)))) }
        }
    }

    /// A stream that others of its device stood back for has ended, or never came to run. A browser that
    /// did not take it goes on with the one it has.
    private func replacementEnded(_ streamID: UInt32, of deviceID: String) async {
        for stream in streams.values where stream.deviceID == deviceID {
            await stream.replacementEnded(streamID)
        }
    }

    /// The registry's session for the device. It is asked every time rather than once per
    /// connection: after a restart, or the Mac's Reconnect, the registry holds a new session and
    /// the old one no longer shows or controls anything. Streams of a replaced session end.
    private func deviceSession(_ deviceID: String) async throws -> any DeviceSession {
        let session = try await registry.session(for: DeviceID(deviceID))
        guard !session.remoteAccessEnded else { throw DeviceError.operationFailed("The Mac stopped sharing this device.") }
        guard let current = await registry.registrationCheck(for: session), current(), !closed else {
            throw DeviceError.operationFailed("The device's connection changed.")
        }
        if let previous = sessions[deviceID], previous !== session {
            sessions[deviceID] = nil
            await endStreams(of: deviceID, reason: "The device's connection was replaced.")
            guard !closed, current(), !session.remoteAccessEnded else {
                throw DeviceError.operationFailed("The device's connection changed.")
            }
        }
        sessions[deviceID] = session
        return session
    }

    // MARK: Input, in order

    /// Never reacquire a hold for queued work. The same person may already have a new session.
    private func checkInput(_ grant: SessionAccessGrant?) throws {
        guard !closed, grant?.isValid != false else { throw DeviceError.operationFailed("The device session ended.") }
    }

    private func inputSession(_ deviceID: String, grant: SessionAccessGrant?) async throws -> any DeviceSession {
        try checkInput(grant)
        let session = try await deviceSession(deviceID)
        try checkInput(grant)
        return session
    }

    private func applyInput(_ message: ClientMessage, grant: SessionAccessGrant?) async {
        guard !closed else { return }
        switch message {
        case .stopStream(let streamID):
            streams[streamID] = nil
            forgetAccess(of: streamID)
        case .touches(let deviceID, let touches):
            let session: any DeviceSession
            do {
                session = try await inputSession(deviceID, grant: grant)
            } catch {
                refuse("touches", on: deviceID, error)
                return
            }
            await sendTouches(touches, to: session, deviceID: deviceID, size: session.display?.info.pointSize ?? .zero)
        case .foldableTouches(let streamID, let revision, let touches):
            guard let stream = streams[streamID], let size = await stream.touchSize(displayRevision: revision),
                  grant?.isValid != false, let session = sessions[stream.deviceID], let display = session.display, display === size.display
            else { return }
            await sendTouches(touches, to: session, deviceID: stream.deviceID, size: size.points)
        case .button(let deviceID, let button):
            PersonInput.shared.note(DeviceID(deviceID))
            for stream in streams.values where stream.deviceID == deviceID {
                await stream.didPressButton(button)
            }
            await attempt("button \(button)", on: deviceID) { try await self.inputSession(deviceID, grant: grant).pressButton(button.hardwareButton) }
        case .text(let deviceID, let text):
            PersonInput.shared.note(DeviceID(deviceID))
            await attempt("text of \(text.count) characters", on: deviceID) { try await self.inputSession(deviceID, grant: grant).typeText(text) }
        case .key(let deviceID, let key):
            let stroke = Keystroke(key: HIDKey(key.usage), modifiers: KeyModifiers(rawValue: key.modifiers))
            PersonInput.shared.note(DeviceID(deviceID))
            await attempt("key \(key.usage)", on: deviceID) { try await self.inputSession(deviceID, grant: grant).press(stroke) }
        case .setOrientation(let requestID, let deviceID, let orientation):
            PersonInput.shared.note(DeviceID(deviceID))
            do {
                try await inputSession(deviceID, grant: grant).setOrientation(orientation.deviceOrientation)
                link.send(.reply(requestId: requestID, result: .done))
            } catch {
                link.send(.reply(requestId: requestID, result: .failed(RemoteError(error))))
            }
        case .setPosture(let requestID, let deviceID, let target):
            link.send(.reply(requestId: requestID, result: await fold(deviceID, to: target, requestID: requestID, grant: grant)))
        case .screenshot(let requestID, let deviceID):
            do {
                let session = try await inputSession(deviceID, grant: grant)
                let orientation = session.orientation
                let png = try ScreenshotEncoding.uprightPNG(try await session.screenshot(), orientation: orientation)
                try checkInput(grant)
                guard !session.remoteAccessEnded else { throw DeviceError.operationFailed("The Mac stopped sharing this device.") }
                link.send(.reply(requestId: requestID, result: .screenshot(png: png, orientation: RemoteOrientation(orientation))))
            } catch {
                link.send(.reply(requestId: requestID, result: .failed(RemoteError(error))))
            }
        default:
            break
        }
    }

    /// Applies one fold in its turn and answers when the device is there, or at once when a
    /// newer request for the same device has taken its place: that one carries the hinge on, so
    /// the request it replaced is done as far as its sender is concerned.
    private func fold(_ deviceID: String, to target: RemoteFoldTarget, requestID: UInt32, grant: SessionAccessGrant?) async -> ReplyResult {
        guard newestFold[deviceID] == requestID else { return .done }
        let task = Task { try await foldDevice(deviceID, to: target, grant: grant) }
        runningFolds[deviceID] = task
        defer {
            runningFolds[deviceID] = nil
            if newestFold[deviceID] == requestID { newestFold[deviceID] = nil }
        }
        do {
            return try await task.value
        } catch {
            return task.isCancelled ? .done : .failed(RemoteError(error))
        }
    }

    private func foldDevice(_ deviceID: String, to target: RemoteFoldTarget, grant: SessionAccessGrant?) async throws -> ReplyResult {
        let session = try await inputSession(deviceID, grant: grant)
        guard session.capabilities.contains(.foldable) else {
            return .failed(RemoteError(code: .unsupported, message: "This device does not fold."))
        }
        let state = try await session.postureState()
        let request: FoldRequest
        let allowed: Bool
        switch target {
        case .posture(let posture):
            let preset = posture.devicePosture
            allowed = preset.presetAngle != nil && state.settable.contains(preset)
            request = .posture(preset)
        case .hingeAngle(let angle):
            guard angle.isFinite, DevicePosture.hingeRange.contains(angle) else {
                throw DeviceError.operationFailed("The hinge angle must be between 0° and 180°.")
            }
            allowed = state.angleSettable
            request = .hingeAngle(angle)
        }
        guard allowed else {
            return .failed(RemoteError(
                code: .unsupported, message: state.unsupportedReason ?? "This posture or hinge angle cannot be set."
            ))
        }
        for stream in streams.values where stream.deviceID == deviceID {
            await stream.willFold(to: target)
        }
        do {
            try checkInput(grant)
            PersonInput.shared.note(DeviceID(deviceID))
            try await session.fold(request)
        } catch {
            // Stopped for a newer fold: the shell and the posture are that fold's to settle.
            if Task.isCancelled { throw error }
            for stream in streams.values where stream.deviceID == deviceID {
                await stream.didFailFold()
                await stream.refreshFoldable()
            }
            throw error
        }
        for stream in streams.values where stream.deviceID == deviceID {
            await stream.didFinishFold()
            await stream.refreshFoldable()
        }
        return .done
    }

    private func sendTouches(_ touches: [RemoteTouch], to session: any DeviceSession, deviceID: String, size: CGSize) async {
        let multiTouch = session.capabilities.contains(.multiTouch)
        let points = touches
            .filter { (multiTouch || $0.finger == 0) && $0.x.isFinite && $0.y.isFinite }
            .map { touch in
                TouchPoint(
                    finger: Int(touch.finger),
                    phase: touch.phase.touchPhase,
                    location: CGPoint(
                        x: Double(min(max(touch.x, 0), 1)) * size.width,
                        y: Double(min(max(touch.y, 0), 1)) * size.height
                    )
                )
            }
        guard !points.isEmpty else { return }
        PersonInput.shared.note(points, on: DeviceID(deviceID))
        // A person's touches go out at once, never paced like a scripted stroke.
        await attempt(Self.describe(points), on: deviceID, quietly: points.allSatisfy { $0.phase == .moved }) {
            try await session.sendLiveTouches(points)
        }
    }

    private static func describe(_ points: [TouchPoint]) -> String {
        "touches " + points.map { "\($0.finger):\($0.phase) (\(Int($0.location.x)),\(Int($0.location.y)))" }.joined(separator: " ")
    }

    /// Where refused input is written for diagnosis: what was sent (never the text typed) and why
    /// the device refused it.
    static let inputLog = Logger(subsystem: Tether.identity.loggerSubsystem, category: "RemoteInput")

    /// Runs one input and logs it, and its failure, for diagnosis. Moves of a finger are only
    /// logged when they fail. `what` is built only when a line is written, so a quiet move that
    /// succeeds allocates nothing for the log. A failure is also told to the client, once for
    /// its reason (`refuse`).
    private func attempt(
        _ what: @autoclosure () -> String, on deviceID: String, quietly: Bool = false, _ body: () async throws -> Void
    ) async {
        do {
            try await body()
            if !quietly { server.log("input: \(what())") }
            refusedInput[deviceID] = nil
        } catch {
            refuse(what(), on: deviceID, error)
        }
    }

    /// Logs input the device refused and tells the client why, unless it was already told this
    /// reason since the device last took input. A client before version 8 has no message for it.
    func refuse(_ what: String, on deviceID: String, _ error: any Error) {
        let message = RemoteError(error).message
        server.log("input: \(what) failed: \(message)")
        guard refusedInput[deviceID] != message else { return }
        refusedInput[deviceID] = message
        Self.inputLog.error("A device refused \(what, privacy: .public): \(message, privacy: .public)")
        if version >= 8 {
            link.send(.inputRefused(deviceId: deviceID, message: message))
        }
    }
}
#endif
