import Darwin
import Foundation
import IOSurface
import Synchronization
import TetherCore

/// What the sender agreed to, as the helper that started the stream reports it: one JSON object on
/// one line, or the older three numbers "port sender receiver".
public struct DeviceStreamAnswer: Equatable, Sendable, Codable {
    /// The sender's UDP port for RTCP.
    public var port: UInt16
    /// The sender's and the receiver's RTP synchronization sources.
    public var sender: UInt32
    public var receiver: UInt32
    /// The negotiated video stream mode. A device may name the one it was asked for (5 standard, 7
    /// Remote Desktop) or answer 4 to both, so it does not tell the profiles apart by itself.
    public var mode: Int?
    public var tiles: Int?
    /// The receive codec feature list (FLS string) the sender agreed to.
    public var features: String?
    /// The pixel format as four characters, e.g. "420f" or "444f".
    public var pixelFormat: String?
    public var minimumBitrate: Int?
    public var maximumBitrate: Int?
    public var framesPerSecond: Int?
    public var width: Int?
    public var height: Int?
    /// "usb" or "wifi", when the helper could tell.
    public var link: String?
    /// Everything else the helper reported about the negotiated stream, for display.
    public var details: [String: String]?
    /// Why the stream did not start, when it did not (the other fields are then meaningless).
    public var error: String?
    /// The device's stream server was busy with another viewer's stream.
    public var busy: Bool?

    public init(port: UInt16, sender: UInt32, receiver: UInt32) {
        self.port = port
        self.sender = sender
        self.receiver = receiver
    }

    /// The profile the device agreed to: by the colour resolution of its pictures, else by whether they
    /// come in strips, else by the mode.
    public var profile: DeviceStreamProfile {
        if let pixelFormat { return pixelFormat.contains("44") ? .remoteDesktop : .standard }
        if let tiles { return tiles > 1 ? .remoteDesktop : .standard }
        return mode.flatMap(DeviceStreamProfile.init(negotiatorMode:)) ?? .standard
    }

    /// The size the device answered with: the screen's for 4:4:4, and that rounded up to whole blocks for
    /// 4:2:0, so it cuts only a part of the padding off there.
    var screen: PanelResolution? {
        guard let width, let height else { return nil }
        return PanelResolution(width: width, height: height)
    }

    var featureList: StreamFeatureList {
        features.map(StreamFeatureList.init) ?? profile.defaultFeatures
    }

    public static func parse(_ line: String) -> DeviceStreamAnswer? {
        let text = line.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.hasPrefix("{") {
            if let answer = try? JSONDecoder().decode(Self.self, from: Data(text.utf8)) { return answer }
            // A refusal carries only the reason.
            struct Refusal: Decodable {
                var error: String
                var busy: Bool?
            }
            guard let refusal = try? JSONDecoder().decode(Refusal.self, from: Data(text.utf8)) else { return nil }
            var answer = DeviceStreamAnswer(port: 0, sender: 0, receiver: 0)
            answer.error = refusal.error
            answer.busy = refusal.busy
            return answer
        }
        let fields = text.split(whereSeparator: \.isWhitespace)
        guard fields.count == 3, let port = UInt16(fields[0]), let sender = UInt32(fields[1]),
              let receiver = UInt32(fields[2]) else { return nil }
        return DeviceStreamAnswer(port: port, sender: sender, receiver: receiver)
    }
}

/// The far end of a running stream, as far as the receiver cares.
protocol DeviceStreamSender: AnyObject, Sendable {
    var isRunning: Bool { get }
    /// Stops the stream. Safe to call more than once.
    func stop()
}

/// Starts a sender that streams to a receiver bound at `host` and `port`.
protocol DeviceStreamStarter: Sendable {
    func start(host: String, port: UInt16, active: () -> Bool) -> (answer: DeviceStreamAnswer, sender: any DeviceStreamSender)?
}

/// Starts the stream with the CoreDevice helper (`tether-panel-preview --stream`), which prints the
/// answer on its first line and stops the stream when its standard input closes.
struct HelperStreamStarter: DeviceStreamStarter {
    let helper: URL
    /// Arguments before the host and port, e.g. `["--stream", identifier, "display=1"]`.
    let arguments: [String]
    /// Arguments after them, e.g. `["--profile", "remote-desktop"]`.
    var options: [String] = []

