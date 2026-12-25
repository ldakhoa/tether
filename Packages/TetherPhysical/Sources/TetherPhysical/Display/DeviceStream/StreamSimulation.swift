import Foundation
import IOSurface

/// Runs a synthetic device against the receiver over a simulated network, in simulated time: the
/// sender codes a frame every 1/60 s, its packets cross an `ImpairedLink`, and the receiver's
/// requests for a fresh picture come back after the link's latency. Used by the tests and by
/// `tether-physical stream-simulate`.
struct StreamSimulation {
    struct Result: Equatable, Sendable {
        var framesSent = 0
        var keyFramesSent = 0
        var packetsSent = 0
        var packetsDropped = 0
        /// Packets that came after one sent later, but in time.
        var packetsReordered = 0
        var framesShown = 0
        /// Shown frames whose chain of references back to the last random access frame was not
        /// completely delivered. Must be zero.
        var shownFromBrokenChain = 0
        /// Decoded pictures whose marks did not spell the frame number and strip positions.
        var wrongPictures = 0
        /// The size of the last picture shown.
        var shownSize: PanelResolution?
        var decodeFailures = 0
        /// Seconds from each loss to the next picture shown after it.
        var recoveries: [Double] = []
        /// The longest time between two pictures shown, in seconds, still screens included.
        var longestFreeze = 0.0
        /// The longest time from a picture being sent to it being shown, in seconds.
        var longestDelay = 0.0
        /// How often `ProfileAdaptation` would have given the profile up.
        var downgrades = 0
        /// Whether the receiver would have taken the stream for dead and ended it.
        var ended = false
        var decodeMilliseconds: [Double] = []
        var receiverPeakWaiting = 0
        var refreshRequests = 0
        var acknowledgements = 0
        /// When the device began to send fewer pictures because it was told of many packets lost in a row.
        var slowedAt: Double?
        var statistics: DeviceStreamStatistics?

        func percentile(_ values: [Double], _ fraction: Double) -> Double {
            guard !values.isEmpty else { return 0 }
            let sorted = values.sorted()
            return sorted[min(sorted.count - 1, Int(Double(sorted.count - 1) * fraction))]
        }
    }

    var profile: DeviceStreamProfile
    var screen: PanelResolution
    var conditions = NetworkConditions()
    var seconds = 5.0
    var decode = true
    var framesPerSecond = 60.0
    /// Windows of time, in seconds from the start, in which the screen does not change: the device
    /// sends no pictures unless it is asked for a fresh one, and its sender reports go on.
    var still: [ClosedRange<Double>] = []

