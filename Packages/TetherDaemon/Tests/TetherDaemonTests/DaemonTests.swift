import Darwin
import Foundation
import Testing
import TetherCoreTesting
@testable import TetherDaemonCore

@Test func demoServesMCPAndStopsOnSIGTERM() async throws {
    let daemon = try TestDaemon()
    let started = try await daemon.event("started")
    #expect(started["socket"] == daemon.socket.path)

    let client = try TestMCP(socket: daemon.socket)
    let info = try client.initialize()
    #expect(info["serverInfo"] != nil)
    let tools = try client.request("tools/list")
    let names = try #require(tools["tools"] as? [[String: Any]]).compactMap { $0["name"] as? String }
    #expect(names.contains("list_devices"))
    #expect(names.contains("start_recording"))
    #expect(Set(names.filter { $0.hasPrefix("network_") }) == networkTools)
    let devices = try client.call("list_devices")
    #expect(devices["isError"] as? Bool != true)
    #expect(String(decoding: try JSONSerialization.data(withJSONObject: devices), as: UTF8.self).contains("Fake iPhone"))

    try await daemon.stop()
    #expect(!FileManager.default.fileExists(atPath: daemon.socket.path))
}

/// From the first word in its state file to the socket, the daemon says that it is starting, never
/// that its server is off: an agent takes "off" for an answer and stops waiting.
@Test func saysItIsStartingUntilItListens() async throws {
    let directory = TestFiles.folder()
    let socket = directory.appending(path: "mcp.sock")
    let file = URL(filePath: socket.path + ".state")
    let options = try DaemonOptions.parse(["--demo", "--detached", "--socket", socket.path], environment: [:])
    // A fast demo can finish listing before the test gets its first turn to read the file.
    let backend = FakeBackend()
    backend.holdListings()
    let (stops, stop) = AsyncStream<Void>.makeStream()
    async let serving = Daemon.serve(
        options, state: directory, baseline: nil, output: DaemonOutput(json: true),
        stops: stops, stop: stop, shutdown: DaemonShutdown(), demoBackend: backend
    )
    defer {
        backend.releaseListings()
        stop.finish()
    }

    let deadline = ContinuousClock.now + .seconds(30)
    var seen: [String] = []
    while true {
        guard .now < deadline else { throw TestFailure("The daemon did not listen: \(seen)") }
        if let data = try? Data(contentsOf: file),
            let state = try JSONSerialization.jsonObject(with: data) as? [String: Any] {
            let word = state["starting"] as? Bool == true ? "starting" : state["server"] as? String == "on" ? "listening" : "off"
            if seen.isEmpty {
                #expect(state["server"] as? String == "on")
                #expect(!FileManager.default.fileExists(atPath: socket.path))
                backend.releaseListings()
            }
            if seen.last != word { seen.append(word) }
            if word == "listening" { break }
        }
        // real-time: the server publishes each state by replacing a file on disk.
        try await Task.sleep(for: .milliseconds(5))
    }
    #expect(seen == ["starting", "listening"])
    #expect(FileManager.default.fileExists(atPath: socket.path))
    stop.finish()
    _ = try await serving
    let state = try JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any]
    #expect(state?["server"] as? String == "off")
}

@Test func savedReviewsBelongToOneStandaloneProfile() async throws {
    let files = FileManager.default
    let root = files.temporaryDirectory.appending(path: "TetherTest-Reviews-\(UUID().uuidString)")
    let home = root.appending(path: "Home")
    try files.createDirectory(at: home, withIntermediateDirectories: true)
    defer { try? files.removeItem(at: root) }

    // Both profiles use the same synthetic home. Only the state directory changes.
    func visit(_ profile: String, saving note: String? = nil) async throws -> String {
        let state = root.appending(path: profile)
        let daemon = try TestDaemon(
            arguments: ["--state-dir", state.path, "--no-real-devices"],
            environment: ["HOME": home.path, "CFFIXED_USER_HOME": home.path]
        )
        _ = try await daemon.event("started")
        let client = try TestMCP(socket: daemon.socket)
        _ = try client.initialize()
        if let note {
            let saved = try client.call("save_review", arguments: [
                "device": "FAKE-IPHONE", "notes": [["text": note]],
            ])
            #expect(saved["isError"] as? Bool != true)
            #expect(files.fileExists(atPath: state.appending(path: "Reviews/r1/review.json").path))
        }
        let listed = try client.call("list_reviews", arguments: ["format": "json"])
        #expect(listed["isError"] as? Bool != true)
        let text = try #require((listed["content"] as? [[String: Any]])?.first?["text"] as? String)
        try await daemon.stop()
        return text
    }

    let first = try await visit("First", saving: "Move the button")
    #expect(first.contains("Move the button"))
    let second = try await visit("Second", saving: "Check the title")
    #expect(second.contains("Check the title"))
    #expect(!second.contains("Move the button"))
    let reopened = try await visit("First")
    #expect(reopened.contains("Move the button"))
    #expect(!reopened.contains("Check the title"))
}