    final class Running: DeviceStreamSender, @unchecked Sendable {
        /// How long `stop` waits for the helper to exit, which it usually does sooner.
        static let patience = 1.0
        let process: Process
        let input: Pipe
        let finished = DispatchSemaphore(value: 0)
        private let stopped = Mutex(false)

        init(process: Process, input: Pipe) {
            self.process = process
            self.input = input
        }

        var isRunning: Bool { process.isRunning }

        /// Asks the helper to stop the stream by closing its standard input, and does not wait for
        /// a slow one: the helper has let go of the stream by then, so that the next helper can
        /// stop it as well, and exits by itself. Killing it could leave the stream running.
        func stop() {
            guard !stopped.withLock({ old in defer { old = true }; return old }) else { return }
            try? input.fileHandleForWriting.close()
            _ = finished.wait(timeout: .now() + Self.patience)
        }

        deinit { stop() }
    }

    /// A pipe that no other process this one starts inherits: the helper stops when the last copy of
    /// the writing end of its standard input is closed.
    private static func pipe() -> Pipe {
        let pipe = Pipe()
        for end in [pipe.fileHandleForReading, pipe.fileHandleForWriting] { _ = fcntl(end.fileDescriptor, F_SETFD, FD_CLOEXEC) }
        return pipe
    }

    func start(host: String, port: UInt16, active: () -> Bool) -> (answer: DeviceStreamAnswer, sender: any DeviceStreamSender)? {
        let process = Process()
        let input = Self.pipe()
        let output = Self.pipe()
        process.executableURL = helper
        process.arguments = arguments + [host, String(port)] + options
        process.standardInput = input
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        let running = Running(process: process, input: input)
        process.terminationHandler = { [finished = running.finished] _ in finished.signal() }
        do { try process.run() } catch { return nil }
        var ready = pollfd(fd: output.fileHandleForReading.fileDescriptor, events: Int16(POLLIN), revents: 0)
        let start = ContinuousClock.now
        var line = Data()
        while !line.contains(UInt8(ascii: "\n")) {
            guard active(), ContinuousClock.now - start < .seconds(8) else {
                running.stop()
                return nil
            }
            guard poll(&ready, 1, 100) > 0 else { continue }
            let chunk = output.fileHandleForReading.availableData
            guard !chunk.isEmpty else {
                running.stop()
                return nil
            }
            line += chunk
        }
        let first = line.prefix { $0 != UInt8(ascii: "\n") }
        guard let answer = DeviceStreamAnswer.parse(String(decoding: first, as: UTF8.self)) else {
            running.stop()
            return nil
        }
        return (answer, running)
    }
}

/// Shares what a running stream measured with whoever shows it, and writes the optional
/// per-frame timings (CSV) and raw packet recording.
public final class DeviceStreamMonitor: Sendable {
    private struct State {
        var statistics: DeviceStreamStatistics?
        var answer: DeviceStreamAnswer?
        var timings: FileHandle?
        var record: FileHandle?
        var collected: [FrameTiming]?
    }

    /// One decoded frame, kept in memory when the monitor was made with `collect`.
    public struct FrameTiming: Sendable, Codable {
        public var arrival: Double
        public var decodeMilliseconds: Double
        public var decodeCPUMilliseconds: Double
        public var shown: Bool
    }

    private let state: Mutex<State>

    /// `timings` receives one CSV line per frame; `record` every RTP and RTCP packet as it
    /// arrived, and the RTCP packets this end sent, each as an 8-byte time in nanoseconds, a 2-byte
    /// length and the bytes (all big-endian). The device's are RTP and sender reports (type 200) with
    /// the answer's `sender` as their source; this end's have other types and its `receiver`.
    /// With `collect`, the timings are also kept in memory (`collected`).
    public init(timings: FileHandle? = nil, record: FileHandle? = nil, collect: Bool = false) {
        timings?.write(Data("rtp_timestamp,arrival,packets,bytes,decoded,decode_ms,decode_cpu_ms,shown,ready\n".utf8))
        state = Mutex(State(timings: timings, record: record, collected: collect ? [] : nil))
    }

    public var collected: [FrameTiming] { state.withLock { $0.collected ?? [] } }

