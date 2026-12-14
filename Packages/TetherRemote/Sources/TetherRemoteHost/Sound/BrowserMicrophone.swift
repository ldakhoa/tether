#if os(macOS)
import Foundation
import Synchronization
import TetherCore
import TetherRemoteKit

final class BrowserMicrophones: Sendable {
    private struct State {
        var enabled: Bool
        var active: [String: BrowserMicrophone] = [:]
    }

    private let state: Mutex<State>

    init(enabled: Bool) { state = Mutex(State(enabled: enabled)) }

    var enabled: Bool { state.withLock { $0.enabled } }

    func setEnabled(_ enabled: Bool) -> Bool {
        state.withLock { state in
            guard state.enabled != enabled else { return false }
            state.enabled = enabled
            if !enabled {
                for microphone in state.active.values { microphone.stop() }
                state.active.removeAll()
            }
            return true
        }
    }

    func reserve(_ microphone: BrowserMicrophone) -> Bool {
        state.withLock { state in
            guard state.enabled, state.active[microphone.deviceID] == nil else { return false }
            state.active[microphone.deviceID] = microphone
            return true
        }
    }

    func release(_ microphone: BrowserMicrophone) {
        microphone.stop()
        state.withLock { state in
            if state.active[microphone.deviceID] === microphone { state.active[microphone.deviceID] = nil }
        }
    }

    func stopAll() {
        state.withLock { state in
            for microphone in state.active.values { microphone.stop() }
            state.active.removeAll()
        }
    }
}

final class BrowserMicrophone: Sendable {
    let deviceID: String
    let streamID: UInt32
    let id: UInt32
    private let access: SessionAccessGrant
    private struct State {
        var stopped = false
        var sink: (any DeviceMicrophone)?
        var lastPacket = ContinuousClock.now
        var nextPacket = ContinuousClock.now
    }
    private let state = Mutex(State())

    init(deviceID: String, streamID: UInt32, id: UInt32, access: SessionAccessGrant) {
        self.deviceID = deviceID
        self.streamID = streamID
        self.id = id
        self.access = access
    }

    func install(_ sink: any DeviceMicrophone) -> Bool {
        let installed = state.withLock { state in
            guard !state.stopped, state.sink == nil, access.isValid else { return false }
            state.sink = sink
            state.lastPacket = .now
            return true
        }
        if !installed { sink.stop() }
        return installed
    }

    func offer(_ data: Data, now: ContinuousClock.Instant = .now) -> Bool {
        guard data.count == MicrophonePCM.bytes else { return false }
        return state.withLock { state in
            guard !state.stopped, let sink = state.sink else { return false }
            var accepted = false
            access.whileValid {
                if state.nextPacket > now + .milliseconds(60) {
                    accepted = true
                } else {
                    state.nextPacket = max(state.nextPacket, now) + .milliseconds(20)
                    state.lastPacket = now
                    accepted = sink.offer(data)
                }
            }
            return accepted
        }
    }

    func expired(at now: ContinuousClock.Instant = .now) -> Bool {
        state.withLock { $0.stopped || !access.isValid || now - $0.lastPacket > .seconds(3) }
    }

    func stop() {
        let sink = state.withLock { state in
            state.stopped = true
            defer { state.sink = nil }
            return state.sink
        }
        sink?.stop()
    }
}

extension HostClientSession {
    func reportMicrophone(_ stream: StreamPipeline) async {
        guard version >= 12, isBrowser, clientID != nil, await stream.microphoneProvider != nil,
              streams[stream.streamID] === stream, !isClosed else { return }
        let full = server.deviceSessions?.deviceScope(stream.deviceID) ?? .full
        link.send(.microphoneAvailable(streamId: stream.streamID, available: full == .full && server.microphones.enabled))
    }

    func microphonePermissionChanged() async {
        if microphone?.expired() == true { stopMicrophone() }
        for stream in streams.values { await reportMicrophone(stream) }
    }

    func setMicrophone(streamID: UInt32, microphoneID: UInt32, active: Bool) async {
        guard !isClosed, version >= 12 else { return }
        if !active {
            if microphone?.id == microphoneID, microphone?.streamID == streamID { stopMicrophone() }
            return
        }
        guard microphoneID > lastMicrophoneID else { return }
        lastMicrophoneID = microphoneID
        let refusal = HostMessage.microphoneState(microphoneId: microphoneID, active: false,
            reason: "The microphone is unavailable. Check that this mirror is open, you control it and the Mac allows browser microphones.")
        guard isBrowser, clientID != nil, microphone == nil, server.microphones.enabled,
              let stream = streams[streamID], let provider = await stream.microphoneProvider else {
            link.send(refusal)
            return
        }
        let access: SessionAccessGrant
        if let sessions = server.deviceSessions {
            guard sessions.deviceScope(stream.deviceID) == .full, let current = await sessions.currentAccess(id, stream.deviceID) else {
                link.send(refusal)
                return
            }
            access = current
        } else {
            access = SessionAccessGrant()
        }
        let input = BrowserMicrophone(deviceID: stream.deviceID, streamID: streamID, id: microphoneID, access: access)
        guard !isClosed, streams[streamID] === stream, access.isValid, server.microphones.reserve(input) else {
            link.send(refusal)
            return
        }
        microphone = input
        microphoneStart = Task { [weak self] in
            let sink = try? await provider.openMicrophone()
            guard let self else { sink?.stop(); return }
            await self.microphoneOpened(input, sink: sink)
        }
        microphoneWatch = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .seconds(1)) } catch { return }
                if input.expired() {
                    await self?.microphoneExpired(input)
                    return
                }
            }
        }
    }

    private func microphoneOpened(_ input: BrowserMicrophone, sink: (any DeviceMicrophone)?) {
        guard microphone === input else { sink?.stop(); return }
        microphoneStart = nil
        guard let sink, input.install(sink) else {
            stopMicrophone(reason: "Couldn’t open the device microphone. Check its audio route and close other microphone sessions.")
            return
        }
        link.send(.microphoneState(microphoneId: input.id, active: true, reason: ""))
    }

    private func microphoneExpired(_ input: BrowserMicrophone) {
        if microphone === input { stopMicrophone(reason: "The microphone connection ended.") }
    }

    func receiveMicrophonePacket(_ microphoneID: UInt32, data: Data) {
        guard let microphone, microphone.id == microphoneID else { return }
        if !microphone.offer(data) { stopMicrophone(reason: "The device stopped accepting microphone audio.") }
    }

    func stopMicrophone(reason: String = "") {
        guard let microphone else { return }
        self.microphone = nil
        microphoneStart?.cancel()
        microphoneStart = nil
        microphoneWatch?.cancel()
        microphoneWatch = nil
        server.microphones.release(microphone)
        if !isClosed { link.send(.microphoneState(microphoneId: microphone.id, active: false, reason: reason)) }
    }
}
#endif