@Test func killingTheCommandThatStartedTheDaemonStopsTheDaemon() async throws {
    let daemon = try TestDaemon(supervised: true)
    _ = try await daemon.event("started")
    // The daemon still runs while its supervisor does.
    _ = try TestMCP(socket: daemon.socket).initialize()
    daemon.killSupervisor()
    _ = try await daemon.event("stopped")
    let deadline = ContinuousClock.now + .seconds(5)
    while FileManager.default.fileExists(atPath: daemon.socket.path), .now < deadline {
        try await Task.sleep(for: .milliseconds(25))
    }
    #expect(!FileManager.default.fileExists(atPath: daemon.socket.path))
}

@Test func androidOnlyDemoBootsTheRequestedEmulatorOverMCP() async throws {
    let daemon = try TestDaemon(arguments: [
        "--android-only", "--boot-avd", "Fake Pixel Tablet", "--boot-avd", "FAKE-PIXEL-TABLET",
    ])
    let event = try await daemon.event("avd_booted")
    #expect(event["device"] == "FAKE-PIXEL-TABLET")

    let client = try TestMCP(socket: daemon.socket)
    _ = try client.initialize()
    let devices = try client.call("list_devices")
    let response = String(decoding: try JSONSerialization.data(withJSONObject: devices), as: UTF8.self)
    #expect(response.contains("Fake Pixel Tablet"))
    #expect(!response.contains("Fake iPhone"))
    let back = try client.call("go_back", arguments: ["device": "FAKE-PIXEL-TABLET"])
    #expect(back["isError"] as? Bool != true)
    try await daemon.stop()
}

/// Every network tool: the daemon has a capture proxy of its own.
let networkTools: Set<String> = [
    "network_start", "network_stop", "network_status", "network_requests", "network_request",
    "network_clear", "network_set_conditions", "network_export_har",
]

private final class BundleMarker: NSObject {}

final class TestDaemon {
    let socket: URL
    private let directory: URL
    private let log: URL
    private let process = Process()
    private var outlivesProcess = false

    /// - Parameters:
    ///   - demo: serve the fake devices; pass false only with a `--state-dir` of the test's own.
    ///   - environment: added to the daemon's environment.
    ///   - supervised: start it from a shell that stays its parent, as `tether hub serve --join` does.
    init(arguments: [String] = [], demo: Bool = true, environment: [String: String] = [:], supervised: Bool = false) throws {
        directory = URL(filePath: "/tmp/td-\(UUID().uuidString)")
        socket = directory.appending(path: "mcp.sock")
        log = directory.appending(path: "events")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
        do {
            try Data().write(to: log)
            let stream = try FileHandle(forWritingTo: log)
            defer { try? stream.close() }
            process.standardOutput = stream
            process.executableURL = Bundle(for: BundleMarker.self).bundleURL.deletingLastPathComponent()
                .appending(path: "tether-daemon")
            process.arguments = (demo ? ["--demo"] : []) + ["--detached", "--json", "--socket", socket.path] + arguments
            if supervised, let daemon = process.executableURL {
                process.arguments = ["-c", "TETHER_SUPERVISOR_PID=$$ \"$0\" \"$@\" & wait", daemon.path] + (process.arguments ?? [])
                process.executableURL = URL(filePath: "/bin/sh")
            }
            process.environment = ProcessInfo.processInfo.environment.merging(environment) { $1 }
            try process.run()
        } catch {
            try? FileManager.default.removeItem(at: directory)
            throw error
        }
    }

    deinit {
        if process.isRunning {
            kill(process.processIdentifier, SIGKILL)
            process.waitForExit()
        }
        try? FileManager.default.removeItem(at: directory)
    }

    /// Ends the supervising shell the way a crash would, without a chance to stop the daemon.
    func killSupervisor() {
        kill(process.processIdentifier, SIGKILL)
        process.waitForExit()
        outlivesProcess = true
    }

    func event(_ name: String, timeout: Duration = .seconds(15)) async throws -> [String: String] {
        let deadline = ContinuousClock.now + timeout
        var content = ""
        repeat {
            // Asked before reading: what a daemon writes just before it exits is then in the log.
            let running = process.isRunning || outlivesProcess
            content = try String(contentsOf: log, encoding: .utf8)
            for line in content.split(separator: "\n") {
                guard let event = try? JSONDecoder().decode([String: String].self, from: Data(line.utf8)) else { continue }
                if event["event"] == name { return event }
            }
            if !running { break }
            try await Task.sleep(for: .milliseconds(25))
        } while .now < deadline
        let status = process.isRunning ? "still running" : "exit status \(process.terminationStatus)"
        throw TestFailure("Missing \(name) event in daemon output (\(status)): \(content)")
    }