    func run(_ source: inout some SyntheticSource, tiles: Int) -> Result {
        var result = Result()
        let sender: UInt32 = 0x5eed_0001
        var receiver = DeviceStreamReceiver(sender: sender, receiver: 0x0bad_cafe, profile: profile, tiles: tiles)
        var packetizer = SyntheticPacketizer(sequence: UInt16(truncatingIfNeeded: conditions.seed &* 7919), source: sender, tiles: tiles,
                                             profile: profile, screen: screen)
        var link = ImpairedLink(conditions)
        let decoder = decode ? StreamDecoder(tiles: tiles, screen: screen) : nil
        var queue = EventQueue()
        var wantKey = true
        // Per timestamp: frame index, the datagrams it still lacks (by their header), key, and the
        // frame that each of the four marks of the picture was last sent with.
        var sent: [UInt32: (index: Int, missing: Set<Data>, key: Bool, marks: [Int])] = [:]
        var marks = [0, 0, 0, 0]
        // How many packets the first source sent: a device's reports count no others.
        var reported: UInt32 = 0
        // Frames not (yet) delivered whole, by index.
        var incomplete = Set<Int>()
        var lastShownKeyIndex: Int?
        var lastShownTime: Double?
        var pendingLosses: [Double] = []
        let frames = Int(seconds * framesPerSecond)
        var now = 0.0
        // The same judges as in `DeviceStreamConnection` and the session, in simulated time.
        let opened = ContinuousClock.now
        var health = PanelStreamHealth(opened: opened)
        var adaptation = ProfileAdaptation()
        var nextSecond = 1.0
        var nextReport = 1.0

        func deliver(_ datagram: Data, at time: Double) {
            if datagram.count >= 12 {
                let timestamp = datagram[4..<8].reduce(UInt32(0)) { $0 << 8 | UInt32($1) }
                if var record = sent[timestamp] {
                    record.missing.remove(datagram.prefix(12))
                    if record.missing.isEmpty { incomplete.remove(record.index) }
                    sent[timestamp] = record
                }
            }
            let completed = datagram.withUnsafeBytes { bytes in
                if RTCPFeedback.isSenderReport(bytes, sender: sender) { health.senderReport(at: opened + .seconds(time)) }
                return receiver.receive(bytes, at: time)
            }
            if receiver.waitingSince != nil { health.packet(at: opened + .seconds(time)) }
            handle(completed, at: time)
        }

        func handle(_ completed: [StreamFrame], at time: Double) {
            for frame in completed {
                guard let record = sent[frame.timestamp] else { continue }
                var success = true
                var shownSurface: IOSurface?
                var milliseconds = 0.0
                if let decoder {
                    let start = ContinuousClock.now
                    let outcome = decoder.decode(frame, display: true) { shownSurface = $0 }
                    let elapsed = ContinuousClock.now - start
                    milliseconds = Double(elapsed.components.seconds) * 1000 + Double(elapsed.components.attoseconds) / 1e15
                    success = outcome == .decoded
                }
                if !success { result.decodeFailures += 1 }
                if let ack = receiver.decoded(frame, success: success, shown: success, milliseconds: milliseconds, at: time) {
                    queue.add(time + conditions.latency, .feedback([ack]))
                }
                guard success else { continue }
                health.picture(at: opened + .seconds(time))
                if receiver.waitingSince != nil { health.packet(at: opened + .seconds(time)) }
                result.longestDelay = max(result.longestDelay, time - Double(record.index) / framesPerSecond)
                result.framesShown += 1
                result.decodeMilliseconds.append(milliseconds)
                // Check the chain: every frame from the last shown key frame to this one arrived whole.
                let chainStart = record.key ? record.index : (lastShownKeyIndex ?? 0)
                if incomplete.contains(where: { $0 >= chainStart && $0 <= record.index }) { result.shownFromBrokenChain += 1 }
                if record.key {
                    lastShownKeyIndex = record.index
                    incomplete = incomplete.filter { $0 >= record.index }
                }
                if let surface = shownSurface {
                    result.shownSize = PanelResolution(width: surface.width, height: surface.height)
                    let right = SyntheticEncoder.marks(in: surface).enumerated().allSatisfy { strip, mark in
                        mark.map { $0.frame == record.marks[strip] & 0xffff && $0.strip == strip } ?? false
                    }
                    if !right { result.wrongPictures += 1 }
                }
                if let lastShownTime { result.longestFreeze = max(result.longestFreeze, time - lastShownTime) }
                lastShownTime = time
                result.recoveries += pendingLosses.map { time - $0 }
                pendingLosses.removeAll()
            }
        }

        /// Runs the receiver and the network up to `end`.
        func advance(to end: Double) {
            while true {
                let next = min(queue.nextTime ?? .infinity, receiver.nextDeadline(after: now))
                guard next <= end else { break }
                now = max(now, next)
                for event in queue.pop(until: now) {
                    switch event {
                    case let .datagram(datagram): deliver(datagram, at: now)
                    case let .feedback(packets):
                        for words in packets {
                            if words.first.map({ $0 >> 16 & 0xff == 206 }) == true { wantKey = true }
                            if words.first.map({ $0 >> 16 & 0xff == 204 && $0 & 0xffff == 3 }) == true { result.acknowledgements += 1 }
                            if let lost = RTCPFeedback.lostInARow(inReceiverControl: words), lost >= 5, result.slowedAt == nil {
                                result.slowedAt = now
                            }
                        }
                    }
                }
                let ticked = receiver.tick(at: now)
                handle(ticked.frames, at: now)
                if !ticked.feedback.isEmpty { queue.add(now + conditions.latency, .feedback(ticked.feedback)) }
                if health.expired(at: opened + .seconds(now)) { result.ended = true }
                if now >= nextSecond {
                    nextSecond += 1
                    if case .downgrade = adaptation.second(receiver.statistics, at: now) { result.downgrades += 1 }
                }
                result.receiverPeakWaiting = max(result.receiverPeakWaiting, receiver.waitingPackets)
            }
        }

        for index in 0..<frames {
            let frameTime = Double(index) / framesPerSecond
            advance(to: frameTime)
            now = frameTime
            let clock = UInt32(truncatingIfNeeded: 90_000 + index * Int(24_000 / framesPerSecond))
            if frameTime >= nextReport {
                nextReport += 1
                queue.add(frameTime + conditions.latency, .datagram(Self.senderReport(
                    from: sender, at: frameTime, clock: clock, packets: reported)))
            }
            // A device asked for a fresh picture codes the screen again even when it is still.
            if !wantKey, still.contains(where: { $0.contains(frameTime) }) { continue }
            // Told of five packets lost in a row, an iPhone sends about 40 pictures a second instead of 60.
            if !wantKey, result.slowedAt != nil, index % 3 == 2 { continue }
            let key = wantKey
            wantKey = false
            guard let pictures = source.frame(index, key: key) else { continue }
            let timestamp = clock
            let datagrams = packetizer.packets(pictures, timestamp: timestamp)
            for mark in marks.indices where pictures.count != marks.count || !pictures[mark].isEmpty { marks[mark] = index }
            // In the first frame nothing tells the receiver that a source had a packet before the first one
            // it gets. One that only repeats the parameter sets of the strip above is not missed either.
            let needed = sent.isEmpty
                ? datagrams.filter { SyntheticPacketizer.source(of: $0) == sender || !SyntheticPacketizer.hasOnlyParameterSets($0) } : datagrams
            sent[timestamp] = (index, Set(needed.map { $0.prefix(12) }), key, marks)
            incomplete.insert(index)
            result.framesSent += 1
            if key { result.keyFramesSent += 1 }
            for (offset, datagram) in datagrams.enumerated() {
                let departure = frameTime + Double(offset) * 0.000_02
                result.packetsSent += 1
                if SyntheticPacketizer.source(of: datagram) == sender { reported &+= 1 }
                let droppedBefore = link.dropped
                let deliveries = link.send(datagram, at: departure)
                // One that is only held back to come later is not lost.
                if link.dropped > droppedBefore { pendingLosses.append(departure) }
                for delivery in deliveries { queue.add(delivery.time, .datagram(delivery.datagram)) }
            }
            for delivery in link.flush() { queue.add(delivery.time, .datagram(delivery.datagram)) }
            // Forget frames that are long gone.
            if sent.count > 1200 { sent = sent.filter { $0.value.index > index - 600 } }
        }
        // The last frames are still on their way.
        advance(to: Double(frames) / framesPerSecond + 0.05)
        result.packetsDropped = link.dropped
        result.packetsReordered = receiver.total(\.reordered)
        result.refreshRequests = receiver.refreshRequests
        result.statistics = receiver.statistics
        return result
    }

    private static func senderReport(from sender: UInt32, at time: Double, clock: UInt32, packets: UInt32) -> Data {
        let ntp = UInt64((time + 1) * 4_294_967_296)
        let words: [UInt32] = [0x80c8_0006, sender, UInt32(ntp >> 32), UInt32(truncatingIfNeeded: ntp), clock, packets, 0]
        return words.reduce(into: Data()) { data, word in withUnsafeBytes(of: word.bigEndian) { data.append(contentsOf: $0) } }
    }

    private enum Event {
        case datagram(Data)
        case feedback([[UInt32]])
    }

    private struct EventQueue {
        private var events: [(time: Double, order: Int, event: Event)] = []
        private var order = 0

        var nextTime: Double? { events.first?.time }

        mutating func add(_ time: Double, _ event: Event) {
            order += 1
            let index = events.firstIndex { ($0.time, $0.order) > (time, order) } ?? events.count
            events.insert((time, order, event), at: index)
        }

        mutating func pop(until time: Double) -> [Event] {
            let count = events.prefix { $0.time <= time }.count
            defer { events.removeFirst(count) }
            return events.prefix(count).map(\.event)
        }
    }
}