    public var statistics: DeviceStreamStatistics? { state.withLock { $0.statistics } }
    public var answer: DeviceStreamAnswer? { state.withLock { $0.answer } }

    func update(_ statistics: DeviceStreamStatistics) { state.withLock { $0.statistics = statistics } }
    func update(_ answer: DeviceStreamAnswer) { state.withLock { $0.answer = answer } }

    var recording: Bool { state.withLock { $0.record != nil } }

    func record(_ bytes: UnsafeRawBufferPointer, at time: Double) {
        var header = Data()
        withUnsafeBytes(of: UInt64(max(0, time) * 1e9).bigEndian) { header.append(contentsOf: $0) }
        withUnsafeBytes(of: UInt16(clamping: bytes.count).bigEndian) { header.append(contentsOf: $0) }
        let packet = header + Data(bytes.prefix(Int(UInt16.max)))
        state.withLock { $0.record?.write(packet) }
    }

    func timing(_ frame: StreamFrame, decoded: Bool, milliseconds: Double, cpu: Double, shown: Bool, ready: Double) {
        let line = String(format: "%u,%.6f,%d,%d,%d,%.3f,%.3f,%d,%.6f\n", frame.timestamp, frame.arrival, frame.packets,
                          frame.bytes, decoded ? 1 : 0, milliseconds, cpu, shown ? 1 : 0, ready)
        state.withLock { state in
            state.timings?.write(Data(line.utf8))
            if decoded {
                state.collected?.append(FrameTiming(arrival: frame.arrival, decodeMilliseconds: milliseconds,
                                                    decodeCPUMilliseconds: cpu, shown: shown))
            }
        }
    }
}

/// Receives one device display stream: binds a UDP socket on the local end of the route to the
/// device, has `starter` start the sender towards it, then runs two threads until the stream ends
/// or `active` turns false. The receiving thread reorders packets, assembles frames and answers
/// with RTCP; the decoding thread decodes from a short backlog, shows only the newest frame when it
/// falls behind, and each decoded frame is acknowledged after it decoded.
struct DeviceStreamConnection: Sendable {
    /// The device's address: the route to it picks the local address to bind, and RTCP goes there.
    let address: String
    let starter: any DeviceStreamStarter
    /// The screen's size in pixels, when known, to cut the padding of the coded pictures off. Where it
    /// does not fit them the size the device answers with is taken.
    var screen: PanelResolution?
    var monitor: DeviceStreamMonitor?
    /// A stream is over when a picture has been due for this long, or when nothing at all, not even
    /// a sender report, has come for this long. A still screen alone does not end it.
    var silence: Duration = .seconds(5)

    /// How long to wait for the decoder once the stream is over. One that hangs is left behind.
    var decoderPatience = 2.0

