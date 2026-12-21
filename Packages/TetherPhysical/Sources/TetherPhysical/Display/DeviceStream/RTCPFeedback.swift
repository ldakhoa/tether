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
    /// A receiver report with one report block, followed by an SDES packet with an empty CNAME.
    static func receiverReport(receiver: UInt32, block: [UInt32]) -> [UInt32] {
        [0x81c9_0007, receiver] + block + [0x81ca_0002, receiver, 0x0100_0000]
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
    static func receiverControl(receiver: UInt32, timestamp: UInt32, framePackets: UInt32, packets: UInt32) -> [UInt32] {
        [0x80cc_0007, receiver, 0x5243_544c, 0x8500_0004, (timestamp >> 8) << 16, framePackets,
         (timestamp / 24) << 16, (packets << 16) | 0xea61]
    }

    /// Whether `bytes` is an RTCP sender report from `sender`.
    static func isSenderReport(_ bytes: UnsafeRawBufferPointer, sender: UInt32) -> Bool {
        guard bytes.count >= 28, bytes[0] >> 6 == 2, bytes[1] == 200,
              bytes.loadUnaligned(fromByteOffset: 4, as: UInt32.self).bigEndian == sender else { return false }
        let length = Int(bytes.loadUnaligned(fromByteOffset: 2, as: UInt16.self).bigEndian)
        return length >= 6 && (length + 1) * 4 <= bytes.count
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
