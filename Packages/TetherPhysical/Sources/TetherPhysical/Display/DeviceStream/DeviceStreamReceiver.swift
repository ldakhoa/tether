import Foundation

/// What the receiver measured about a running stream, over the last second and in total.
public struct DeviceStreamStatistics: Equatable, Sendable, Codable {
    public var profile: DeviceStreamProfile
    public var tiles: Int
    /// Complete frames that arrived in the last second.
    public var framesPerSecond: Double = 0
    /// Frames decoded and shown in the last second.
    public var shownPerSecond: Double = 0
    /// Video payload received in the last second.
    public var megabitsPerSecond: Double = 0
    /// Packets lost in the last second, as a fraction of those expected.
    public var lossFraction: Double = 0
    /// Interarrival jitter in milliseconds (RFC 3550).
    public var jitterMilliseconds: Double = 0
    /// The longest time in the last second that a picture newer than the one on screen was on its
    /// way without being shown, in milliseconds. A still screen sends nothing, so it adds nothing.
    public var longestGapMilliseconds: Double = 0
    public var packets = 0
    public var packetsLost = 0
    public var packetsLate = 0
    public var duplicates = 0
    public var frames = 0
    public var framesShown = 0
    /// Pictures (4:4:4: strips) that lost a packet or came malformed.
    public var framesDamaged = 0
    public var framesWithheld = 0
    /// Pictures (4:4:4: strips) that ended without their last packet, though none was lost.
    public var framesShort = 0
    public var decodeFailures = 0
    public var refreshRequests = 0
    /// Mean and worst decode time of the frames shown in the last second, in milliseconds.
    public var decodeMilliseconds: Double = 0
    public var decodeMillisecondsMax: Double = 0
    /// The coded size of the last frame, when the sender said.
    public var codedWidth: Int?
    public var codedHeight: Int?
    /// The colour primaries the pictures declare, for example "P3_D65". Nil when they declare none.
    public var colorPrimaries: String?
    /// Frames decoded without being shown because newer ones were waiting.
    public var framesSkipped = 0
    /// Frames dropped undecoded because the decoder fell behind.
    public var framesDropped = 0
    /// Processor time per frame shown over the last second, on the receiving thread and on the
    /// decoding thread, in milliseconds. Hardware decoding itself runs elsewhere and is not in it.
    public var receiveCPUMilliseconds: Double = 0
    public var decodeCPUMilliseconds: Double = 0

    /// Whether the screen was still in the last second: nothing was shown and nothing was overdue.
    public var isStill: Bool {
        shownPerSecond == 0 && longestGapMilliseconds <= ProfileAdaptation().freezeLimit * 1000
    }

    public init(profile: DeviceStreamProfile, tiles: Int) {
        self.profile = profile
        self.tiles = tiles
    }
}

/// The receiving end of one device display stream, without any I/O: it is fed packets and the
/// time, and returns frames to decode and RTCP packets to send. The socket loop and the
/// simulated network in the tests both drive it.
///
/// A device sends each strip of a 4:4:4 picture from an RTP source of its own: `sender` for the one at
/// the top, and the numbers after it for those below. Each source numbers its packets by itself, so each
/// is put in order and reported on by itself. Sender reports come from the first source only, and count
/// its packets only; requests for a fresh picture go to it and count for all.
struct DeviceStreamReceiver {
    /// What is kept for each source.
    private struct Source {
        var buffer = RTPReorderBuffer()
        var reception = ReceptionStatistics()
    }

    let sender: UInt32
    let receiver: UInt32
    let profile: DeviceStreamProfile
    /// One for each strip, from the top.
    private var sources: [Source]
    private(set) var assembler: StreamFrameAssembler
    private(set) var refresh = RefreshRequests()
    private var tailLoss = TailLoss()
    /// Requests for a fresh picture because the last packets before a pause were lost.
    private var tailRequests = 0
    private var lastReport: Double?
    private var lastControl: Double?
    private var latestTimestamp: UInt32?
    private var latestFramePackets = 0
    private var lastArrival = 0.0
    private var overdue = OverduePictures()
    /// The last picture that decoded and could not be drawn, and since when.
    private var undrawn: (timestamp: UInt32, since: Double)?
    private var window = Window()
    private(set) var statistics: DeviceStreamStatistics
    /// Called with each datagram as it arrives, before anything is made of it (for `--record`).
    var record: ((UnsafeRawBufferPointer, Double) -> Void)?