    /// Everything the daemon wrote to its standard output so far.
    var output: String { (try? String(contentsOf: log, encoding: .utf8)) ?? "" }

    func stop() async throws {
        process.terminate()
        _ = try await event("stopped")
        let deadline = ContinuousClock.now + .seconds(15)
        while process.isRunning {
            guard .now < deadline else { throw TestFailure("The daemon said it stopped and is still running") }
            try await Task.sleep(for: .milliseconds(5))
        }
        #expect(process.terminationReason == .exit)
        #expect(process.terminationStatus == 0)
    }
}

extension Process {
    /// Waits for the process to end by asking it every few milliseconds. `waitUntilExit` runs the
    /// calling thread's run loop instead, and on a Swift concurrency thread it has been seen never
    /// to return for a process that had already ended, which stalled the whole test run.
    /// - Returns: false when the process is still running after `timeout` seconds.
    @discardableResult
    func waitForExit(timeout: TimeInterval = 15) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while isRunning {
            if Date() >= deadline { return false }
            usleep(5_000)
        }
        return true
    }
}

struct TestFailure: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

final class TestMCP {
    private let handle: FileHandle
    private var buffer = Data()
    private var id = 0

    init(socket url: URL) throws {
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { throw POSIXError(.init(rawValue: errno) ?? .EIO) }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        // Long enough for a small Mac that runs every suite at once.
        var timeout = timeval(tv_sec: 30, tv_usec: 0)
        var noSignal: Int32 = 1
        guard setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size)) == 0,
            setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &noSignal, socklen_t(MemoryLayout<Int32>.size)) == 0
        else { throw POSIXError(.init(rawValue: errno) ?? .EIO) }
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: url.path.utf8) }
        let result = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                connect(fd, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard result == 0 else { throw POSIXError(.init(rawValue: errno) ?? .EIO) }
        self.handle = handle
    }

    /// The server's questions this client was asked (`tether/askTerminal` params), in order.
    private(set) var questions: [[String: Any]] = []

    func initialize(capabilities: [String: Any] = [:]) throws -> [String: Any] {
        let info = try request("initialize", [
            "protocolVersion": "2025-06-18", "capabilities": capabilities,
            "clientInfo": ["name": "daemon-tests", "version": "1"],
        ])
        try send(["jsonrpc": "2.0", "method": "notifications/initialized"])
        return info
    }

    /// `answer`: what to reply to a question the server puts to this client's terminal.
    func call(_ name: String, arguments: [String: Any] = [:], answer: String? = nil) throws -> [String: Any] {
        try request("tools/call", ["name": name, "arguments": arguments], answer: answer)
    }

    func request(_ method: String, _ params: [String: Any] = [:], answer: String? = nil) throws -> [String: Any] {
        id += 1
        try send(["jsonrpc": "2.0", "id": id, "method": method, "params": params])
        while true {
            if let newline = buffer.firstIndex(of: 0x0A) {
                let line = buffer[..<newline]
                buffer.removeSubrange(...newline)
                let response = try JSONSerialization.jsonObject(with: line) as? [String: Any]
                if let serverMethod = response?["method"] as? String, let serverID = response?["id"] {
                    if serverMethod == "tether/askTerminal", let answer {
                        questions.append(response?["params"] as? [String: Any] ?? [:])
                        try send(["jsonrpc": "2.0", "id": serverID, "result": ["answer": answer]])
                    } else {
                        try send(["jsonrpc": "2.0", "id": serverID, "error": ["code": -32601, "message": "Method not found"]])
                    }
                    continue
                }
                guard response?["id"] as? Int == id else { continue }
                guard let result = response?["result"] as? [String: Any] else {
                    throw TestFailure(String(decoding: line, as: UTF8.self))
                }
                return result
            }
            var chunk = [UInt8](repeating: 0, count: 8192)
            let count = Darwin.read(handle.fileDescriptor, &chunk, chunk.count)
            guard count > 0 else {
                throw TestFailure("MCP read failed during \(method): \(count == 0 ? "disconnected" : String(cString: strerror(errno)))")
            }
            buffer.append(contentsOf: chunk.prefix(count))
        }
    }

    private func send(_ message: [String: Any]) throws {
        var line = try JSONSerialization.data(withJSONObject: message)
        line.append(0x0A)
        try handle.write(contentsOf: line)
    }
}