    /// - Parameters:
    ///   - receive: Takes each picture, on the decoding thread, and says whether it showed it.
    ///   - ended: Called when the last picture was received, before the sender is stopped, which can
    ///     take a moment.
    /// - Returns: Whether the stream showed a picture.
    func run(attached: @escaping @Sendable () -> Bool, receive: @escaping @Sendable (DisplayFrame) -> Bool,
             ended: @escaping @Sendable () -> Void = {}) async -> Bool {
        let cancelled = CancellationFlag()
        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                let thread = Thread {
                    let result = stream(active: { !cancelled.isSet && attached() }, receive: receive, ended: ended)
                    continuation.resume(returning: result)
                }
                thread.name = "Device stream receive"
                thread.qualityOfService = .userInteractive
                thread.start()
            }
        } onCancel: { cancelled.set() }
    }

    /// Runs the stream on the calling thread. Returns whether it showed a picture.
    func stream(active: () -> Bool, receive: @escaping @Sendable (DisplayFrame) -> Bool, ended: () -> Void = {}) -> Bool {
        guard active(), let socket = UDPEndpoint(towards: address) else { return false }
        defer { close(socket.descriptor) }
        guard let (answer, sender) = starter.start(host: socket.host, port: socket.port, active: active) else { return false }
        defer { sender.stop() }
        monitor?.update(answer)
        guard answer.error == nil, socket.connect(to: address, port: answer.port) else { return false }
        let tiles = answer.tiles ?? answer.profile.defaultTiles
        var receiver = DeviceStreamReceiver(sender: answer.sender, receiver: answer.receiver, profile: answer.profile,
                                            tiles: tiles, features: answer.featureList)
        if let monitor, monitor.recording { receiver.record = { monitor.record($0, at: $1) } }
        var wake: [Int32] = [0, 0]
        guard pipe(&wake) == 0 else { return false }
        defer { close(wake[0]) }
        _ = fcntl(wake[0], F_SETFL, O_NONBLOCK)
        _ = fcntl(wake[1], F_SETFL, O_NONBLOCK)
        // The decoder may write after this end has stopped reading.
        _ = fcntl(wake[1], F_SETNOSIGPIPE, 1)

        let decoding = DecodeWorker(tiles: tiles, screen: screen, answered: answer.screen, wake: wake[1], monitor: monitor, receive: receive)
        let available = decoding.available
        let decodeThread = Thread { decoding.run() }
        decodeThread.name = "Device stream decode"
        decodeThread.qualityOfService = .userInteractive
        decodeThread.start()
        defer {
            decoding.finish()
            ended()
            // Before waiting for the decoder: one that hangs must not keep the device streaming.
            sender.stop()
            _ = decoding.done.wait(timeout: .now() + decoderPatience)
        }

        var packet = [UInt8](repeating: 0, count: 65536)
        var drain = [UInt8](repeating: 0, count: 256)
        var descriptors = [pollfd(fd: socket.descriptor, events: Int16(POLLIN), revents: 0),
                           pollfd(fd: wake[0], events: Int16(POLLIN), revents: 0)]
        var cpu = CPUWindow()
        var health = PanelStreamHealth(opened: .now)

        func send(_ words: [UInt32]) {
            socket.send(words)
            guard let monitor, monitor.recording else { return }
            words.map(\.bigEndian).withUnsafeBytes { monitor.record($0, at: HostClock.now) }
        }

        func hand(_ frames: [StreamFrame]) {
            guard !frames.isEmpty else { return }
            let overflowed = decoding.shared.withLock { state in
                frames.reduce(false) { overflowed, frame in !state.push(frame) || overflowed }
            }
            if overflowed { receiver.framesDropped() }
            for _ in frames { available.signal() }
        }

        while active(), sender.isRunning {
            let now = HostClock.now
            if health.expired(at: .now, after: silence) { break }
            for done in decoding.shared.withLock({ state in defer { state.done.removeAll() }; return state.done }) {
                if let ack = receiver.decoded(done.frame, success: done.success, shown: done.shown,
                                              milliseconds: done.milliseconds, at: done.time) {
                    send(ack)
                }
                if done.unseen { receiver.unseen(done.frame, at: done.time) }
                if done.shown {
                    health.picture(at: .now)
                    if receiver.waitingSince != nil { health.packet(at: .now) }
                }
                cpu.decode += done.cpu
            }
            let ticked = receiver.tick(at: now)
            hand(ticked.frames)
            for words in ticked.feedback { send(words) }
            var statistics = receiver.statistics
            decoding.shared.withLock { state in
                statistics.framesSkipped = state.backlog.skippedDisplays
                statistics.framesDropped = state.backlog.dropped
                statistics.colorPrimaries = state.colorPrimaries
            }
            cpu.roll(at: now, shown: statistics.framesShown, into: &statistics)
            monitor?.update(statistics)
            let wait = max(0, min(receiver.nextDeadline(after: now) - now, 0.1))
            let result = poll(&descriptors, 2, Int32((wait * 1000).rounded(.up)))
            guard result >= 0 || errno == EINTR else { break }
            if descriptors[1].revents & Int16(POLLIN) != 0 {
                while read(wake[0], &drain, drain.count) > 0 {}
            }
            guard descriptors[0].revents & Int16(POLLIN) != 0 else { continue }
            let start = clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID)
            // Read what is waiting, up to a bound, before the next tick.
            for _ in 0..<512 {
                let count = recv(socket.descriptor, &packet, packet.count, MSG_DONTWAIT)
                guard count > 0 else { break }
                let arrival = HostClock.now
                let frames = packet.withUnsafeBytes { bytes in
                    let datagram = UnsafeRawBufferPointer(rebasing: bytes.prefix(count))
                    if RTCPFeedback.isSenderReport(datagram, sender: answer.sender) {
                        health.senderReport(at: .now)
                    }
                    let frames = receiver.receive(datagram, at: arrival)
                    // Only a packet of a picture still to be shown starts the wait for one: a
                    // repeat of the last one, before a still screen, does not.
                    if receiver.waitingSince != nil { health.packet(at: .now) }
                    return frames
                }
                hand(frames)
            }
            cpu.receive += Double(clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID) - start) / 1e6
        }
        return health.delivered || decoding.shared.withLock { $0.done.contains(where: \.shown) }
    }
}

