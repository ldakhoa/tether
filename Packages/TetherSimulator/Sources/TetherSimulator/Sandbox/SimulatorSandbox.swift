import Foundation
import TetherCore
import TetherSimulatorBridge
import TetherViewProbe

/// Keeps every simulator that a backend boots in a sandbox of macOS.
///
/// An app in a simulator is a process of the macOS user who runs the simulator. In the sandbox it
/// reaches the device's own folders, the runtime, the network outside this Mac and the loopback
/// ports named here; the user's files, their programs and every other loopback port are refused.
/// What stays open is in `docs/fleet-security.md`.
///
/// A library (`SimSandbox/`) applies the profile inside the device's `launchd_sim`, before
/// anything of the device runs. macOS says nothing when it cannot be loaded, so a boot counts
/// only after `SimulatorSandboxCheck` has looked at the device from outside.
public struct SimulatorSandbox: Sendable {
    /// One profile rule per port, and the kernel goes through all of them.
    public static let maximumPorts = 1024

    /// The ports of this Mac's loopback address that apps on the device may connect to.
    public let ports: [ClosedRange<UInt16>]
    /// Tether's private folder for the compiled profiles and for what is put on a device. No
    /// device may write to it.
    let directory: URL
    let library: @Sendable () -> URL?

    /// - Parameter directory: A folder only this user can open; it is made when missing.
    public init(ports: [ClosedRange<UInt16>] = [], directory: URL) {
        self.init(ports: ports, directory: directory, library: { SimulatorSandboxLibrary.locate() })
    }

    init(ports: [ClosedRange<UInt16>], directory: URL, library: @escaping @Sendable () -> URL?) {
        self.ports = ports
        self.directory = directory
        self.library = library
    }

    /// Ports and ranges of ports as an option names them, such as `8081,3000-3010`; nil when the
    /// text is no such list. The same rules as the hub's lists of ports: at most 32 entries, each
    /// from 1024 on.
    public static func ports(from text: String) -> [ClosedRange<UInt16>]? {
        let entries = text.split(separator: ",", omittingEmptySubsequences: false)
        guard entries.count <= 32 else { return nil }
        var ranges: [ClosedRange<UInt16>] = []
        for entry in entries {
            let ends = entry.trimmingCharacters(in: .whitespaces).split(separator: "-", omittingEmptySubsequences: false)
            let ports = ends.compactMap { end in end.utf8.allSatisfy { (48...57).contains($0) } ? UInt16(end) : nil }
            guard (1...2).contains(ends.count), ports.count == ends.count, ports[0] >= 1024, ports[0] <= ports[ports.count - 1] else { return nil }
            ranges.append(ports[0]...ports[ports.count - 1])
        }
        return ranges
    }

    /// Whether `ports` are together no more than one sandbox takes.
    public static func takes(_ ports: [ClosedRange<UInt16>]) -> Bool {
        ports.reduce(0) { $0 + $1.count } <= maximumPorts
    }

    /// What is missing on this Mac for a simulator in a sandbox, or nil. Boots nothing.
    public func problem() -> SimulatorSandboxFailure? {
        do {
            _ = try usableLibrary()
            try checkPorts()
            _ = try SimulatorSandboxProfile.compiled("(version 1)(deny default)")
            return nil
        } catch let failure as SimulatorSandboxFailure {
            return failure
        } catch {
            return .noCompiler
        }
    }

    private func checkPorts() throws(SimulatorSandboxFailure) {
        guard Self.takes(ports) else { throw .tooManyPorts }
    }

    private func usableLibrary() throws(SimulatorSandboxFailure) -> URL {
        // A colon would end the path in the list the loader reads.
        guard let library = library()?.resolvingSymlinksInPath(), !library.path.contains(":") else { throw .libraryMissing }
        return library
    }

    /// Writes the device's profile and returns the variables its boot needs.
    /// - Parameter starts: Whether the device starts now. One that runs already keeps the port it
    ///   started with.
    func prepare(_ info: TSBDeviceInfo, tools: [URL], starts: Bool) throws(SimulatorSandboxFailure) -> [String: String] {
        let library = try usableLibrary()
        try checkPorts()
        let folders = try folders(of: info, tools: tools + [library])
        let text: String
        do {
            text = try SimulatorSandboxProfile.text(for: folders, ports: ports, proxyPort: keepProxyPort(info.udid, starts: starts))
        } catch {
            throw .unusableFolder
        }
        let compiled: Data
        do {
            compiled = try SimulatorSandboxProfile.compiled(text)
        } catch {
            throw .noCompiler
        }
        let file = deviceDirectory(info.udid).appending(path: "profile")
        do {
            try Self.write(compiled, to: file)
        } catch {
            throw .unusableFolder
        }
        return ["DYLD_INSERT_LIBRARIES": library.path, SimulatorSandboxLibrary.profileVariable: file.path]
    }

