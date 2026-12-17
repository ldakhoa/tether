import Foundation
import TetherCore
internal import TetherCoreFFI
import TetherRecording
import TetherRemoteHost

actor FlowVideos {
    private final class Clip {
        let token = UUID()
        let device: String
        let folder: URL
        let recorder = SurfaceRecorder(options: { RecordingOptions(maximumFramesPerSecond: 24) })
        var file: URL { folder.appending(path: "flow.mp4") }
        var tasks: [Task<Void, Never>] = []
        var bytes: UInt64?
        var limited = false
        var offset: UInt64 = 0
        var stopping: Task<Bool, Never>?

        init(device: String, root: URL) throws {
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
    private var clips: [String: Clip] = [:]

    init(registry: DeviceRegistry, sessions: DeviceSessions, root: URL = FileManager.default.temporaryDirectory) {
        self.registry = registry
        self.sessions = sessions
        self.root = root
    }

    func discard(owner: String, token: UUID? = nil) async {
        if let token, clips[owner]?.token != token { return }
        guard let clip = clips.removeValue(forKey: owner) else { return }
        for task in clip.tasks { task.cancel() }
        _ = await clip.finish().value
    }

    private func holds(_ device: String, _ owner: String) async -> Bool {
        let state = await sessions.state(of: device)
        return !Task.isCancelled && state?.holder == .agent(name: owner)
    }

    func handle(device: String, owner: String, request: FfiFlowVideoRequest) async -> FfiFlowVideoResult {
        let previous = clips[owner]
        if let previous, previous.device != device { return .unavailable }
        guard await holds(device, owner) else {
            if let previous { await discard(owner: owner, token: previous.token) }
            return .unavailable
        }
        guard clips[owner] === previous else { return .unavailable }
        if request == .start {
            if let previous, previous.bytes != nil { clips[owner] = nil }
            return await start(device, owner)
        }
        guard let clip = previous else { return .unavailable }
        switch request {
        case .start: return .unavailable
        case .stop:
            guard await clip.finish().value, await holds(device, owner), clips[owner] === clip else {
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
                      await holds(device, owner), clips[owner] === clip, clip.offset == offset else { return .unavailable }
                clip.offset += UInt64(length)
                if clip.offset == bytes { clips[owner] = nil }
                return .chunk(data: data)
            } catch {
                await discard(owner: owner, token: clip.token)
                return .unavailable
            }
        }
    }

    private func start(_ device: String, _ owner: String) async -> FfiFlowVideoResult {
        let id = DeviceID(device)
        let closings = registry.sessionClosings()
        guard clips[owner] == nil, let descriptor = await registry.devices().first(where: { $0.id == id }),
              descriptor.isBooted, descriptor.kind == .simulator || descriptor.kind == .emulator,
              let session = try? await registry.session(for: id), session.device.id == id,
              session.device.kind == descriptor.kind, await holds(device, owner), clips[owner] == nil,
              let clip = try? Clip(device: device, root: root) else { return .unavailable }
        clips[owner] = clip
        let token = clip.token
        let changes = await sessions.updates()
        guard clips[owner] === clip else { return .unavailable }
        clip.tasks.append(Task { [weak self] in
            for await states in changes {
                if !states.contains(where: { $0.deviceID == device && $0.holder == .agent(name: owner) }) {
                    if !Task.isCancelled { await self?.discard(owner: owner, token: token) }
                    return
                }
            }
        })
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
            return .unavailable
        }
        guard await holds(device, owner), clips[owner] === clip else {
            _ = try? await clip.recorder.stopRecording(deviceID: id)
            if clips[owner] === clip { clips[owner] = nil }
            return .unavailable
        }
        clip.tasks.append(Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .milliseconds(250)) } catch { return }
                guard await self?.checkLimit(owner, token: token) == true else { return }
            }
        })
        return .started
    }

    private func checkLimit(_ owner: String, token: UUID) -> Bool {
        guard let clip = clips[owner], clip.token == token, clip.stopping == nil else { return false }
        guard clip.size >= 94 * 1024 * 1024 else { return true }
        clip.limited = true
        _ = clip.finish()
        return false
    }
}