    /// How often to send a receiver report.
    var reportInterval = 1.0
    /// How often to send the receiver-control packet.
    var controlInterval = 0.05
    /// How long the stream may pause in the middle of a frame before the frame is given up. When
    /// the end of the last frame before a still screen is lost, no later packet reveals the gap.
    var frameTimeout = 0.3
    /// How long a picture that could not be drawn waits for the next one to take its place, before a
    /// fresh one is asked for.
    var undrawnTimeout = 0.1

    init(sender: UInt32, receiver: UInt32, profile: DeviceStreamProfile, tiles: Int? = nil, features: StreamFeatureList? = nil) {
        self.sender = sender
        self.receiver = receiver
        self.profile = profile
        let tiles = max(1, tiles ?? profile.defaultTiles)
        sources = Array(repeating: Source(), count: tiles)
        assembler = StreamFrameAssembler(tiles: tiles, features: features ?? profile.defaultFeatures)
        statistics = DeviceStreamStatistics(profile: profile, tiles: tiles)
    }

    /// Whether the receiver waits for a picture that needs no earlier one.
    var needsRefresh: Bool { assembler.needsRefresh }

    /// How many packets wait for one before them.
    var waitingPackets: Int { sources.reduce(0) { $0 + $1.buffer.waitingCount } }

    /// A count over the packets of all sources.
    func total(_ count: KeyPath<RTPReorderBuffer.Counters, Int>) -> Int {
        sources.reduce(0) { $0 + $1.buffer.counters[keyPath: count] }
    }

    /// The packets that came or are known to be missing.
    private var expected: Int64 { sources.reduce(0) { $0 + $1.reception.expected } }

    /// How often a fresh picture was asked for.
    var refreshRequests: Int { refresh.sent + tailRequests }

    /// Since when a picture newer than the last one shown has been on its way: the arrival of its
    /// first packet. Nil while there is nothing new to show, however long that lasts.
    var waitingSince: Double? { overdue.since }

    /// The next time `tick` has work to do.
    func nextDeadline(after time: Double) -> Double {
        var deadline = min((lastReport ?? time) + reportInterval, time + 0.1)
        for source in sources {
            if let lost = source.buffer.deadline { deadline = min(deadline, lost) }
        }
        if let lost = assembler.deadline { deadline = min(deadline, lost) }
        if let lost = tailLoss.deadline { deadline = min(deadline, lost) }
        if latestTimestamp != nil { deadline = min(deadline, (lastControl ?? time) + controlInterval) }
        return deadline
    }

    /// Takes one datagram from the stream's port. Returns the frames it completed.
    mutating func receive(_ bytes: UnsafeRawBufferPointer, at time: Double) -> [StreamFrame] {
        record?(bytes, time)
        if RTCPFeedback.isSenderReport(bytes, sender: sender) {
            sources[0].reception.senderReport(bytes, at: time)
            tailLoss.report(count: RTCPFeedback.packetCount(inSenderReport: bytes), expected: sources[0].reception.expected, at: time)
            return []
        }
        guard let packet = RTPPacket(bytes), packet.source &- sender < UInt32(sources.count) else { return [] }
        let tile = Int(packet.source &- sender)
        let before = sources[tile].buffer.counters
        let events = sources[tile].buffer.insert(packet, at: time)
        let counters = sources[tile].buffer.counters
        // Repeats and packets that came too late to use do not count as received in the report.
        if counters.duplicates == before.duplicates, counters.late == before.late, let highest = sources[tile].buffer.highest {
            let number = highest + Int64(Int16(bitPattern: packet.sequence &- UInt16(truncatingIfNeeded: highest)))
            sources[tile].reception.packet(extendedSequence: number - RTPReorderBuffer.firstCycle, timestamp: packet.timestamp, arrival: time)
            overdue.packet(of: packet.timestamp, at: time)
            lastArrival = time
        }
        tailLoss.packet(expected: sources[0].reception.expected)
        window.bytes += packet.payload.count
        return assemble(events, from: tile)
    }

