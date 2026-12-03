import Darwin
import Foundation

/// A process listening on a Lookin port, before anyone has talked to it.
public struct LookinListener: Hashable, Sendable {
    public var port: UInt16
    public var processID: Int32
    /// The process's executable.
    public var executablePath: String
    /// The simulator the process runs in, from its path (`…/CoreSimulator/Devices/<UDID>/…`).
    public var simulatorUDID: String?
    public var bundleIdentifier: String?
    public var bundleName: String?

    public init(
        port: UInt16, processID: Int32, executablePath: String, simulatorUDID: String? = nil,
        bundleIdentifier: String? = nil, bundleName: String? = nil
    ) {
        self.port = port
        self.processID = processID
        self.executablePath = executablePath
        self.simulatorUDID = simulatorUDID
        self.bundleIdentifier = bundleIdentifier
        self.bundleName = bundleName
    }
}

/// Finds who listens on the Lookin ports. Simulator apps are processes on this Mac, so their
/// listening sockets and executables are visible to the same user; that tells apart the
/// simulators sharing the port range, and nothing is sent to an app that is not asked about.
public protocol LookinListenerScanner: Sendable {
    func listeners(on ports: ClosedRange<UInt16>) -> [LookinListener]
}

/// The default scanner, over libproc.
public struct ProcessListenerScanner: LookinListenerScanner {
    public init() {}

    public func listeners(on ports: ClosedRange<UInt16>) -> [LookinListener] {
        var result: [LookinListener] = []
        for pid in Self.allProcessIDs() {
            guard let path = Self.executablePath(pid), let udid = Self.simulatorUDID(inPath: path) else { continue }
            for port in Self.servingPorts(pid) where ports.contains(port) {
                let bundle = Self.bundle(containing: path)
                result.append(
                    LookinListener(
                        port: port, processID: pid, executablePath: path, simulatorUDID: udid,
                        bundleIdentifier: bundle?.identifier, bundleName: bundle?.name))
            }
        }
        return result.sorted { $0.port < $1.port }
    }

    static func allProcessIDs() -> [Int32] {
        let count = proc_listallpids(nil, 0)
        guard count > 0 else { return [] }
        var pids = [Int32](repeating: 0, count: Int(count) + 64)
        let filled = pids.withUnsafeMutableBytes { proc_listallpids($0.baseAddress, Int32($0.count)) }
        return filled > 0 ? Array(pids.prefix(Int(filled))).filter { $0 > 0 } : []
    }

    static func executablePath(_ pid: Int32) -> String? {
        var buffer = [CChar](repeating: 0, count: 4 * Int(MAXPATHLEN))
        let length = proc_pidpath(pid, &buffer, UInt32(buffer.count))
        guard length > 0 else { return nil }
        return String(decoding: buffer.prefix(Int(length)).map { UInt8(bitPattern: $0) }, as: UTF8.self)
    }

    /// `…/CoreSimulator/Devices/<UDID>/data/…` → `<UDID>`.
    public static func simulatorUDID(inPath path: String) -> String? {
        let components = path.split(separator: "/")
        guard let index = components.firstIndex(of: "Devices"), index > 0,
            components[index - 1] == "CoreSimulator", index + 1 < components.count
        else { return nil }
        let candidate = String(components[index + 1])
        return UUID(uuidString: candidate) != nil ? candidate : nil
    }

    /// TCP ports `pid` serves on: those it listens on, and those of connections it accepted.
    /// LookinServer stops listening while a client is connected (Peertalk cancels the listening
    /// channel on accept), so an app this client is talking to shows only the accepted socket.
    /// Outgoing connections use ephemeral ports (49152 and up), outside the Lookin range.
    static func servingPorts(_ pid: Int32) -> [UInt16] {
        let size = proc_pidinfo(pid, PROC_PIDLISTFDS, 0, nil, 0)
        guard size > 0 else { return [] }
        let capacity = Int(size) / MemoryLayout<proc_fdinfo>.stride + 16
        var fds = [proc_fdinfo](repeating: proc_fdinfo(), count: capacity)
        let filled = fds.withUnsafeMutableBytes { proc_pidinfo(pid, PROC_PIDLISTFDS, 0, $0.baseAddress, Int32($0.count)) }
        guard filled > 0 else { return [] }
        var ports: [UInt16] = []
        for fd in fds.prefix(Int(filled) / MemoryLayout<proc_fdinfo>.stride)
        where fd.proc_fdtype == UInt32(PROX_FDTYPE_SOCKET) {
            var info = socket_fdinfo()
            let read = proc_pidfdinfo(
                pid, fd.proc_fd, PROC_PIDFDSOCKETINFO, &info, Int32(MemoryLayout<socket_fdinfo>.size))
            guard read == Int32(MemoryLayout<socket_fdinfo>.size),
                info.psi.soi_kind == Int32(SOCKINFO_TCP),
                [Int32(TSI_S_LISTEN), Int32(TSI_S_ESTABLISHED)].contains(info.psi.soi_proto.pri_tcp.tcpsi_state)
            else { continue }
            let raw = UInt16(truncatingIfNeeded: info.psi.soi_proto.pri_tcp.tcpsi_ini.insi_lport)
            let port = UInt16(bigEndian: raw)
            if !ports.contains(port) { ports.append(port) }
        }
        return ports
    }

    /// The `.app` around an executable, and its identifier and name.
    static func bundle(containing path: String) -> (identifier: String?, name: String?)? {
        var url = URL(filePath: path)
        while url.pathComponents.count > 1 {
            url.deleteLastPathComponent()
            if url.pathExtension == "app" {
                guard let bundle = Bundle(url: url) else { return nil }
                let name = bundle.object(forInfoDictionaryKey: "CFBundleDisplayName") as? String
                    ?? bundle.object(forInfoDictionaryKey: "CFBundleName") as? String
                return (bundle.bundleIdentifier, name)
            }
        }
        return nil
    }
}

/// Makes a physical device's Lookin ports reachable on this Mac, e.g. through usbmuxd.
/// Tether does not implement one yet; `LookinClient` reports physical devices as unsupported
/// without it.
public protocol LookinPortForwarder: Sendable {
    /// Local ports, on 127.0.0.1, that reach `devicePorts` on the device, keyed by device port.
    /// Ports nothing listens on may be left out.
    func forward(deviceID: String, devicePorts: ClosedRange<UInt16>) async throws -> [UInt16: UInt16]
}
