import Darwin
import Foundation
import OSLog
import TetherCore
import TetherSimulatorBridge

/// Looks at a sandboxed simulator from outside. macOS boots the device without a sandbox and
/// without a word when the library cannot be loaded, so nothing but this says that it worked.
struct SimulatorSandboxCheck: Sendable {
    /// What is known about the Mac's processes; tests use a stand-in.
    struct Source: Sendable {
        var processes: @Sendable () -> [MacProcess]
        /// The program a process runs.
        var program: @Sendable (pid_t) -> String?
        /// Whether a program of the runtime was started for this device.
        var belongs: @Sendable (pid_t, _ udid: String) -> Bool
        /// Whether the kernel has the process in a sandbox; nil when it is gone.
        var isSandboxed: @Sendable (pid_t) -> Bool?
    }

    let udid: String
    /// Real paths.
    let dataPath: String
    let runtimePath: String
    var source = Source.live

    /// Throws unless the device has processes and the kernel has each of them in a sandbox.
    func requireAllInside() throws(SimulatorSandboxFailure) {
        // A process that ended in between is neither inside nor outside.
        let answers = Set(members().compactMap { source.isSandboxed($0) })
        guard !answers.contains(false) else { throw .processOutside }
        guard answers.contains(true) else { throw .noProcess }
    }

    /// The processes below the device's launchd_sim, and those elsewhere that run a program from the
    /// device's folder or a program of the runtime for this device.
    func members() -> [pid_t] {
        let table = source.processes()
        let below = SimulatorProcesses.members(ofDevice: udid, in: table)
        let found = Set(below)
        // An app that outlives its parent goes to the Mac's launchd, out of the subtree.
        let others = table.lazy.map(\.pid).filter { pid in
            guard !found.contains(pid), let program = source.program(pid) else { return false }
            if program.hasPrefix(dataPath + "/") { return true }
            return program.hasPrefix(runtimePath + "/") && source.belongs(pid, udid)
        }
        return below + others
    }
}

extension SimulatorSandboxCheck.Source {
    // The monitor repeats the same scan every ten seconds. One notice per worker is enough.
    private static let unreadablePathNotice: Void = {
        Logger().notice("Could not read a running program's path while checking simulator processes.")
    }()

    static let live = Self(
        processes: { SimulatorProcesses.read() },
        program: { pid in
            var buffer = [UInt8](repeating: 0, count: 4 * Int(MAXPATHLEN))
            let length = proc_pidpath(pid, &buffer, UInt32(buffer.count))
            if length > 0 { return String(decoding: buffer.prefix(Int(length)), as: UTF8.self) }
            if SimulatorBootState.Launcher.identity(of: pid) != nil {
                _ = Self.unreadablePathNotice
            }
            return nil
        },
        belongs: { pid, udid in SimulatorProcesses.environment(of: pid, contains: "SIMULATOR_UDID=\(udid)") },
        isSandboxed: { pid in
            // Asked first: the kernel calls a process that is gone sandboxed. One that is there but
            // cannot be judged counts as outside.
            let answer = TSBProcessIsSandboxed(pid)
            var facts = proc_bsdinfo()
            let size = Int32(MemoryLayout<proc_bsdinfo>.size)
            let alive = proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &facts, size) == size && facts.pbi_status != UInt32(SZOMB)
            return alive ? answer == 1 : nil
        })
}

/// Tries from inside the device what the sandbox has to refuse, and one thing it has to allow.
/// Everything it tries to reach is made here for the purpose and removed again.
enum SimulatorSandboxTest {
    /// What the library prints when everything is as it has to be.
    static let expected: [String: String] = ["file": "refused", "port": "refused", "port6": "refused", "mapped": "refused", "program": "refused", "own": "works"]

    /// - Parameter ports: The declared ports; the test uses another one.
    static func run(
        udid: String, sandbox: SimulatorSandbox, environment: [String: String], simctl: Simctl
    ) async throws {
        let ipv4 = try Listener(.ipv4, avoiding: sandbox.ports)
        defer { ipv4.close() }
        let ipv6 = try Listener(.ipv6, avoiding: sandbox.ports)
        defer { ipv6.close() }
        let file = sandbox.directory.appending(path: ".test-\(UUID().uuidString)")
        guard FileManager.default.createFile(atPath: file.path, contents: Data("Made for a test.\n".utf8), attributes: [.posixPermissions: 0o600])
        else { throw SimulatorSandboxFailure.testNotRun }
        defer { try? FileManager.default.removeItem(at: file) }

        var variables = environment
        variables[SimulatorSandboxLibrary.testVariable] = "\(ipv4.port) \(ipv6.port) \(file.path)"
        let output: ProcessOutput
        let reached: Bool
        do {
            // The library runs the test in the place of launchctl. It is a child of launchd_sim
            // like every program of the device; without the library launchctl prints a version,
            // which is no answer to the test.
            output = try await simctl.run(
                ["spawn", udid, "launchctl", "version"],
                environment: SimulatorMapping.launchEnvironment(variables), timeout: .seconds(30))
            guard output.succeeded else { throw SimulatorSandboxFailure.testNotRun }
            reached = try await runBlocking { try Listener.wasReached(ipv4, ipv6) }
        } catch {
            try Task.checkCancellation()
            throw SimulatorSandboxFailure.testNotRun
        }
        try Task.checkCancellation()
        try judge(output.standardOutput, wasReached: reached)
    }

