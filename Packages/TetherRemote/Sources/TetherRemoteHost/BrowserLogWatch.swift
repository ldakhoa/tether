#if os(macOS)
import Foundation
import TetherCore
import TetherRemoteKit

public protocol RemoteAppLogRunner: RemoteToolRunner {
    func validateLogDevice(_ deviceID: String) async throws
}

extension RemoteToolRunner {
    func allowsProcessTracking() async -> Bool {
        guard await tools().contains(where: { $0.name == "list_apps" }),
              !(await askingTools()).contains("list_apps"), !(await hostTools()).contains("list_apps") else { return false }
        return true
    }

    func allowsAppLogs() async -> Bool {
        guard self is any RemoteAppLogRunner, await tools().contains(where: { $0.name == "read_logs" }),
              !(await askingTools()).contains("read_logs"), !(await hostTools()).contains("read_logs") else { return false }
        return true
    }
}

actor BrowserLogWatch {
    static let tool = "watch_app_logs"

    struct Request: Equatable, Decodable {
        let watch: UUID
        let process: String
        let level: String
        let seconds: Int
        var stop: Bool?
        var bundleID: String?

        func filter() throws -> LogFilter {
            if let bundleID {
                guard !bundleID.isEmpty, bundleID.utf8.count <= 255,
                      bundleID.utf8.allSatisfy({ (48...57).contains($0) || (65...90).contains($0) || (97...122).contains($0) || [45, 46, 95].contains($0) })
                else { throw RemoteToolRefusal("Choose an app identifier for app logs.") }
            }
            guard !process.isEmpty, process.utf8.count <= 255,
                  process.trimmingCharacters(in: .whitespacesAndNewlines) == process,
                  process.rangeOfCharacter(from: .controlCharacters.union(CharacterSet(charactersIn: "/\\"))) == nil,
                  (1...1800).contains(seconds), let minimum = LogLevel.allCases.first(where: { String(describing: $0) == level })
            else { throw RemoteToolRefusal("Choose a process, level and time window for app logs.") }
            return LogFilter(process: process, minimumLevel: minimum)
        }
    }

    private struct Feed {
        let id = UUID()
        let request: Request
        let session: any DeviceSession
        let access: SessionAccessGrant
        let tools: SessionAccessGrant
        var reader: Task<Void, Never>?
        var monitor: Task<Void, Never>?
        var expiry: Task<Void, Never>?
        var entries: [Data] = []
        var bytes = 0
        var omitted = 0
        var reading = false
        var ended = false

        var valid: Bool { access.isValid && tools.isValid && !session.remoteAccessEnded }
    }

    private var feed: Feed?
    private let formatter = ISO8601DateFormatter()
    private let lifetime: Duration
    private let sampleInterval: Duration

    init(lifetime: Duration = .seconds(8), sampleInterval: Duration = .seconds(1)) {
        self.lifetime = lifetime
        self.sampleInterval = sampleInterval
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
    }

    /// Whether a log feed is open: from a read until it is stopped or expires.
    var isWatching: Bool { feed != nil }

    func stop(deviceID: String? = nil, id: UUID? = nil) {
        guard let feed, deviceID == nil || feed.session.device.id.rawValue == deviceID,
              id == nil || id == feed.id else { return }
        self.feed = nil
        feed.reader?.cancel()
        feed.monitor?.cancel()
        feed.expiry?.cancel()
        feed.access.removeHandler(feed.id)
        feed.tools.removeHandler(feed.id)
    }

    private func append(_ entry: LogEntry, id: UUID, event: String? = nil) {
        guard feed?.id == id, feed?.valid == true else { return }
        var object: [String: Any] = [
            "time": formatter.string(from: entry.date), "level": String(describing: entry.level),
            "process": entry.process, "pid": entry.processID as Any,
            "subsystem": entry.subsystem.map { String($0.prefix(1024)) } as Any,
            "category": entry.category.map { String($0.prefix(1024)) } as Any,
            "message": String(entry.message.prefix(4096)),
        ]
        object["event"] = event
        guard let data = try? JSONSerialization.data(withJSONObject: object) else { return }
        feed?.entries.append(data)
        feed?.bytes += data.count + 1
        while (feed?.entries.count ?? 0) > 500 || (feed?.bytes ?? 0) > 65000 {
            guard let removed = feed?.entries.removeFirst() else { break }
            feed?.bytes -= removed.count + 1
            feed?.omitted += 1
        }
    }

    private func start(_ request: Request, session: any DeviceSession, access: SessionAccessGrant,
                       tools: SessionAccessGrant, filter: LogFilter) {
        stop()
        let next = Feed(request: request, session: session, access: access, tools: tools)
        let id = next.id
        feed = next
        let cancel: @Sendable () -> Void = { [weak self] in Task { await self?.stop(id: id) } }
        access.whenRevoked(id, perform: cancel)
        tools.whenRevoked(id, perform: cancel)
        if let bundleID = request.bundleID, let reporter = session as? any AppProcessReporting {
            feed?.monitor = Task.detached { [weak self, sampleInterval] in
                var sampled = false
                var previous: Int32?
                while !Task.isCancelled, access.isValid, tools.isValid, !session.remoteAccessEnded {
                    do {
                        let current = try await reporter.appProcessID(bundleID: bundleID, process: request.process)
                        guard !Task.isCancelled else { return }
                        if current != previous {
                            if let previous {
                                await self?.append(LogEntry(date: Date(), process: request.process, processID: previous,
                                                            message: "App exited"), id: id, event: "exited")
                            }
                            if let current {
                                await self?.append(LogEntry(date: Date(), process: request.process, processID: current,
                                                            message: sampled ? "App started" : "App running"),
                                                   id: id, event: sampled ? "started" : "running")
                            }
                        }
                        previous = current
                        sampled = true
                    } catch {}
                    do { try await Task.sleep(for: sampleInterval) } catch { return }
                }
            }
        }
        feed?.reader = Task.detached { [weak self] in
            guard access.isValid, tools.isValid, !Task.isCancelled else { return }
            do {
                for try await entry in session.logStream(matching: filter) {
                    guard !Task.isCancelled, access.isValid, tools.isValid, !session.remoteAccessEnded else { break }
                    if filter.matches(entry) { await self?.append(entry, id: id) }
                }
            } catch {}
            await self?.ended(id)
        }
    }

    private func ended(_ id: UUID) {
        if feed?.id == id {
            feed?.ended = true
            feed?.monitor?.cancel()
        }
    }

    func read(_ request: Request, session: any DeviceSession, access: SessionAccessGrant,
              tools: SessionAccessGrant) async throws -> String {
        let filter = try request.filter()
        let device = session.device
        guard access.isValid, tools.isValid, !Task.isCancelled, !session.remoteAccessEnded, device.state == .booted,
              (device.kind == .simulator && [.iOS, .iPadOS].contains(device.platform)) ||
              (device.kind == .emulator && device.platform == .android) else {
            throw RemoteToolRefusal("App logs need a running simulator or emulator you hold.")
        }
        if request.stop == true {
            if feed?.request.watch == request.watch { stop(deviceID: device.id.rawValue) }
            return "{}"
        }
        if feed?.request != request || feed?.session !== session || feed?.access !== access || feed?.tools !== tools {
            start(request, session: session, access: access, tools: tools, filter: filter)
        }
        guard let id = feed?.id, feed?.reading == false else { throw RemoteToolRefusal("Already reading app logs.", code: .busy) }
        feed?.reading = true
        feed?.expiry?.cancel()
        defer {
            if feed?.id == id {
                feed?.reading = false
                feed?.expiry = Task { [weak self, lifetime] in
                    do { try await Task.sleep(for: lifetime) } catch { return }
                    await self?.stop(id: id)
                }
            }
        }
        for _ in 0..<8 {
            try await Task.sleep(for: .milliseconds(250))
            guard feed?.id == id, feed?.valid == true else { throw RemoteToolRefusal("The app log session ended.") }
            if feed?.entries.isEmpty == false || feed?.ended == true { break }
        }
        guard let batch = feed else { throw RemoteToolRefusal("The app log session ended.") }
        feed?.entries = []
        feed?.bytes = 0
        feed?.omitted = 0
        let entries = batch.entries.map { String(decoding: $0, as: UTF8.self) }.joined(separator: ",")
        let now = Int64(Date().timeIntervalSince1970 * 1000)
        return #"{"entries":[\#(entries)],"omitted":\#(batch.omitted),"at_limit":false,"ended":\#(batch.ended),"host_ms":\#(now)}"#
    }
}
#endif
