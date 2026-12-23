import Foundation

/// One RTP packet of the device's video stream.
struct RTPPacket: Equatable, Sendable {
    let sequence: UInt16
    let timestamp: UInt32
    let marker: Bool
    let payloadType: UInt8
    let source: UInt32
    let payload: Data

    /// Parses an RTP packet (RFC 3550), skipping CSRCs, a header extension and padding. Returns nil
    /// for RTCP, which shares the port, and for anything malformed.
    init?(_ bytes: UnsafeRawBufferPointer) {
        guard bytes.count >= 12, bytes[0] >> 6 == 2, !(64...95).contains(bytes[1] & 127) else { return nil }
        var offset = 12 + 4 * Int(bytes[0] & 15)
        if bytes[0] & 16 != 0 {
            guard offset + 4 <= bytes.count else { return nil }
            offset += 4 + 4 * Int(bytes.loadUnaligned(fromByteOffset: offset + 2, as: UInt16.self).bigEndian)
        }
        var end = bytes.count
        if bytes[0] & 32 != 0 {
            let padding = Int(bytes[bytes.count - 1])
            guard padding > 0 else { return nil }
            end -= padding
        }
        guard offset < end else { return nil }
        sequence = bytes.loadUnaligned(fromByteOffset: 2, as: UInt16.self).bigEndian
        timestamp = bytes.loadUnaligned(fromByteOffset: 4, as: UInt32.self).bigEndian
        source = bytes.loadUnaligned(fromByteOffset: 8, as: UInt32.self).bigEndian
        marker = bytes[1] & 128 != 0
        payloadType = bytes[1] & 127
        payload = Data(bytes[offset..<end])
    }

    init(sequence: UInt16, timestamp: UInt32, marker: Bool, payloadType: UInt8 = 100, source: UInt32, payload: Data) {
        self.sequence = sequence
        self.timestamp = timestamp
        self.marker = marker
        self.payloadType = payloadType
        self.source = source
        self.payload = payload
    }
}

/// Puts packets back in sequence order and decides when a missing one is lost.
///
/// A packet that has not come is waited for until either `reorderPackets` later packets have
/// arrived or `reorderDelay` seconds have passed since the first of them, whichever is first; then
/// it is counted lost and the packets behind it move on. A packet that turns up after that is late:
/// it is counted and dropped, so it cannot land in a later frame. At most `capacity` packets wait.
struct RTPReorderBuffer {
    enum Event: Equatable {
        case packet(RTPPacket, arrival: Double)
        /// `count` packets will never come; they sat just before the next delivered packet.
        case lost(count: Int)
    }

    struct Counters: Equatable, Sendable {
        var received = 0
        var delivered = 0
        var lost = 0
        var late = 0
        var duplicates = 0
        /// Packets that arrived after one with a higher sequence number, but in time.
        var reordered = 0
        /// Times the stream jumped too far to wait for, as when the sender restarts its numbering.
        var resynchronized = 0
    }

    /// What the extended number of the first packet starts from, so that the packets that were sent
    /// before it and arrive after it have numbers above zero. RFC 3550 counts from zero.
    static let firstCycle: Int64 = 65536

    var reorderPackets = 48
    var reorderDelay = 0.030
    var capacity = 4096
    private(set) var counters = Counters()

    /// The extended (wrap-free) sequence number expected next.
    private(set) var next: Int64?
    /// The highest extended sequence number seen.
    private(set) var highest: Int64?
    private var waiting: [Int64: (packet: RTPPacket, arrival: Double)] = [:]
    /// The most recent runs of sequence numbers declared lost, to tell a late packet from a repeat.
    private var givenUp: [ClosedRange<Int64>] = []

    var waitingCount: Int { waiting.count }

    /// The time when the oldest missing packet will be declared lost, if one is being waited for.
    var deadline: Double? {
        waiting.values.map(\.arrival).min().map { $0 + reorderDelay }
    }

    mutating func insert(_ packet: RTPPacket, at time: Double) -> [Event] {
        counters.received += 1
        let number: Int64
        if let highest {
            number = highest + Int64(Int16(bitPattern: packet.sequence &- UInt16(truncatingIfNeeded: highest)))
        } else {
            number = Int64(packet.sequence) + Self.firstCycle
        }
        guard let next else {
            self.next = number
            highest = number
            return deliver(packet, number: number, at: time)
        }
        if number < next {
            // Either one that was already given up on, or a repeat of a delivered packet.
            if givenUp.contains(where: { $0.contains(number) }) { counters.late += 1 } else { counters.duplicates += 1 }
            return []
        }
        if waiting[number] != nil {
            counters.duplicates += 1
            return []
        }
        if number - next > Int64(capacity) {
            // Too far ahead to be reordering: start over from here. Whatever the numbers between stood
            // for, the pictures before this packet are not the ones it builds on.
            counters.resynchronized += 1
            waiting.removeAll()
            let missing = Int(number - next)
            lose(next...(number - 1))
            highest = number
            return [.lost(count: missing)] + deliver(packet, number: number, at: time)
        }
        if let highest, number < highest { counters.reordered += 1 }
        highest = max(highest ?? number, number)
        if number == next { return deliver(packet, number: number, at: time) }
        waiting[number] = (packet, time)
        return drain(at: time)
    }

    /// Declares packets lost whose time is up. Call it when `deadline` passes.
    mutating func poll(at time: Double) -> [Event] {
        drain(at: time)
    }

    private mutating func lose(_ numbers: ClosedRange<Int64>) {
        counters.lost += numbers.count
        givenUp.append(numbers)
        if givenUp.count > 64 { givenUp.removeFirst() }
    }

    private mutating func deliver(_ packet: RTPPacket, number: Int64, at time: Double) -> [Event] {
        counters.delivered += 1
        next = number + 1
        return [.packet(packet, arrival: time)] + drain(at: time)
    }

    private mutating func drain(at time: Double) -> [Event] {
        var events: [Event] = []
        while var expected = next, !waiting.isEmpty {
            if let entry = waiting.removeValue(forKey: expected) {
                counters.delivered += 1
                events.append(.packet(entry.packet, arrival: entry.arrival))
                next = expected + 1
                continue
            }
            let overdue = (deadline ?? .infinity) <= time
            let farBehind = (highest ?? expected) - expected >= Int64(reorderPackets)
            let full = waiting.count >= capacity
            guard overdue || farBehind || full else { break }
            var missing = 0
            while waiting[expected] == nil {
                missing += 1
                expected += 1
            }
            lose((expected - Int64(missing))...(expected - 1))
            events.append(.lost(count: missing))
            next = expected
        }
        return events
    }
}
