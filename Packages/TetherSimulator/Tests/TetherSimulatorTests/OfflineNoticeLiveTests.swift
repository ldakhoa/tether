import Foundation
import Network
import Synchronization
import Testing
import TetherCore

@testable import TetherSimulator

/// A TCP echo server on all of this Mac's addresses, for the probe's kept and new connections.
private final class EchoServer: @unchecked Sendable {
    private let queue = DispatchQueue(label: "tether.tests.echo")
    private var listener: NWListener?

    func start() async throws -> Int {
        let listener = try NWListener(using: .tcp, on: .any)
        listener.newConnectionHandler = { [queue, http] connection in
            connection.start(queue: queue)
            if http { Self.answer(connection) } else { Self.echo(connection) }
        }
        let ready = AsyncStream<Int>.makeStream()
        listener.stateUpdateHandler = { state in
            if case .ready = state, let port = listener.port { ready.continuation.yield(Int(port.rawValue)) }
            if case .failed = state { ready.continuation.finish() }
        }
        listener.start(queue: queue)
        self.listener = listener
        for await port in ready.stream { return port }
        throw DeviceError.operationFailed("The echo server did not start.")
    }

    /// Echoes bytes, or with `http` answers each request with "ok" and keeps the connection
    /// open, so a URLSession pools it.
    var http = false

    private static func echo(_ connection: NWConnection) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 64) { data, _, done, error in
            guard let data, error == nil, !done else { connection.cancel(); return }
            connection.send(content: data, completion: .contentProcessed { _ in echo(connection) })
        }
    }

    private static func answer(_ connection: NWConnection, buffered: Data = Data()) {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 4096) { data, _, done, error in
            guard let data, error == nil, !done else { connection.cancel(); return }
            var request = buffered + data
            guard let end = request.firstRange(of: Data("\r\n\r\n".utf8)) else { return answer(connection, buffered: request) }
            request.removeSubrange(..<end.upperBound)
            let reply = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\nok"
            connection.send(content: Data(reply.utf8), completion: .contentProcessed { [request] _ in answer(connection, buffered: request) })
        }
    }

    func stop() { listener?.cancel() }
}

