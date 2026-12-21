import Darwin
import Foundation
import Synchronization
import TetherCore

struct PanelStreamHealth {
    private var lastSignal: ContinuousClock.Instant
    private var waitingSince: ContinuousClock.Instant?
    private(set) var delivered = false

    init(opened: ContinuousClock.Instant) {
        lastSignal = opened
        waitingSince = opened
    }

    mutating func senderReport(at now: ContinuousClock.Instant) {
        lastSignal = now
    }

    mutating func packet(at now: ContinuousClock.Instant) {
        if waitingSince == nil { waitingSince = now }
    }

    mutating func picture(at now: ContinuousClock.Instant) {
        delivered = true
        lastSignal = now
        waitingSince = nil
    }

    func expired(at now: ContinuousClock.Instant) -> Bool {
        now - (waitingSince ?? lastSignal) > .seconds(5)
    }
}

/// Turns a stream's RTP timestamps, 32 bits of a 24 kHz clock that wrap after two days, into
/// seconds that keep counting.
struct PanelMediaTime {
    static let ticksPerSecond = 24_000.0

    private var last: UInt32?
    private var ticks: Int64 = 0

    mutating func seconds(at timestamp: UInt32) -> TimeInterval {
        if let last { ticks += Int64(Int32(bitPattern: timestamp &- last)) }
        last = timestamp
        return TimeInterval(ticks) / Self.ticksPerSecond
    }
}

struct PanelStream: Sendable {
    let helper: URL
    let identifier: String
    let address: String
    let panel: Int