    /// Where Tether puts what a device installs. The device reads it and cannot change it, so
    /// nothing on the device can turn a copy into a write somewhere else on the Mac.
    func stagingDirectory(_ udid: String) -> URL {
        deviceDirectory(udid).appending(path: "staging", directoryHint: .isDirectory)
    }

    // MARK: Network capture

    /// Below the ports macOS hands out by itself, so that no other program gets one by chance.
    static let proxyPorts: ClosedRange<UInt16> = 30000...39999

    /// The one port of this Mac's loopback where the device can reach a capture proxy. The proxy
    /// leads to no other port of the loopback (`NetworkRoutingSession.networkProxyPort`), so this
    /// opens nothing that the declared ports do not.
    func proxyPort(_ udid: String) -> UInt16? {
        guard let data = FileManager.default.contents(atPath: proxyPortFile(udid).path), let port = UInt16(String(decoding: data, as: UTF8.self)),
            Self.proxyPorts.contains(port)
        else { return nil }
        return port
    }

    /// The device's port for a capture proxy: the one it has, or a new one when it starts and
    /// something else listens there or the port was declared for something else.
    func keepProxyPort(_ udid: String, starts: Bool) throws -> UInt16 {
        let isDeclared = { (port: UInt16) in ports.contains { $0.contains(port) } }
        if let port = proxyPort(udid), !starts || (!isDeclared(port) && SimulatorLoopback.canBind(port)) { return port }
        for _ in 0..<100 {
            let port = UInt16.random(in: Self.proxyPorts)
            guard !isDeclared(port), SimulatorLoopback.canBind(port) else { continue }
            try Self.write(Data(String(port).utf8), to: proxyPortFile(udid))
            return port
        }
        throw NotUsable()
    }

    private func proxyPortFile(_ udid: String) -> URL { deviceDirectory(udid).appending(path: "proxy-port") }

    /// Removes what was kept for a device that is gone.
    func forget(_ udid: String) {
        try? FileManager.default.removeItem(at: deviceDirectory(udid))
    }

    private func deviceDirectory(_ udid: String) -> URL {
        directory.appending(path: udid, directoryHint: .isDirectory)
    }

    func folders(of info: TSBDeviceInfo, tools: [URL]) throws(SimulatorSandboxFailure) -> SimulatorSandboxFolders {
        guard UUID(uuidString: info.udid) != nil, let data = info.dataPath, let runtime = info.runtimeRoot,
            let logs = info.logPath
        else { throw .unusableFolder }
        let sockets = ViewProbeSocketFolder()
        let staging = stagingDirectory(info.udid)
        do {
            try Self.makePrivate(directory)
            try Self.makePrivate(deviceDirectory(info.udid))
            try Self.makePrivate(staging)
            let probe = ViewProbeDevice(id: info.udid)
            try sockets.prepare(for: probe)
            for tool in tools where tool.hasDirectoryPath {
                try FileManager.default.createDirectory(at: tool, withIntermediateDirectories: true)
            }
            return SimulatorSandboxFolders(
                device: try Self.realFolder(data),
                runtime: try Self.realPath(runtime),
                scratch: try Self.realFolder("/private/var/tmp/com.apple.CoreSimulator.SimDevice.\(info.udid)"),
                logs: try Self.realFolder(logs),
                sockets: try Self.realFolder(sockets.directory(for: probe).path),
                staging: try Self.realFolder(staging.path),
                tools: try tools.map { try Self.realPath($0.path) })
        } catch {
            throw .unusableFolder
        }
    }

    // MARK: Files

    private struct NotUsable: Error {}

    static func realPath(_ path: String) throws -> String {
        guard let resolved = realpath(path, nil) else { throw NotUsable() }
        defer { free(resolved) }
        return String(cString: resolved)
    }

    /// The real path of a folder that programs on the device can write to. Its last part has to be
    /// a folder and not a link: a device of an earlier boot without a sandbox could have put a
    /// link there, and following it would open the place it points to. A folder that the boot
    /// makes later may be missing.
    static func realFolder(_ path: String) throws -> String {
        let url = URL(filePath: path, directoryHint: .isDirectory).standardizedFileURL
        var facts = stat()
        if lstat(url.path, &facts) == 0 {
            guard facts.st_mode & S_IFMT == S_IFDIR, facts.st_uid == getuid() else { throw NotUsable() }
        } else if errno != ENOENT {
            throw NotUsable()
        }
        return try realPath(url.deletingLastPathComponent().path) + "/" + url.lastPathComponent
    }