    /// Advances time: declares overdue packets lost and returns the RTCP packets due now.
    mutating func tick(at time: Double) -> (frames: [StreamFrame], feedback: [[UInt32]]) {
        var frames: [StreamFrame] = []
        for tile in sources.indices { frames += assemble(sources[tile].buffer.poll(at: time), from: tile) }
        frames += count(assembler.poll(at: time))
        if assembler.isFrameOpen, time >= lastArrival + frameTimeout { assembler.abandonFrame() }
        if let undrawn {
            if undrawn.timestamp != latestTimestamp {
                self.undrawn = nil
            } else if time >= undrawn.since + undrawnTimeout {
                self.undrawn = nil
                assembler.decoderFailed()
            }
        }
        var feedback: [[UInt32]] = []
        switch refresh.update(needed: assembler.needsRefresh, at: time) {
        case .pictureLoss: feedback.append(RTCPFeedback.pictureLoss(receiver: receiver, sender: sender))
        case let .fullIntra(sequence): feedback.append(RTCPFeedback.fullIntraRequest(receiver: receiver, sender: sender, sequence: sequence))
        case nil: break
        }
        // The pictures shown so far are right and stay on screen, so this is asked once and nothing waits
        // for the answer. A frame that is still open is given up soon and asked for then.
        if tailLoss.isDue(at: time), !assembler.needsRefresh, !assembler.isFrameOpen {
            tailRequests += 1
            feedback.append(RTCPFeedback.pictureLoss(receiver: receiver, sender: sender))
        }
        // Compared exactly as `nextDeadline` computes the times, so a tick at a deadline is never
        // a rounding error short of it (which would leave the deadline in the past forever).
        if lastReport.map({ time >= $0 + reportInterval }) ?? true {
            lastReport = time
            // The first source always has a block, the others once something has come from them.
            let blocks = sources.indices.filter { $0 == 0 || sources[$0].reception.baseSequence != nil }.map {
                sources[$0].reception.reportBlock(source: sender &+ UInt32($0), at: time)
            }
            feedback.append(RTCPFeedback.receiverReport(receiver: receiver, blocks: blocks))
        }
        if let latestTimestamp, lastControl.map({ time >= $0 + controlInterval }) ?? true {
            lastControl = time
            feedback.append(RTCPFeedback.receiverControl(receiver: receiver, timestamp: latestTimestamp,
                                                         framePackets: UInt32(latestFramePackets),
                                                         packets: UInt32(truncatingIfNeeded: total(\.delivered))))
        }
        roll(at: time)
        return (frames, feedback)
    }

    /// Reports how decoding `frame` went. Returns the acknowledgement to send: only frames that
    /// decoded are acknowledged, since the sender may predict from them after a loss.
    mutating func decoded(_ frame: StreamFrame, success: Bool, shown: Bool, milliseconds: Double, at time: Double) -> [UInt32]? {
        guard success else {
            assembler.decoderFailed()
            statistics.decodeFailures += 1
            return nil
        }
        if shown {
            statistics.framesShown += 1
            window.shown += 1
            window.decode += milliseconds
            window.decodeMax = max(window.decodeMax, milliseconds)
            if let since = overdue.since { window.longestGap = max(window.longestGap, time - since) }
            overdue.shown(frame.timestamp)
        }
        if let resolution = frame.pictures.first?.trailer?.resolution {
            statistics.codedWidth = resolution.width
            statistics.codedHeight = resolution.height
        }
        return RTCPFeedback.acknowledgement(receiver: receiver, timestamp: frame.timestamp)
    }

    /// The decoder could not keep up and frames were dropped unseen: the chain of references is
    /// broken, so wait for a picture that needs no earlier one.
    mutating func framesDropped() {
        assembler.decoderFailed()
    }

    /// `frame` decoded, and there was no surface to draw it into. The next picture makes up for it;
    /// when none follows, the screen is still, and only a fresh picture can show it as it is.
    mutating func unseen(_ frame: StreamFrame, at time: Double) {
        undrawn = (frame.timestamp, time)
    }