    func run(attached: @escaping @Sendable () -> Bool, receive: @escaping @Sendable (DisplayFrame) -> Bool) async -> Bool {
        let cancelled = Mutex(false)
        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                DispatchQueue.global(qos: .userInitiated).async {
                    let result = stream(active: { !cancelled.withLock { $0 } && attached() }, receive: receive)
                    continuation.resume(returning: result)
                }
            }
        } onCancel: { cancelled.withLock { $0 = true } }
    }

    private func stream(active: () -> Bool, receive: @escaping @Sendable (DisplayFrame) -> Bool) -> Bool {
        let size = socklen_t(MemoryLayout<sockaddr_in6>.size)
        var remote = sockaddr_in6()
        remote.sin6_len = UInt8(size)
        remote.sin6_family = sa_family_t(AF_INET6)
        remote.sin6_port = UInt16(9).bigEndian
        guard active(), inet_pton(AF_INET6, address, &remote.sin6_addr) == 1 else { return false }
        let route = socket(AF_INET6, SOCK_DGRAM, 0)
        guard route >= 0 else { return false }
        defer { close(route) }
        var local = sockaddr_in6()
        var length = size
        guard withUnsafePointer(to: &remote, { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { connect(route, $0, size) } }) == 0,
              withUnsafeMutablePointer(to: &local, { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(route, $0, &length) } }) == 0
        else { return false }
        let descriptor = socket(AF_INET6, SOCK_DGRAM, 0)
        guard descriptor >= 0 else { return false }
        defer { close(descriptor) }
        var capacity: Int32 = 4 * 1024 * 1024
        setsockopt(descriptor, SOL_SOCKET, SO_RCVBUF, &capacity, 4)
        local.sin6_port = 0
        var text = [CChar](repeating: 0, count: Int(INET6_ADDRSTRLEN))
        guard withUnsafePointer(to: &local, { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(descriptor, $0, size) } }) == 0,
              withUnsafeMutablePointer(to: &local, { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(descriptor, $0, &length) } }) == 0,
              inet_ntop(AF_INET6, &local.sin6_addr, &text, socklen_t(text.count)) != nil else { return false }
        let host = String(decoding: text.prefix(while: { $0 != 0 }).map { UInt8(bitPattern: $0) }, as: UTF8.self)
        let process = Process()
        let input = Pipe()
        let output = Pipe()
        let finished = DispatchSemaphore(value: 0)
        process.executableURL = helper
        process.arguments = ["--stream", identifier, String(panel), host, String(local.sin6_port.bigEndian)]
        process.standardInput = input
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        process.terminationHandler = { _ in finished.signal() }
        do { try process.run() } catch { return false }
        defer {
            try? input.fileHandleForWriting.close()
            if finished.wait(timeout: .now() + 2) == .timedOut, process.isRunning { process.terminate() }
        }
        var ready = pollfd(fd: output.fileHandleForReading.fileDescriptor, events: Int16(POLLIN), revents: 0)
        let start = ContinuousClock.now
        while poll(&ready, 1, 100) == 0 {
            guard active(), ContinuousClock.now - start < .seconds(8) else { return false }
        }
        guard ready.revents & Int16(POLLIN) != 0 else { return false }
        let line = output.fileHandleForReading.availableData
        let fields = String(decoding: line, as: UTF8.self).split(whereSeparator: \.isWhitespace)
        guard fields.count == 3, let port = UInt16(fields[0]), let sender = UInt32(fields[1]), let receiver = UInt32(fields[2]) else { return false }
        remote.sin6_port = port.bigEndian
        guard withUnsafePointer(to: &remote, { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { connect(descriptor, $0, size) } }) == 0 else { return false }
        var stream = PanelRTP()
        var mediaTime = PanelMediaTime()
        let decoder = PanelHEVC()
        let health = Mutex(PanelStreamHealth(opened: .now))
        var packet = [UInt8](repeating: 0, count: 65536)
        var incoming = pollfd(fd: descriptor, events: Int16(POLLIN), revents: 0)
        var report = ContinuousClock.now
        var refresh = report
        var feedback = report
        while active(), process.isRunning {
            let now = ContinuousClock.now
            if health.withLock({ $0.expired(at: now) }) { break }
            if now - report >= .seconds(1) {
                sendWords([0x81c90007, receiver, sender, 0, stream.sequence ?? 0, 0, 0, 0, 0x81ca0002, receiver, 0x01000000], to: descriptor)
                report = now
            }
            if stream.needsPicture, now - refresh > .milliseconds(700) {
                sendWords([0x81ce0002, receiver, sender], to: descriptor)
                refresh = now
            }
            let result = poll(&incoming, 1, 100)
            if result == 0 { continue }
            guard result > 0, incoming.revents & Int16(POLLIN) != 0 else { break }
            let count = recv(descriptor, &packet, packet.count, MSG_DONTWAIT)
            guard count > 0 else { continue }
            let units = packet.withUnsafeBytes { bytes -> [Data]? in
                let payload = UnsafeRawBufferPointer(rebasing: bytes.prefix(count))
                if PanelRTP.isSenderReport(payload, sender: sender) {
                    health.withLock { $0.senderReport(at: .now) }
                    return nil
                }
                let previous = stream.sequence
                let units = stream.consume(payload, sender: sender)
                if stream.sequence != previous { health.withLock { $0.packet(at: .now) } }
                return units
            }
            guard let units, let timestamp = stream.timestamp else { continue }
            sendWords([0x80cc0003, receiver, 5, timestamp], to: descriptor)
            if now - feedback >= .milliseconds(50) {
                sendWords([0x80cc0007, receiver, 0x5243544c, 0x85000004, (timestamp >> 8) << 16,
                           stream.framePackets, (timestamp / 24) << 16, (stream.packets << 16) | 0xea61], to: descriptor)
                feedback = now
            }
            let sequence = UInt64(stream.sequence ?? 0)
            let sourceTime = mediaTime.seconds(at: timestamp)
            if !decoder.decode(units, receive: { surface in
                if receive(DisplayFrame(surface: surface, sequence: sequence, sourceTime: sourceTime)) {
                    health.withLock { $0.picture(at: .now) }
                }
            }) { stream.decoderFailed() }
        }
        return health.withLock { $0.delivered }
    }

    private func sendWords(_ words: [UInt32], to descriptor: Int32) {
        _ = words.map(\.bigEndian).withUnsafeBytes { send(descriptor, $0.baseAddress, $0.count, MSG_DONTWAIT) }
    }
}
