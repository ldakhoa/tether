import Foundation
import TetherCore
internal import TetherCoreFFI
import TetherRecording
import TetherRemoteHost

actor FlowVideos {
    private final class Clip {
        let token = UUID()
        let sessionID: UUID
        var discarding = false
        let device: String
        let folder: URL
        let recorder = SurfaceRecorder(options: { RecordingOptions(maximumFramesPerSecond: 24) })
        var file: URL { folder.appending(path: "flow.mp4") }
        var tasks: [Task<Void, Never>] = []
        var bytes: UInt64?
        var limited = false
        var offset: UInt64 = 0
        var stopping: Task<Bool, Never>?

        init(device: String, sessionID: UUID, root: URL) throws {
            self.sessionID = sessionID
            self.device = device
            folder = root.appending(path: "tether-flow-\(token.uuidString)", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        }

        deinit {
            for task in tasks { task.cancel() }
            if stopping == nil {
                Task { [recorder] in await recorder.stopAll() }
            }
            try? FileManager.default.removeItem(at: folder)
        }

        var size: UInt64 {
            let attributes = try? FileManager.default.attributesOfItem(atPath: file.path)
            return (attributes?[.size] as? NSNumber)?.uint64Value ?? 0
        }

        func finish() -> Task<Bool, Never> {
            if let stopping { return stopping }
            let target = file
            let task = Task { [recorder, device] in
                (try? await recorder.stopRecording(deviceID: DeviceID(device))) == target
            }
            stopping = task
            return task
        }
    }

    private let registry: DeviceRegistry
    private let sessions: DeviceSessions
    private let root: URL
    private let beforeDiscard: @Sendable () async -> Void
    private var requests: Set<String> = []
    private var clips: [String: Clip] = [:]

    init(
        registry: DeviceRegistry, sessions: DeviceSessions, root: URL = FileManager.default.temporaryDirectory,
        beforeDiscard: @escaping @Sendable () async -> Void = {}
    ) {
        self.beforeDiscard = beforeDiscard
        self.registry = registry
        self.sessions = sessions
        self.root = root
    }

    func discard(owner: String, token: UUID? = nil) async {
        if let token, clips[owner]?.token != token { return }
        guard let clip = clips[owner] else { return }
        // Another release or a device close can already be stopping this
        // clip. Leave it indexed until every path can join the same stop.
        clip.discarding = true
        for task in clip.tasks { task.cancel() }
        await beforeDiscard()
        _ = await clip.finish().value
        // A device close can precede the end of its hold. Clear only this
        // registration while the discarded clip still excludes a new Start.
        if clips[owner] === clip {
            await sessions.forgetFlowVideo(on: clip.device, sessionID: clip.sessionID, token: clip.token)
            if clips[owner] === clip { clips[owner] = nil }
        }
    }

    func handle(device: String, owner: String, request: FfiFlowVideoRequest) async -> FfiFlowVideoResult {
        guard requests.insert(owner).inserted else { return .unavailable }
        defer { requests.remove(owner) }
        let previous = clips[owner]
        if let previous, previous.device != device || previous.discarding { return .unavailable }
        guard let state = await sessions.state(of: device), state.holder == .agent(name: owner),
              previous == nil || previous?.sessionID == state.sessionID,
              let finish = await sessions.beginFlowVideoWork(on: device, owner: owner, sessionID: state.sessionID)
        else { return .unavailable }
        guard clips[owner] === previous, previous?.discarding != true else {
            _ = await finish(.unchanged)
            return .unavailable
        }

        let result: FfiFlowVideoResult
        let change: AgentWorkChange
        if request == .start {
            if let previous {
                guard previous.bytes != nil else {
                    _ = await finish(.unchanged)
                    return .unavailable
                }
                await discard(owner: owner, token: previous.token)
            }
            guard let started = await start(device, owner, sessionID: state.sessionID) else {
                _ = await finish(.unchanged)
                return .unavailable
            }
            let token = started.token
            let recorder = started.recorder
            change = .started(kind: "flowVideo-" + token.uuidString) { [weak self] in
                if let self { await self.discard(owner: owner, token: token) }
                else { await recorder.stopAll() }
            }
            result = .started
        } else if let previous {
            result = await transfer(request, clip: previous, owner: owner)
            change = clips[owner] === previous ? .unchanged : .stopped(kind: "flowVideo-" + previous.token.uuidString)
        } else {
            _ = await finish(.unchanged)
            return .unavailable
        }
        // A late Start registers with the draining session. Never return
        // bytes or advertise success once the original grant has ended.
        guard await finish(change), !Task.isCancelled else { return .unavailable }
        if result == .started, clips[owner]?.discarding != false { return .unavailable }
        return result
    }

    private func transfer(_ request: FfiFlowVideoRequest, clip: Clip, owner: String) async -> FfiFlowVideoResult {
        switch request {
        case .start: return .unavailable
        case .stop:
            guard await clip.finish().value, !clip.discarding, clips[owner] === clip else {
                await discard(owner: owner, token: clip.token)
                return .unavailable
            }
            let size = clip.size
            guard (8...100 * 1024 * 1024).contains(size) else {
                await discard(owner: owner, token: clip.token)
                return .unavailable
            }
            clip.bytes = size
            return .finished(bytes: size, limited: clip.limited)
        case .read(let offset, let limit):
            guard let bytes = clip.bytes, offset == clip.offset, offset < bytes, (1...2 * 1024 * 1024).contains(limit),
                  let file = try? FileHandle(forReadingFrom: clip.file) else { return .unavailable }
            defer { try? file.close() }
            let length = Int(min(limit, bytes - offset))
            do {
                try file.seek(toOffset: offset)
                guard let data = try file.read(upToCount: length), data.count == length,
                      !clip.discarding, clips[owner] === clip, clip.offset == offset else { return .unavailable }
                clip.offset += UInt64(length)
                if clip.offset == bytes { clips[owner] = nil }
                return .chunk(data: data)
            } catch {
                await discard(owner: owner, token: clip.token)
                return .unavailable
            }
        }
    }

    private func start(_ device: String, _ owner: String, sessionID: UUID) async -> Clip? {
        let id = DeviceID(device)
        let closings = registry.sessionClosings()
        // Asked only here: a video that has begun goes on when the disk fills.
        guard registry.disk?.shortage() == nil else { return nil }
        guard clips[owner] == nil, let descriptor = await registry.devices().first(where: { $0.id == id }),
              descriptor.isBooted,
              let session = try? await registry.session(for: id), session.device.id == id,
              session.device.kind == descriptor.kind, await sessions.state(of: device)?.sessionID == sessionID,
              !Task.isCancelled, clips[owner] == nil,
              let clip = try? Clip(device: device, sessionID: sessionID, root: root) else { return nil }
        clips[owner] = clip
        let token = clip.token
        // Device close is independent of the grant. The session cleanup
        // itself uses the work ticket, not a coalescing updates stream.
        clip.tasks.append(Task { [weak self] in
            for await closed in closings where closed == id {
                if !Task.isCancelled { await self?.discard(owner: owner, token: token) }
                return
            }
        })
        do {
            try await clip.recorder.startRecording(of: session, to: clip.file)
        } catch {
            if clips[owner] === clip { clips[owner] = nil }
            return nil
        }
        guard !clip.discarding, clips[owner] === clip else {
            _ = try? await clip.recorder.stopRecording(deviceID: id)
            if clips[owner] === clip { clips[owner] = nil }
            return nil
        }
        clip.tasks.append(Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .milliseconds(250)) } catch { return }
                guard await self?.checkLimit(owner, token: token) == true else { return }
            }
        })
        return clip
    }

    private func checkLimit(_ owner: String, token: UUID) -> Bool {
        guard let clip = clips[owner], clip.token == token, clip.stopping == nil else { return false }
        guard clip.size >= 94 * 1024 * 1024 else { return true }
        clip.limited = true
        _ = clip.finish()
        return false
    }
}
