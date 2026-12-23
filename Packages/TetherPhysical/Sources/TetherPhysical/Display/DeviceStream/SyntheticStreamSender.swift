import Darwin
import Foundation
import Synchronization
import TetherCore

/// A synthetic device on this Mac: codes the test picture of `SyntheticEncoder` in real time and
/// sends it over UDP on the loopback interface the way a device sends its display, answering
/// picture loss and full intra requests with a key frame. It measures this Mac's side of the
/// stream; it says nothing about how fast a device codes or sends.
///
/// The network conditions apply as they do in `StreamSimulation`, except that packets leave
/// when they are sent: loss, bursts, reordering and duplicates happen, latency, jitter and the
/// bandwidth cap do not.
public struct SyntheticStreamStarter: DeviceStreamStarter {
    public let profile: DeviceStreamProfile
    public let width: Int
    public let height: Int
    public var megabits: Double
    public var framesPerSecond = 60.0
    public var conditions = NetworkConditions()
    /// Whether the screen is still now: then only the pictures the receiver asks for are sent.
    var isStill: @Sendable () -> Bool = { false }
    /// The strips that do not change in a frame, which is then sent without them.
    var unchanged: @Sendable (_ frame: Int) -> Set<Int> = { _ in [] }
    /// The size to answer with when it is not that of the picture: a foldable answers with its cover
    /// display's for the inner one as well.
    var answeredSize: PanelResolution?
    public let report = SyntheticSenderReport()

    public init(profile: DeviceStreamProfile, width: Int, height: Int, megabits: Double) {
        self.profile = profile
        self.width = width
        self.height = height
        self.megabits = megabits
    }

    func start(host: String, port: UInt16, active: () -> Bool) -> (answer: DeviceStreamAnswer, sender: any DeviceStreamSender)? {
        guard let socket = UDPEndpoint(towards: host), socket.connect(to: host, port: port) else { return nil }
        let tiles = profile.defaultTiles
        guard let encoder = SyntheticEncoder(width: width, height: height, tiles: tiles, chroma444: profile == .remoteDesktop,
                                             bitsPerSecond: Int(megabits * 1_000_000)) else {
            close(socket.descriptor)
            return nil
        }
        encoder.unchanged = unchanged
        var answer = DeviceStreamAnswer(port: socket.port, sender: 0x5eed_0001, receiver: 0x0bad_cafe)
        // What an iPhone answers to either profile.
        answer.mode = 4
        answer.tiles = tiles
        answer.features = profile.defaultFeatures.description
        answer.pixelFormat = profile == .remoteDesktop ? "444f" : "420f"
        // An iPhone answers with the size of its screen for 4:4:4, and rounds it up for 4:2:0.
        let size = answeredSize ?? PanelResolution(width: width, height: height)
        answer.width = profile == .remoteDesktop ? size.width : SyntheticEncoder.wholeBlocks(size.width)
        answer.height = profile == .remoteDesktop ? size.height : SyntheticEncoder.wholeBlocks(size.height)
        answer.framesPerSecond = Int(framesPerSecond)
        answer.maximumBitrate = Int(megabits * 1_000_000)
        answer.link = "loopback"
        let running = Running(socket: socket, encoder: encoder, answer: answer, starter: self)
        let thread = Thread { running.run() }
        thread.name = "Synthetic device"
        thread.qualityOfService = .userInteractive
        thread.start()
        return (answer, running)
    }

    final class Running: DeviceStreamSender, @unchecked Sendable {
        let socket: UDPEndpoint
        let encoder: SyntheticEncoder
        let answer: DeviceStreamAnswer
        let starter: SyntheticStreamStarter
        private let stopped = Mutex(false)
        private let finished = DispatchSemaphore(value: 0)

        init(socket: UDPEndpoint, encoder: SyntheticEncoder, answer: DeviceStreamAnswer, starter: SyntheticStreamStarter) {
            self.socket = socket
            self.encoder = encoder
            self.answer = answer
            self.starter = starter
        }

        var isRunning: Bool { !stopped.withLock { $0 } }

        func stop() {
            guard !stopped.withLock({ old in defer { old = true }; return old }) else { return }
            finished.wait()
        }