    /// Makes `folder` when it is missing, and throws unless it is this user's own and closed to
    /// everyone else.
    static func makePrivate(_ folder: URL) throws {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        var facts = stat()
        guard lstat(folder.path, &facts) == 0, facts.st_mode & S_IFMT == S_IFDIR, facts.st_uid == getuid(), facts.st_mode & 0o077 == 0 else {
            throw NotUsable()
        }
    }

    /// Writes a new file that only this user can open, puts it in place in one step and checks
    /// what is there. The library checks the same before it uses the file.
    static func write(_ data: Data, to file: URL) throws {
        let new = file.deletingLastPathComponent().appending(path: ".\(file.lastPathComponent).\(UUID().uuidString)")
        guard FileManager.default.createFile(atPath: new.path, contents: data, attributes: [.posixPermissions: 0o600]) else { throw NotUsable() }
        guard rename(new.path, file.path) == 0 else {
            unlink(new.path)
            throw NotUsable()
        }
        var facts = stat()
        guard lstat(file.path, &facts) == 0, facts.st_mode & S_IFMT == S_IFREG, facts.st_uid == getuid(), facts.st_mode & 0o077 == 0,
            facts.st_size == data.count
        else { throw NotUsable() }
    }
}

/// Why a simulator is not offered when it has to be in a sandbox. Each is one sentence for the
/// person who runs the Mac; none has a path or the name of a process in it.
public enum SimulatorSandboxFailure: Error, Equatable, Sendable, CaseIterable {
    case libraryMissing
    case noCompiler
    case tooManyPorts
    case unusableFolder
    case processOutside
    case noProcess
    case testNotRun
    case testReached
    case testFailed

    /// The word for it in events and states.
    public var word: String {
        switch self {
        case .libraryMissing: "library_missing"
        case .noCompiler: "no_compiler"
        case .tooManyPorts: "too_many_ports"
        case .unusableFolder: "unusable_folder"
        case .processOutside: "process_outside"
        case .noProcess: "no_process"
        case .testNotRun: "test_not_run"
        case .testReached: "test_reached"
        case .testFailed: "test_failed"
        }
    }

    public var sentence: String {
        switch self {
        case .libraryMissing:
            "The simulator sandbox needs \(SimulatorSandboxLibrary.fileName) next to Tether's programs, so no simulator is offered; install Tether again."
        case .noCompiler:
            "This macOS does not accept the profile of the simulator sandbox, so no simulator is offered."
        case .tooManyPorts:
            "The simulator sandbox takes at most \(SimulatorSandbox.maximumPorts) ports together, so no simulator is offered."
        case .unusableFolder:
            "The simulator sandbox could not use the folders of the device, so the simulator is not offered."
        case .processOutside:
            "The simulator started with processes outside its sandbox, so it is not offered."
        case .noProcess:
            "The processes of the simulator could not be found to check its sandbox, so it is not offered."
        case .testNotRun:
            "The test inside the simulator sandbox did not run, so the simulator is not offered."
        case .testReached:
            "A test inside the simulator reached something of this Mac that its sandbox has to refuse, so it is not offered."
        case .testFailed:
            "The simulator cannot use its own files inside its sandbox, so it is not offered."
        }
    }
}

extension SimulatorSandboxFailure: LocalizedError {
    public var errorDescription: String? { sentence }
}

/// Where the library that puts a simulator into its sandbox is.
public enum SimulatorSandboxLibrary {
    public static let fileName = "TetherSimSandbox.dylib"
    /// An environment variable naming the library's path, for tests and tools that are not
    /// Tether.app (Scripts/build-sim-sandbox.sh builds it).
    public static let pathVariable = "TETHER_SIM_SANDBOX_LIBRARY"
    /// What the library reads to find the compiled profile.
    static let profileVariable = "TETHER_SIMULATOR_SANDBOX_COMPILED"
    /// What makes the library run its test instead of the program it is loaded into.
    static let testVariable = "TETHER_SIMULATOR_SANDBOX_TEST"

    /// The library: the path in `pathVariable`, else in the app's resources, else next to the
    /// executable. Nil when it is in none of them.
    public static func locate(environment: [String: String] = ProcessInfo.processInfo.environment, bundle: Bundle = .main) -> URL? {
        var candidates: [URL] = []
        if let path = environment[pathVariable], !path.isEmpty { candidates.append(URL(filePath: path)) }
        if let resources = bundle.resourceURL { candidates.append(resources.appending(path: fileName)) }
        if let executable = bundle.executableURL { candidates.append(executable.deletingLastPathComponent().appending(path: fileName)) }
        return candidates.first { FileManager.default.fileExists(atPath: $0.path) }
    }
}