/// Set once, from any thread, when the task running a stream is cancelled.
private final class CancellationFlag: Sendable {
    private let flag = Mutex(false)
    var isSet: Bool { flag.withLock { $0 } }
    func set() { flag.withLock { $0 = true } }
}

/// Processor time spent per frame shown, over windows of a second.
private struct CPUWindow {
    var receive = 0.0
    var decode = 0.0
    private var start: Double?
    private var shown = 0

    mutating func roll(at time: Double, shown total: Int, into statistics: inout DeviceStreamStatistics) {
        guard let start else {
            self.start = time
            shown = total
            return
        }
        guard time - start >= 1 else { return }
        let frames = Double(max(1, total - shown))
        statistics.receiveCPUMilliseconds = receive / frames
        statistics.decodeCPUMilliseconds = decode / frames
        receive = 0
        decode = 0
        self.start = time
        shown = total
    }
}

private struct DecodeShared {
    struct Done {
        let frame: StreamFrame
        let success: Bool
        let shown: Bool
        /// It was to be shown, and no surface was free to draw it into.
        let unseen: Bool
        let milliseconds: Double
        let cpu: Double
        let time: Double
    }

    var backlog = DecodeBacklog()
    var done: [Done] = []
    var finished = false
    /// Frames were lost between the receiver and the decoder (the backlog overflowed, or a frame
    /// failed to decode): skip frames until one needs no earlier picture.
    var broken = false
    /// What the last picture shown declares.
    var colorPrimaries: String?

    mutating func push(_ frame: StreamFrame) -> Bool {
        guard backlog.push(frame) else {
            broken = true
            return false
        }
        return true
    }

    mutating func next() -> DecodeBacklog.Item? {
        while let next = backlog.pop() {
            if broken {
                guard next.frame.isFresh else {
                    backlog.discarded()
                    continue
                }
                broken = false
            }
            return next
        }
        return nil
    }
}

/// The decoding thread's side of a connection. It owns the writing end of the pipe that wakes the
/// receiving thread, and closes it when it is done, however late that is.
private final class DecodeWorker: @unchecked Sendable {
    let tiles: Int
    let screen: PanelResolution?
    let answered: PanelResolution?
    let wake: Int32
    let monitor: DeviceStreamMonitor?
    let receive: @Sendable (DisplayFrame) -> Bool
    let shared = Mutex(DecodeShared())
    /// Signalled once for every frame handed to the backlog, and once to finish.
    let available = DispatchSemaphore(value: 0)
    let done = DispatchSemaphore(value: 0)
    /// Whether pictures are still wanted.
    private let open = Mutex(true)
    /// Held while a picture is handed over.
    private let delivering = NSLock()

    init(tiles: Int, screen: PanelResolution?, answered: PanelResolution?, wake: Int32, monitor: DeviceStreamMonitor?,
         receive: @escaping @Sendable (DisplayFrame) -> Bool) {
        self.tiles = tiles
        self.screen = screen
        self.answered = answered
        self.wake = wake
        self.monitor = monitor
        self.receive = receive
    }

    /// Ends the thread after the picture it is working on. No picture is received once this returns,
    /// unless one is being received already and that takes longer than half a second.
    func finish() {
        open.withLock { $0 = false }
        if delivering.lock(before: Date(timeIntervalSinceNow: 0.5)) { delivering.unlock() }
        shared.withLock { $0.finished = true }
        available.signal()
    }

