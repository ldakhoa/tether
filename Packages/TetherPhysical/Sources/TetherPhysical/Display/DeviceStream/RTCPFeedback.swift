import Foundation

/// RFC 3550 reception statistics for the receiver reports, kept from every packet that arrives.
struct ReceptionStatistics: Sendable {
    static let clockRate = 24_000.0

    private(set) var baseSequence: Int64?
    private(set) var highestSequence: Int64 = 0
    private(set) var received: Int64 = 0
    private var expectedAtLastReport: Int64 = 0
    private var receivedAtLastReport: Int64 = 0
    /// Interarrival jitter in RTP clock units (RFC 3550 section 6.4.1).
    private(set) var jitter: Double = 0
    private var lastTransit: Double?
    /// The middle 32 bits of the NTP time in the sender's last report, and when it arrived.
    private var lastSenderReport: (middle: UInt32, arrival: Double)?

    var expected: Int64 { baseSequence.map { highestSequence - $0 + 1 } ?? 0 }
    var cumulativeLost: Int64 { max(0, expected - received) }

    mutating func packet(extendedSequence: Int64, timestamp: UInt32, arrival: Double) {
        if baseSequence == nil { baseSequence = extendedSequence; highestSequence = extendedSequence }
        highestSequence = max(highestSequence, extendedSequence)
        received += 1
        let transit = arrival * Self.clockRate - Double(timestamp)
        if let lastTransit {
            var difference = abs(transit - lastTransit)
            // A timestamp wrap moves the transit by 2^32 ticks; it is not jitter.
            if difference > 2_147_483_648 { difference = abs(difference - 4_294_967_296) }
            jitter += (difference - jitter) / 16
        }
        lastTransit = transit
    }

    mutating func senderReport(_ bytes: UnsafeRawBufferPointer, at arrival: Double) {
        guard bytes.count >= 16 else { return }
        let middle = bytes.loadUnaligned(fromByteOffset: 10, as: UInt32.self).bigEndian
        lastSenderReport = (middle, arrival)
    }

    /// The report block for one receiver report, which also starts the next reporting interval.
    mutating func reportBlock(source: UInt32, at time: Double) -> [UInt32] {
        let expectedInterval = expected - expectedAtLastReport
        let receivedInterval = received - receivedAtLastReport
        expectedAtLastReport = expected
        receivedAtLastReport = received
        let lostInterval = expectedInterval - receivedInterval
        let fraction: UInt32 = expectedInterval <= 0 || lostInterval <= 0 ? 0 : UInt32(min(255, (lostInterval << 8) / expectedInterval))
        // Cumulative loss is a signed 24-bit number; duplicates can make it negative.
        let cumulative = UInt32(bitPattern: Int32(clamping: max(-0x800000, min(0x7fffff, expected - received)))) & 0xffffff
        let delay: UInt32 = lastSenderReport.map { UInt32(max(0, min(Double(UInt32.max), (time - $0.arrival) * 65536))) } ?? 0
        return [
            source,
            fraction << 24 | cumulative,
            UInt32(truncatingIfNeeded: highestSequence),
            UInt32(max(0, min(Double(UInt32.max), jitter.rounded()))),
            lastSenderReport?.middle ?? 0,
            delay,
        ]
    }
}

/// The RTCP packets the receiver sends, as 32-bit words in host order.
enum RTCPFeedback {
    /// A receiver report with a report block for each source, followed by an SDES packet with an empty CNAME.
    static func receiverReport(receiver: UInt32, blocks: [[UInt32]]) -> [UInt32] {
        [0x80c9_0001 + UInt32(blocks.count) << 24 + UInt32(blocks.count) * 6, receiver] + blocks.joined()
            + [0x81ca_0002, receiver, 0x0100_0000]
    }

    /// Picture loss indication (RFC 4585): the sender should send a picture that needs no other.
    static func pictureLoss(receiver: UInt32, sender: UInt32) -> [UInt32] {
        [0x81ce_0002, receiver, sender]
    }

    /// Full intra request (RFC 5104), for a sender that does not answer picture loss indications.
    static func fullIntraRequest(receiver: UInt32, sender: UInt32, sequence: UInt8) -> [UInt32] {
        [0x84ce_0004, receiver, 0, sender, UInt32(sequence) << 24]
    }

    /// Tells the sender a frame was decoded, so it may use it as a reference after a loss.
    static func acknowledgement(receiver: UInt32, timestamp: UInt32) -> [UInt32] {
        [0x80cc_0003, receiver, 5, timestamp]
    }

    /// The receiver-control application packet the sender expects about every 50 ms.
    ///
    /// Its count of received packets has 12 bits and wraps. The four bits above it say how many packets in a
    /// row were lost: a count that runs into them makes an iPhone send fewer and smaller pictures in the
    /// standard stream, and it does not go back. It hears of real losses from the receiver reports.
    static func receiverControl(receiver: UInt32, timestamp: UInt32, framePackets: UInt32, packets: UInt32) -> [UInt32] {
        [0x80cc_0007, receiver, 0x5243_544c, 0x8500_0004, (timestamp >> 8) << 16, min(framePackets, 0xffff),
         (timestamp / 24) << 16, (packets & 0xfff) << 16 | 0xea61]
    }