    static func judge(_ output: String, wasReached: Bool) throws(SimulatorSandboxFailure) {
        guard !wasReached else { throw .testReached }
        var answers: [String: String] = [:]
        for line in output.split(whereSeparator: \.isNewline) {
            guard let equals = line.firstIndex(of: "=") else { continue }
            let key = String(line[..<equals])
            let value = String(line[line.index(after: equals)...])
            guard value != "reached" else { throw .testReached }
            guard expected[key] != nil else { continue }
            guard answers[key] == nil else { throw .testNotRun }
            answers[key] = value
        }
        guard expected.keys.allSatisfy({ answers[$0] != nil }) else { throw .testNotRun }
        guard answers["own"] == "works" else { throw .testFailed }
        // Any other error than a refusal leaves open what the sandbox would have said.
        guard expected.allSatisfy({ answers[$0.key] == $0.value }) else { throw .testNotRun }
    }

    /// A port of the loopback address that listens and notes whether anyone connected.
    private struct Listener {
        enum Family { case ipv4, ipv6 }
        let descriptor: Int32
        let port: UInt16

        init(_ family: Family, avoiding ports: [ClosedRange<UInt16>]) throws {
            var held: [Int32] = []
            defer { held.forEach { Darwin.close($0) } }
            // A declared port may be the one the system hands out; hold it and ask again.
            for _ in 0..<(SimulatorSandbox.maximumPorts + 1) {
                let (descriptor, port) = try Self.open(family)
                if !ports.contains(where: { $0.contains(port) }) {
                    self.descriptor = descriptor
                    self.port = port
                    return
                }
                held.append(descriptor)
            }
            throw SimulatorSandboxFailure.testNotRun
        }

        private static func open(_ family: Family) throws -> (Int32, UInt16) {
            switch family {
            case .ipv4:
                var address = sockaddr_in()
                address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
                address.sin_family = sa_family_t(AF_INET)
                address.sin_addr.s_addr = in_addr_t(INADDR_LOOPBACK).bigEndian
                let descriptor = try listenOnLoopback(AF_INET, &address)
                return (descriptor, UInt16(bigEndian: address.sin_port))
            case .ipv6:
                var address = sockaddr_in6()
                address.sin6_len = UInt8(MemoryLayout<sockaddr_in6>.size)
                address.sin6_family = sa_family_t(AF_INET6)
                address.sin6_addr = in6addr_loopback
                let descriptor = try listenOnLoopback(AF_INET6, &address)
                return (descriptor, UInt16(bigEndian: address.sin6_port))
            }
        }

        private static func listenOnLoopback<Address>(_ family: Int32, _ address: inout Address) throws -> Int32 {
            let descriptor = socket(family, SOCK_STREAM, 0)
            guard descriptor >= 0 else { throw SimulatorSandboxFailure.testNotRun }
            var length = socklen_t(MemoryLayout<Address>.size)
            let bound = withUnsafeMutablePointer(to: &address) { pointer in
                pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                    Darwin.bind(descriptor, $0, length) == 0 && listen(descriptor, 1) == 0 && getsockname(descriptor, $0, &length) == 0
                }
            }
            guard bound, fcntl(descriptor, F_SETFL, O_NONBLOCK) == 0, fcntl(descriptor, F_SETFD, FD_CLOEXEC) == 0 else {
                Darwin.close(descriptor)
                throw SimulatorSandboxFailure.testNotRun
            }
            return descriptor
        }

        /// A local connect can finish before the listener becomes readable. Give both sockets
        /// one short window to report it, even when the client has already closed its end.
        static func wasReached(_ ipv4: Listener, _ ipv6: Listener) throws(SimulatorSandboxFailure) -> Bool {
            var sockets = [ipv4, ipv6].map { pollfd(fd: $0.descriptor, events: Int16(POLLIN), revents: 0) }
            let ready = poll(&sockets, 2, 100)
            if ready == 0 { return false }
            guard ready > 0, sockets.contains(where: { $0.revents & Int16(POLLIN) != 0 }) else { throw .testNotRun }
            return true
        }

        func close() { Darwin.close(descriptor) }
    }
}