        func run() {
            defer {
                close(socket.descriptor)
                finished.signal()
            }
            let report = starter.report
            let interval = 1 / starter.framesPerSecond
            var packetizer = SyntheticPacketizer(sequence: 1000, source: answer.sender, tiles: encoder.tiles, profile: starter.profile,
                                                 screen: PanelResolution(width: starter.width, height: starter.height))
            var link = ImpairedLink(starter.conditions)
            var feedback = [UInt8](repeating: 0, count: 2048)
            let start = HostClock.now
            report.update { $0.start = start }
            var next = start
            var lastReport = start
            var wantKey = true
            var index = 0
            var octets: UInt32 = 0
            var packets: UInt32 = 0
            while isRunning {
                // Answer the receiver's feedback.
                while true {
                    let count = recv(socket.descriptor, &feedback, feedback.count, MSG_DONTWAIT)
                    guard count >= 8 else { break }
                    var offset = 0
                    while offset + 4 <= count {
                        let type = feedback[offset + 1]
                        let length = ((Int(feedback[offset + 2]) << 8 | Int(feedback[offset + 3])) + 1) * 4
                        if type == 206 {
                            wantKey = true
                            report.update { $0.refreshRequests += 1 }
                        } else if type == 204, length == 16, feedback[offset + 11] == 5 {
                            report.update { $0.acknowledgements += 1 }
                        }
                        offset += max(4, length)
                    }
                }
                let now = HostClock.now
                if now < next {
                    let wait = UInt32(max(0, min(next - now, 0.002)) * 1_000_000)
                    if wait > 0 { usleep(wait) }
                    continue
                }
                // Behind by more than a few frames (the Mac stalled): skip ahead rather than burst.
                next = max(next + interval, now - 3 * interval)
                let timestamp = UInt32(truncatingIfNeeded: 90_000 + index * Int(24_000 / starter.framesPerSecond))
                if wantKey || !starter.isStill() {
                    let key = wantKey
                    wantKey = false
                    let encodeStart = HostClock.now
                    guard let pictures = encoder.frame(index, key: key) else { break }
                    let encodeMilliseconds = (HostClock.now - encodeStart) * 1000
                    let datagrams = packetizer.packets(pictures, timestamp: timestamp)
                    let sent = HostClock.now
                    let droppedBefore = link.dropped
                    for datagram in datagrams {
                        for delivery in link.send(datagram, at: sent - start) { socket.send(delivery.datagram) }
                        // A device reports on its first source only, and counts only what that one sent.
                        guard SyntheticPacketizer.source(of: datagram) == answer.sender else { continue }
                        packets &+= 1
                        octets &+= UInt32(datagram.count - 12)
                    }
                    for delivery in link.flush() { socket.send(delivery.datagram) }
                    let dropped = link.dropped - droppedBefore
                    report.update {
                        $0.framesSent += 1
                        if key { $0.keyFramesSent += 1 }
                        $0.packetsSent += datagrams.count
                        $0.packetsDropped += dropped
                        $0.encodeMilliseconds.append(encodeMilliseconds)
                        $0.sendTimes[index & 0xffff] = sent
                    }
                }
                let sent = HostClock.now
                if sent - lastReport >= 1 {
                    lastReport = sent
                    let ntp = UInt64((sent - start + 1) * 4_294_967_296)
                    socket.send([0x80c8_0006, answer.sender, UInt32(ntp >> 32), UInt32(truncatingIfNeeded: ntp), timestamp, packets, octets])
                }
                index += 1
            }
        }
    }
}

/// What the synthetic device sent, shared with the code that runs it.
public final class SyntheticSenderReport: Sendable {
    public struct Values: Sendable {
        /// When the first frame was due, on `HostClock`; the times of the network conditions count from it.
        public var start: Double?
        public var framesSent = 0
        public var keyFramesSent = 0
        public var packetsSent = 0
        public var packetsDropped = 0
        public var refreshRequests = 0
        public var acknowledgements = 0
        public var encodeMilliseconds: [Double] = []
        /// When each frame left, by frame number modulo 65536, on `HostClock`.
        public var sendTimes: [Int: Double] = [:]
    }

    private let state = Mutex(Values())

    public init() {}

    public var values: Values { state.withLock { $0 } }

    func update(_ change: (inout Values) -> Void) { state.withLock { change(&$0) } }
}