    /// The number of packets lost in a row that a receiver-control packet tells the sender of, or nil for
    /// any other packet.
    static func lostInARow(inReceiverControl words: [UInt32]) -> UInt32? {
        words.count == 8 && words[0] == 0x80cc_0007 && words[2] == 0x5243_544c ? words[7] >> 28 : nil
    }

    /// How many packets the sender has sent, according to its report.
    static func packetCount(inSenderReport bytes: UnsafeRawBufferPointer) -> UInt32 {
        bytes.loadUnaligned(fromByteOffset: 20, as: UInt32.self).bigEndian
    }

    /// Whether `bytes` is an RTCP sender report from `sender`.
    static func isSenderReport(_ bytes: UnsafeRawBufferPointer, sender: UInt32) -> Bool {
        guard bytes.count >= 28, bytes[0] >> 6 == 2, bytes[1] == 200,
              bytes.loadUnaligned(fromByteOffset: 4, as: UInt32.self).bigEndian == sender else { return false }
        let length = Int(bytes.loadUnaligned(fromByteOffset: 2, as: UInt16.self).bigEndian)
        return length >= 6 && (length + 1) * 4 <= bytes.count
    }
}

/// Notices that the last packets before a pause were all lost. No packet follows them to show the gap in
/// the sequence numbers, but the sender goes on reporting how many it has sent.
///
/// That count and the packets expected by sequence number differ by a constant in a stream without such a
/// loss: the sender may have counted from before the first packet that came here. So only a difference
/// larger than the smallest one seen means anything, and only in a pause: a report can overtake packets.
///
/// The first packet after a request shows whether it was right: its number brings the gap to light. A
/// sender that counts something else as well would be asked for a picture with every report on a still
/// screen, so its count is no longer believed after a few answers without a gap.
struct TailLoss: Equatable, Sendable {
    /// How long after a report nothing may have come before its count is believed.
    var patience = 0.2
    /// How many answers in a row may show that nothing was missing.
    var mostUnfounded = 3

    /// The smallest difference since the last request.
    private var usual: UInt32?
    private var suspected: (difference: UInt32, expected: Int64, since: Double)?
    /// The last request, until its answer comes: how many packets were missing after which ones, and
    /// the usual difference before it.
    private var asked: (missing: UInt32, expected: Int64, usual: UInt32)?
    private var unfounded = 0

    /// When the packets a report spoke of count as lost, unless something comes before.
    var deadline: Double? { suspected.map { $0.since + patience } }

    static func == (one: TailLoss, other: TailLoss) -> Bool {
        one.usual == other.usual && one.deadline == other.deadline
    }

    /// The sender says it has sent `count` packets; `expected` have come or are known to be missing.
    mutating func report(count: UInt32, expected: Int64, at time: Double) {
        // Both numbers wrap, and so does what lies between them.
        let difference = count &- UInt32(truncatingIfNeeded: expected)
        suspected = nil
        let growth = usual.map { Int32(bitPattern: difference &- $0) } ?? 0
        if growth > 0 {
            if unfounded < mostUnfounded { suspected = (difference, expected, time) }
        } else {
            usual = difference
            if growth < 0 { unfounded = 0 }
        }
    }

    /// A packet came: there is no pause, and the packet's number shows what is missing before it.
    /// `expected` counts it.
    mutating func packet(expected: Int64) {
        suspected = nil
        guard let asked, expected > asked.expected else { return }
        self.asked = nil
        if expected - asked.expected > Int64(asked.missing) {
            usual = asked.usual
            unfounded = 0
        } else {
            unfounded += 1
        }
    }

    /// Whether packets have just turned out to be lost. True once for each report at most.
    mutating func isDue(at time: Double) -> Bool {
        guard let suspected, let usual, time >= suspected.since + patience else { return false }
        asked = (suspected.difference &- usual, suspected.expected, usual)
        self.usual = suspected.difference
        self.suspected = nil
        return true
    }
}

/// When to ask the sender for a fresh picture after a loss: at once, then again with a growing
/// pause, switching from picture loss indications to full intra requests if those go unanswered.
struct RefreshRequests: Equatable, Sendable {
    enum Request: Equatable { case pictureLoss, fullIntra(sequence: UInt8) }

    var firstRetry = 0.2
    var longestRetry = 1.6
    /// Picture loss indications before the receiver switches to full intra requests.
    var pictureLossAttempts = 3

    private(set) var attempts = 0
    private(set) var sent = 0
    private var due: Double?
    private var firSequence: UInt8 = 0

    /// Call on every turn of the receive loop with whether a picture is needed. Returns the request
    /// to send now, if any.
    mutating func update(needed: Bool, at time: Double) -> Request? {
        guard needed else {
            attempts = 0
            due = nil
            return nil
        }
        if let due, time < due { return nil }
        let pause = min(longestRetry, firstRetry * pow(2, Double(attempts)))
        due = time + pause
        attempts += 1
        sent += 1
        if attempts > pictureLossAttempts {
            firSequence &+= 1
            return .fullIntra(sequence: firSequence)
        }
        return .pictureLoss
    }
}
