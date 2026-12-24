import Foundation
internal import TetherCoreFFI

/// What this Mac knows about the ports of its virtual devices, which the ports of a held device
/// need: whose a loopback socket is, and how to reach an emulator's adb daemon. The Rust core
/// makes every connection and decides from these answers what may pass.
public protocol DevicePorts: Sendable {
    /// Whether a process of simulator `id` has this loopback socket now: one that listens on
    /// `localPort`, or the end of a connection from `localPort` to `remotePort`. False when that
    /// is unknown.
    func simulator(_ id: String, owns localPort: UInt16, to remotePort: UInt16?, ipv6: Bool) async -> Bool

    /// Whether Tether or another tool of this Mac needs loopback port `port`, also while nothing
    /// listens on it. Answers at once.
    func reserves(_ port: UInt16) -> Bool

    /// The loopback port the adb daemon of emulator `id` answers on, while it runs.
    func adbPort(of id: String) async -> UInt16?

    /// The daemon's `token` signed with the adb key that emulator `id` trusts.
    func adbSign(_ token: Data, for id: String) async -> Data?
}

final class DevicePortsBridge: FfiDevicePorts {
    private let ports: any DevicePorts

    init(_ ports: any DevicePorts) { self.ports = ports }

    func simulatorOwns(device: String, socket: FfiLoopbackSocket) async -> Bool {
        await ports.simulator(device, owns: socket.localPort, to: socket.remotePort, ipv6: socket.ipv6)
    }

    func reservesPort(port: UInt16) -> Bool { ports.reserves(port) }

    func adbPort(device: String) async -> UInt16? { await ports.adbPort(of: device) }

    func adbSign(device: String, token: Data) async -> Data? { await ports.adbSign(token, for: device) }
}