/// The first IPv4 address of this Mac that is not loopback: another host, to the simulator.
private func macAddress() -> String? {
    var list: UnsafeMutablePointer<ifaddrs>?
    guard getifaddrs(&list) == 0, let first = list else { return nil }
    defer { freeifaddrs(list) }
    for pointer in sequence(first: first, next: { $0.pointee.ifa_next }) {
        let entry = pointer.pointee
        guard let address = entry.ifa_addr, address.pointee.sa_family == UInt8(AF_INET),
              entry.ifa_flags & UInt32(IFF_UP) != 0, entry.ifa_flags & UInt32(IFF_LOOPBACK) == 0 else { continue }
        var host = [CChar](repeating: 0, count: Int(NI_MAXHOST))
        guard getnameinfo(address, socklen_t(address.pointee.sa_len), &host, socklen_t(host.count), nil, 0, NI_NUMERICHOST) == 0 else { continue }
        return String(decoding: host.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
    }
    return nil
}

/// The offline notice in a real app on a real simulator: `Tools/OfflineProbe` goes offline and
/// online while it keeps a connection, opens new ones and watches its path and reachability.
@Suite(
    .serialized,
    .enabled(if: LiveSimulator.enabled && LiveSimulator.udid != nil, "set TETHER_SIM_TESTS=1 and TETHER_SIM_UDID to a booted simulator"))
struct OfflineNoticeLiveTests {
    static let bundleID = "dev.tether.offlineprobe"

    @Test func theProbeIsToldItIsOfflineAndBackOnline() async throws {
        let udid = try #require(LiveSimulator.udid)
        let directory = temporaryDirectory()
        defer { try? FileManager.default.removeItem(at: directory) }
        let session = try await SimulatorBackend(networkRouteDirectory: directory).openSimulatorSession(for: DeviceID(udid))
        defer { session.clearOfflineNotice() }
        do {
            try await exercise(session, udid: udid, directory: directory)
        } catch {
            await restore(session)
            await session.invalidate()
            throw error
        }
        await restore(session)
        await session.invalidate()
    }

    private func restore(_ session: SimulatorSession) async {
        session.clearOfflineNotice()
        try? await session.terminateApp(bundleID: Self.bundleID)
        try? await session.uninstallApp(bundleID: Self.bundleID)
    }

    private func exercise(_ session: SimulatorSession, udid: String, directory: URL) async throws {
        let tools = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../../../Tools/OfflineProbe").standardized
        let build = try await Subprocess.run(
            URL(filePath: "/bin/sh"), arguments: [tools.appending(path: "build.sh").path, directory.path], timeout: .seconds(300))
        try #require(build.succeeded, "\(build.failureMessage)")
        try await session.installApp(at: directory.appending(path: "OfflineProbe.app"))

        let peer = try #require(macAddress(), "This Mac needs a non-loopback IPv4 address for the probe's peer.")
        let echo = EchoServer(), loopback = EchoServer(), web = EchoServer()
        web.http = true
        let port = try await echo.start(), loopbackPort = try await loopback.start(), httpPort = try await web.start()
        defer { echo.stop(); loopback.stop(); web.stop() }
        let arguments = ["--peer", peer, "--port", String(port), "--loopback-port", String(loopbackPort), "--http-port", String(httpPort)]

        try await session.launchAppWithOfflineNotice(
            bundleID: Self.bundleID, arguments: arguments)
        let container = try await session.simctl.check(["get_app_container", udid, Self.bundleID, "data"], operation: "to find the probe")
        let log = URL(filePath: container.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines))
            .appending(path: "Documents/offline-probe.log")
        func lines() -> [String] {
            ((try? String(contentsOf: log, encoding: .utf8)) ?? "").split(separator: "\n").map {
                String($0.split(separator: " ", maxSplits: 1).last ?? "")
            }
        }
        /// Waits until every line in `expected` appeared after the first `after` lines.
        func waitFor(_ expected: [String], after start: Int, _ what: String) async throws {
            for _ in 0..<60 {
                let seen = Set(lines().dropFirst(start))
                if expected.allSatisfy({ line in seen.contains { $0.hasPrefix(line) } }) { return }
                try await Task.sleep(for: .milliseconds(250))
            }
            Issue.record("\(what): expected \(expected), log: \(lines().suffix(30))")
            throw CancellationError()
        }
        defer {
            if let transcript = ProcessInfo.processInfo.environment["TETHER_OFFLINE_TRANSCRIPT"] {
                try? FileManager.default.removeItem(atPath: transcript)
                try? FileManager.default.copyItem(at: log, to: URL(filePath: transcript))
            }
        }

        /// The last line of each kind after the first `start` lines, for the record of a run.
        func summary(after start: Int) -> String {
            var last: [String: String] = [:]
            for line in lines().dropFirst(start) {
                let kind = String(line.split(separator: " ").first ?? "")
                if kind != "start" { last[kind] = line }
            }
            return last.keys.sorted().map { "  \(last[$0]!)" }.joined(separator: "\n")
        }

        try await waitFor(["kept ok", "new ok", "loopback ok", "reach-read reachable", "c-path satisfied",
                           "url-kept ok", "url-new ok", "nw-kept ok", "nw-new ok", "swift-path satisfied"],
                          after: 0, "online at launch")
        print("Online at launch:\n\(summary(after: 0))")

        let before = lines().count
        let offline = await session.setOfflineNotice(offline: true, timeout: .seconds(3))
        print("Confirmed offline with: \((offline?.parts ?? []).sorted().map(\.rawValue))")
        #expect(offline?.told == true)
        try await waitFor(["kept closed", "new failed Network is down", "loopback ok", "reach-read not",
                           "reach-callback not", "c-path unsatisfied"], after: before, "offline")
        // Long enough for the Swift half's slower kinds (a 2 s request timeout) to report.
        try await Task.sleep(for: .seconds(4))
        print("Offline:\n\(summary(after: before))")

        let online = lines().count
        let back = await session.setOfflineNotice(offline: false, timeout: .seconds(3))
        #expect(back?.told == true)
        try await waitFor(["new ok", "loopback ok", "reach-read reachable", "reach-callback reachable", "c-path satisfied"],
                          after: online, "online again")
        try await Task.sleep(for: .seconds(4))
        print("Online again:\n\(summary(after: online))")

        // A Tether that ended without bringing the app back leaves it online: the state names a
        // process that is gone.
        let ended = Process()
        ended.executableURL = URL(filePath: "/usr/bin/true")
        try ended.run()
        ended.waitUntilExit()
        #expect(await session.setOfflineNotice(offline: true, timeout: .seconds(3))?.told == true)
        let orphaned = lines().count
        try await waitFor(["new failed Network is down"], after: orphaned, "offline once more")
        let data = try #require(session.offlineNotice)
        try data.write(offline: true, generation: 1000, host: ended.processIdentifier)
        let afterEnd = lines().count
        try await waitFor(["new ok", "c-path satisfied"], after: afterEnd, "online after Tether ended")

        // The same app launched again without the notice is not told, and says so.
        #expect(session.offlineNoticeAppRuns())
        try await session.launchApp(
            bundleID: Self.bundleID, options: AppLaunchOptions(arguments: arguments, terminateRunning: true))
        try await Task.sleep(for: .seconds(2))
        #expect(await session.setOfflineNotice(offline: true, timeout: .seconds(2)) == nil)
        #expect(!session.offlineNoticeAppRuns())
        try await waitFor(["new ok"], after: 0, "a plain launch keeps its network")
        session.clearOfflineNotice()
    }
}
