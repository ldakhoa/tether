import Darwin
import Foundation

/// A TCP socket on this Mac's loopback interface, as the process that has it sees it.
public struct LoopbackSocket: Equatable, Sendable {
    /// Whether it is on `::1` rather than `127.0.0.1`.
    public let ipv6: Bool
    public let localPort: UInt16
    /// The port at the other end, or nil for a socket that listens.
    public let remotePort: UInt16?

    public init(ipv6: Bool, localPort: UInt16, remotePort: UInt16?) {
        self.ipv6 = ipv6
        self.localPort = localPort
        self.remotePort = remotePort
    }
}

/// Tells which loopback sockets of this Mac belong to a simulator. Simulators share the Mac's
/// loopback interface, so a port number alone never says whose server or client it is.
public enum SimulatorSockets {
    /// Whether a process of simulator `device` has `socket` now. False when that is unknown.
    public static func owns(_ socket: LoopbackSocket, device: UUID, user: uid_t = getuid()) -> Bool {
        guard let root = SimulatorProcesses.resolve(device: device, user: user) else { return false }
        return owns(socket, root: root.process, processes: SimulatorProcesses.table(of: user).map(\.pid))
    }

    static func owns(
        _ socket: LoopbackSocket, root: ProcessIdentity, processes: [pid_t],
        process: (pid_t) -> ProcessIdentity? = SimulatorProcesses.process
    ) -> Bool {
        for pid in processes {
            guard let owner = process(pid),
                  SimulatorProcesses.root(above: pid, user: root.user, process: process) == root,
                  has(socket, pid: pid) else { continue }
            // The sockets were read by number: a second look says they were still this process's.
            if process(pid) == owner, SimulatorProcesses.root(above: pid, user: root.user, process: process) == root {
                return true
            }
        }
        return false
    }

    private static func has(_ socket: LoopbackSocket, pid: pid_t) -> Bool {
        let size = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, nil, 0)
        guard size > 0 else { return false }
        let stride = MemoryLayout<proc_fdinfo>.stride
        var files = [proc_fdinfo](repeating: proc_fdinfo(), count: Int(size) / stride + 16)
        let read = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, &files, Int32(files.count * stride))
        guard read > 0 else { return false }
        return files.prefix(Int(read) / stride).contains { file in
            guard file.proc_fdtype == UInt32(PROX_FDTYPE_SOCKET) else { return false }
            var information = socket_fdinfo()
            let count = Int32(MemoryLayout<socket_fdinfo>.size)
            guard proc_pidfdinfo(pid, file.proc_fd, PROC_PIDFDSOCKETINFO, &information, count) == count,
                  information.psi.soi_kind == Int32(SOCKINFO_TCP) else { return false }
            return matches(socket, information.psi.soi_proto.pri_tcp)
        }
    }

    static func matches(_ socket: LoopbackSocket, _ tcp: tcp_sockinfo) -> Bool {
        let ends = tcp.tcpsi_ini
        let family = UInt8(socket.ipv6 ? INI_IPV6 : INI_IPV4)
        guard ends.insi_vflag & family != 0, port(ends.insi_lport) == socket.localPort else { return false }
        let local = withUnsafeBytes(of: ends.insi_laddr) { Array($0) }
        guard let remotePort = socket.remotePort else {
            return tcp.tcpsi_state == TSI_S_LISTEN && (isLoopback(local, ipv6: socket.ipv6) || isAny(local, ipv6: socket.ipv6))
        }
        let remote = withUnsafeBytes(of: ends.insi_faddr) { Array($0) }
        return (TSI_S_ESTABLISHED...TSI_S_FIN_WAIT_2).contains(tcp.tcpsi_state) && port(ends.insi_fport) == remotePort
            && isLoopback(local, ipv6: socket.ipv6) && isLoopback(remote, ipv6: socket.ipv6)
    }

    /// Ports are kept in network byte order in the low half of an `Int32`.
    private static func port(_ value: Int32) -> UInt16 {
        UInt16(bigEndian: UInt16(truncatingIfNeeded: value))
    }

    /// The kernel keeps an IPv4 address in the last four of an address's sixteen bytes.
    private static func isLoopback(_ address: [UInt8], ipv6: Bool) -> Bool {
        ipv6 ? address == Array(repeating: 0, count: 15) + [1] : address.suffix(4) == [127, 0, 0, 1]
    }

    private static func isAny(_ address: [UInt8], ipv6: Bool) -> Bool {
        (ipv6 ? address[...] : address.suffix(4)).allSatisfy { $0 == 0 }
    }
}