    private mutating func assemble(_ events: [RTPReorderBuffer.Event], from tile: Int) -> [StreamFrame] {
        var frames: [StreamFrame] = []
        for event in events {
            if case let .packet(packet, _) = event { latest(packet.timestamp) }
            frames += count(assembler.consume(event, from: tile))
        }
        return frames
    }

    /// Counts the packets of the newest frame. A strip can come after one of the frame behind it.
    private mutating func latest(_ timestamp: UInt32) {
        if let latestTimestamp, timestamp != latestTimestamp {
            let isOlder = (1..<UInt32(ReceptionStatistics.clockRate)).contains(latestTimestamp &- timestamp)
            if isOlder { return }
            latestFramePackets = 0
        }
        latestTimestamp = timestamp
        latestFramePackets += 1
    }

    private mutating func count(_ frames: [StreamFrame]) -> [StreamFrame] {
        window.frames += frames.count
        return frames
    }

    /// Closes the one-second window of the statistics when it is over.
    private mutating func roll(at time: Double) {
        statistics.packets = total(\.received)
        statistics.packetsLost = total(\.lost)
        statistics.packetsLate = total(\.late)
        statistics.duplicates = total(\.duplicates)
        statistics.frames = assembler.counters.frames
        statistics.framesDamaged = assembler.counters.damaged
        statistics.framesWithheld = assembler.counters.withheld
        statistics.framesShort = assembler.counters.short
        statistics.refreshRequests = refreshRequests
        statistics.jitterMilliseconds = (sources.map(\.reception.jitter).max() ?? 0) / ReceptionStatistics.clockRate * 1000
        guard let start = window.start else {
            window.start = time
            return
        }
        let elapsed = time - start
        guard elapsed >= 1 else { return }
        let packets = expected
        let expected = Double(packets - window.expected)
        let lost = Double(statistics.packetsLost - window.lost)
        statistics.framesPerSecond = Double(window.frames) / elapsed
        statistics.shownPerSecond = Double(window.shown) / elapsed
        statistics.megabitsPerSecond = Double(window.bytes) * 8 / elapsed / 1_000_000
        statistics.lossFraction = expected > 0 ? max(0, lost / expected) : 0
        if let since = overdue.since { window.longestGap = max(window.longestGap, time - since) }
        statistics.longestGapMilliseconds = window.longestGap * 1000
        statistics.decodeMilliseconds = window.shown > 0 ? window.decode / Double(window.shown) : 0
        statistics.decodeMillisecondsMax = window.decodeMax
        window = Window(start: time, expected: packets, lost: statistics.packetsLost)
    }

    private struct Window {
        var start: Double?
        var expected: Int64 = 0
        var lost = 0
        var frames = 0
        var shown = 0
        var bytes = 0
        var decode = 0.0
        var decodeMax = 0.0
        var longestGap = 0.0
    }
}

/// The pictures that began to arrive after the one on screen, and since when.
///
/// The time a picture is overdue counts from here rather than from the last picture shown: a
/// device sends nothing while its screen does not change, and a still picture is not a frozen one.
struct OverduePictures {
    private var pictures: [(timestamp: UInt32, since: Double)] = []
    private var lastShown: UInt32?
    static let capacity = 64

    /// When the oldest of them began to arrive.
    var since: Double? { pictures.first?.since }

    /// A packet of the picture with this timestamp arrived.
    mutating func packet(of timestamp: UInt32, at time: Double) {
        if let lastShown, Int32(bitPattern: timestamp &- lastShown) <= 0 { return }
        guard !pictures.contains(where: { $0.timestamp == timestamp }) else { return }
        // The oldest is kept: it says how long nothing has been shown.
        if pictures.count == Self.capacity { pictures.remove(at: 1) }
        pictures.append((timestamp, time))
    }

    /// The picture with this timestamp is on screen: it and the ones before it are no longer due.
    mutating func shown(_ timestamp: UInt32) {
        lastShown = timestamp
        pictures.removeAll { Int32(bitPattern: $0.timestamp &- timestamp) <= 0 }
    }
}