    func run() {
        defer {
            close(wake)
            done.signal()
        }
        let decoder = StreamDecoder(tiles: tiles, screen: screen, answered: answered)
        var mediaTime = PanelMediaTime()
        var sequence: UInt64 = 0
        while true {
            available.wait()
            let (finished, item) = shared.withLock { state -> (Bool, DecodeBacklog.Item?) in
                state.finished ? (true, nil) : (false, state.next())
            }
            if finished { return }
            guard let item else { continue }
            let (frame, display) = (item.frame, item.display)
            let sourceTime = mediaTime.seconds(at: frame.timestamp)
            let cpuStart = clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID)
            let start = HostClock.now
            var output: IOSurface?
            let decoded = decoder.decode(frame, display: display, superseded: item.superseded) { output = $0 } == .decoded
            let milliseconds = (HostClock.now - start) * 1000
            let cpu = Double(clock_gettime_nsec_np(CLOCK_THREAD_CPUTIME_ID) - cpuStart) / 1e6
            var shown = false
            if decoded, let output {
                sequence += 1
                let picture = DisplayFrame(surface: output, sequence: sequence, sourceTime: sourceTime)
                shown = delivering.withLock { open.withLock { $0 } && receive(picture) }
            }
            let ready = HostClock.now
            monitor?.timing(frame, decoded: decoded, milliseconds: milliseconds, cpu: cpu, shown: shown, ready: ready)
            shared.withLock { state in
                if !decoded { state.broken = true }
                if let output { state.colorPrimaries = output.colorPrimaries }
                state.done.append(.init(frame: frame, success: decoded, shown: shown, unseen: decoded && display && output == nil,
                                        milliseconds: milliseconds, cpu: cpu, time: ready))
            }
            var byte: UInt8 = 1
            _ = write(wake, &byte, 1)
        }
    }
}

/// A UDP socket bound to the local end of the route towards an IPv6 address.
struct UDPEndpoint {
    let descriptor: Int32
    let host: String
    let port: UInt16

    init?(towards address: String, receiveBuffer: Int32 = 4 * 1024 * 1024) {
        let size = socklen_t(MemoryLayout<sockaddr_in6>.size)
        guard var remote = Self.address(address, port: 9) else { return nil }
        let route = socket(AF_INET6, SOCK_DGRAM, 0)
        guard route >= 0 else { return nil }
        defer { close(route) }
        var local = sockaddr_in6()
        var length = size
        guard withUnsafePointer(to: &remote, { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(route, $0, size) } }) == 0,
              withUnsafeMutablePointer(to: &local, { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(route, $0, &length) } }) == 0
        else { return nil }
        let descriptor = socket(AF_INET6, SOCK_DGRAM, 0)
        guard descriptor >= 0 else { return nil }
        var capacity = receiveBuffer
        setsockopt(descriptor, SOL_SOCKET, SO_RCVBUF, &capacity, 4)
        local.sin6_port = 0
        var text = [CChar](repeating: 0, count: Int(INET6_ADDRSTRLEN))
        guard withUnsafePointer(to: &local, { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { bind(descriptor, $0, size) } }) == 0,
              withUnsafeMutablePointer(to: &local, { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(descriptor, $0, &length) } }) == 0,
              inet_ntop(AF_INET6, &local.sin6_addr, &text, socklen_t(text.count)) != nil else {
            close(descriptor)
            return nil
        }
        self.descriptor = descriptor
        host = String(decoding: text.prefix(while: { $0 != 0 }).map { UInt8(bitPattern: $0) }, as: UTF8.self)
        port = local.sin6_port.bigEndian
    }

    static func address(_ text: String, port: UInt16) -> sockaddr_in6? {
        var address = sockaddr_in6()
        address.sin6_len = UInt8(MemoryLayout<sockaddr_in6>.size)
        address.sin6_family = sa_family_t(AF_INET6)
        address.sin6_port = port.bigEndian
        guard inet_pton(AF_INET6, text, &address.sin6_addr) == 1 else { return nil }
        return address
    }

    func connect(to text: String, port: UInt16) -> Bool {
        guard var remote = Self.address(text, port: port) else { return false }
        let size = socklen_t(MemoryLayout<sockaddr_in6>.size)
        return withUnsafePointer(to: &remote) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(descriptor, $0, size) } } == 0
    }

    func send(_ words: [UInt32]) {
        _ = words.map(\.bigEndian).withUnsafeBytes { Darwin.send(descriptor, $0.baseAddress, $0.count, MSG_DONTWAIT) }
    }

    func send(_ data: Data) {
        _ = data.withUnsafeBytes { Darwin.send(descriptor, $0.baseAddress, $0.count, MSG_DONTWAIT) }
    }
}
