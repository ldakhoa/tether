import Darwin

struct EmulatorListener {
    let processID: Int32
    let consolePort: Int

    static func unadvertised(excluding announced: Set<Int32>) -> [Self] {
        let size = proc_listpids(UInt32(PROC_UID_ONLY), getuid(), nil, 0)
        guard size > 0 else { return [] }
        var pids = [Int32](repeating: 0, count: Int(size) / MemoryLayout<Int32>.stride + 32)
        let filled = pids.withUnsafeMutableBytes {
            proc_listpids(UInt32(PROC_UID_ONLY), getuid(), $0.baseAddress, Int32($0.count))
        }
        guard filled > 0 else { return [] }
        var listeners: [Self] = []
        var name = [UInt8](repeating: 0, count: 64)
        for pid in pids.prefix(Int(filled) / MemoryLayout<Int32>.stride) where pid > 0 && !announced.contains(pid) {
            guard proc_name(pid, &name, UInt32(name.count)) > 0, name.starts(with: "qemu-system-".utf8) else { continue }
            let ports = listeningPorts(of: pid)
            for port in ports where ports.contains(port + 1) {
                listeners.append(Self(processID: pid, consolePort: port))
            }
        }
        return listeners
    }

    private static func listeningPorts(of pid: Int32) -> Set<Int> {
        let size = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, nil, 0)
        guard size > 0 else { return [] }
        var descriptors = [proc_fdinfo](repeating: proc_fdinfo(), count: Int(size) / MemoryLayout<proc_fdinfo>.stride + 16)
        let filled = descriptors.withUnsafeMutableBytes {
            proc_pidinfo(pid, PROC_PIDLISTFDS, 0, $0.baseAddress, Int32($0.count))
        }
        guard filled > 0 else { return [] }
        var ports: Set<Int> = []
        for descriptor in descriptors.prefix(Int(filled) / MemoryLayout<proc_fdinfo>.stride)
        where descriptor.proc_fdtype == UInt32(PROX_FDTYPE_SOCKET) {
            var info = socket_fdinfo()
            let length = Int32(MemoryLayout<socket_fdinfo>.size)
            guard proc_pidfdinfo(pid, descriptor.proc_fd, PROC_PIDFDSOCKETINFO, &info, length) == length,
                info.psi.soi_kind == Int32(SOCKINFO_TCP), info.psi.soi_proto.pri_tcp.tcpsi_state == Int32(TSI_S_LISTEN)
            else { continue }
            let raw = UInt16(truncatingIfNeeded: info.psi.soi_proto.pri_tcp.tcpsi_ini.insi_lport)
            ports.insert(Int(UInt16(bigEndian: raw)))
        }
        return ports
    }
}
