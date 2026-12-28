import Foundation
import SimulatorOwner
import Synchronization
import TetherAndroid
import TetherCore
import TetherHubLink

/// Answers what a fleet link asks about the ports of this Mac's simulators and emulators, from
/// the process table, the emulators' announcements and their adb keys.
public struct HostPorts: DevicePorts {
    /// Who has a socket: asked for every connection, so a burst of them waits its turn here.
    private static let sockets = BlockingReads(name: "tether.device-ports.sockets", atOnce: 4)
    /// Where an emulator's adb daemon is and how to sign in, which must not wait for that burst:
    /// closing the ports of a hold needs it.
    private static let emulators = BlockingReads(name: "tether.device-ports.emulators", atOnce: 4)

    public init() {}

    public func simulator(_ id: String, owns localPort: UInt16, to remotePort: UInt16?, ipv6: Bool) async -> Bool {
        guard let device = UUID(uuidString: id) else { return false }
        let socket = LoopbackSocket(ipv6: ipv6, localPort: localPort, remotePort: remotePort)
        return await Self.sockets.read { SimulatorSockets.owns(socket, device: device) } ?? false
    }

    public func reserves(_ port: UInt16) -> Bool {
        AndroidToolPorts.include(port)
            || [TetherIdentity.release, .nightly, .debug].contains { $0.remotePorts.contains(port) }
    }

    public func adbPort(of id: String) async -> UInt16? {
        await Self.emulators.read { EmulatorAdb.port(of: DeviceID(id)) } ?? nil
    }

    public func adbSign(_ token: Data, for id: String) async -> Data? {
        await Self.emulators.read { EmulatorAdb.sign(token: token, for: DeviceID(id)) } ?? nil
    }
}

/// Reads that block, such as those of other processes, kept off the threads async code runs on.
struct BlockingReads: Sendable {
    private let queue: OperationQueue

    init(name: String, atOnce: Int) {
        queue = OperationQueue()
        queue.name = name
        queue.maxConcurrentOperationCount = atOnce
        queue.qualityOfService = .userInitiated
    }

    /// The result of `value` once its turn came. Nil, without a read, when the caller's task was
    /// cancelled before that.
    func read<Value: Sendable>(_ value: @escaping @Sendable () -> Value) async -> Value? {
        let caller = Caller()
        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                queue.addOperation { continuation.resume(returning: caller.hasLeft ? nil : value()) }
            }
        } onCancel: {
            caller.leave()
        }
    }

    private final class Caller: Sendable {
        private let left = Mutex(false)

        var hasLeft: Bool { left.withLock { $0 } }

        func leave() { left.withLock { $0 = true } }
    }
}
