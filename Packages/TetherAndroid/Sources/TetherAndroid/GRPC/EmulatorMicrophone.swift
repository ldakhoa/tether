import Foundation
import Synchronization
import TetherCore

struct GRPCUploadWindow {
    private var connection = 65535
    private var initial = 65535
    private var stream = 65535

    mutating func resize(_ size: Int) {
        stream += size - initial
        initial = size
    }

    mutating func update(streamID: UInt32, credit: Int) {
        if streamID == 0 { connection = min(Int(Int32.max), connection + credit) }
        if streamID == 1 { stream = min(Int(Int32.max), stream + credit) }
    }

    mutating func consume(_ count: Int) -> Bool {
        guard count > 0, count <= connection, count <= stream else { return false }
        connection -= count
        stream -= count
        return true
    }
}

extension AndroidSession: DeviceMicrophoneProvider {
    public var supportsMicrophone: Bool { device.kind == .emulator && controller?.client.isClosed == false }

    public func openMicrophone() async throws -> any DeviceMicrophone {
        guard supportsMicrophone, let controller else { throw DeviceError.unsupported("emulator microphone") }
        return try await runBlocking { try EmulatorMicrophone(parent: controller.client) }
    }
}

final class EmulatorMicrophone: DeviceMicrophone {
    private struct State {
        var stopped = false
        var queued = 0
        var lastWrite = ContinuousClock.now
    }
    private let state = Mutex(State())
    private let parent: GRPCClient
    private let client: GRPCClient
    private let queue = DispatchQueue(label: "dev.tether.android.microphone")

    init(parent: GRPCClient) throws {
        self.parent = parent
        client = try parent.dedicatedClient()
        do {
            try client.startUpload("injectAudio") { [weak self] in self?.stop() }
            _ = try client.upload(Self.packet(Data(count: MicrophonePCM.bytes)))
        } catch {
            client.close()
            throw error
        }
    }

    deinit { stop() }

    static func packet(_ pcm: Data) -> Data {
        var writer = ProtoWriter()
        writer.message(1) { format in
            format.int(1, MicrophonePCM.rate)
            format.int(3, 1)
            format.int(4, 1)
        }
        writer.varint(2, UInt64(Date().timeIntervalSince1970 * 1_000_000))
        writer.bytes(3, pcm)
        return writer.data
    }

    func offer(_ pcm16LittleEndian: Data) -> Bool {
        guard pcm16LittleEndian.count == MicrophonePCM.bytes, !parent.isClosed, !client.isClosed else { return false }
        let now = ContinuousClock.now
        return state.withLock { state in
            guard !state.stopped, now - state.lastWrite < .seconds(2) else { return false }
            guard state.queued < 3 else { return true }
            state.queued += 1
            queue.async { [weak self] in self?.send(pcm16LittleEndian, queuedAt: now) }
            return true
        }
    }

    private func send(_ data: Data, queuedAt: ContinuousClock.Instant) {
        defer { state.withLock { $0.queued -= 1 } }
        guard !parent.isClosed, !state.withLock({ $0.stopped }), ContinuousClock.now - queuedAt < .milliseconds(80) else { return }
        do {
            if try client.upload(Self.packet(data)) { state.withLock { $0.lastWrite = .now } }
        } catch {
            stop()
        }
    }

    func stop() {
        let shouldStop = state.withLock { state in
            defer { state.stopped = true }
            return !state.stopped
        }
        if shouldStop { queue.async { [client] in client.finishUpload() } }
    }
}
