import Foundation

/// One coded picture of a frame: the whole screen, or one horizontal strip of it.
struct StreamPicture: Equatable, Sendable {
    /// Which strip, counted from the top (0 when the frame has one picture).
    let tile: Int
    /// NAL units without start codes, the control trailer removed from the last one.
    let units: [Data]
    let trailer: ControlTrailer?
    /// An IDR, CRA or BLA picture: one that needs no earlier picture to decode.
    let isRandomAccess: Bool
}

/// A frame whose packets all arrived, ready to decode.
struct StreamFrame: Equatable, Sendable {
    let timestamp: UInt32
    /// In decoding order, from the top. A strip that is not here has not changed since an earlier frame.
    let pictures: [StreamPicture]
    /// Whether it needs no earlier frame: it starts with a random access picture and leaves no strip
    /// out. The strips below may still build on the ones above them.
    let isFresh: Bool
    /// When the frame's last packet arrived, on the clock the receiver is driven with.
    let arrival: Double
    let packets: Int
    let bytes: Int
}

/// One picture whose packets all arrived, with what is needed to put it into a frame.
struct ReceivedPicture: Equatable, Sendable {
    let picture: StreamPicture
    let timestamp: UInt32
    /// Its place in decoding order among the strips of all sources, wrapping. 0 when there is one source.
    let order: UInt16
    /// The sender marked it as the last strip of its frame.
    let endsFrame: Bool
    /// Packets were lost just before its first one.
    let startsAfterLoss: Bool
    let arrival: Double
    let packets: Int
    let bytes: Int

    /// Whether it can be part of a fresh frame. When packets were lost just before it, the parameter sets
    /// must come with it: otherwise they may be what was lost.
    var hasItsStart: Bool {
        !startsAfterLoss || [32, 33, 34].allSatisfy { kind in picture.units.contains { $0.hevcType == kind } }
    }
}

extension Data {
    /// The type of the HEVC NAL unit these bytes are.
    fileprivate var hevcType: UInt8 { (self[startIndex] >> 1) & 63 }
    /// Whether it is a slice of a picture, not a parameter set or other information.
    fileprivate var isSlice: Bool { hevcType < 32 }
}

/// Turns the packets of one RTP source, in sequence order, into pictures, following RFC 7798 (single
/// NAL units, aggregation packets and fragmentation units).
///
/// A picture is every packet with one RTP timestamp, up to the one with the marker bit. Any lost packet,
/// any malformed one and any picture that starts mid-way break the chain of reference pictures.
struct StreamPictureAssembler {
    let tile: Int
    let features: StreamFeatureList
    /// Whether every payload carries a decoding order number after its headers (RFC 7798, `DONL`), as
    /// they do when the pictures of one sequence are spread over several sources.
    let isOrdered: Bool
    let maximumBytes: Int
    static let maximumUnits = 512

    /// Pictures that were given up.
    private(set) var damaged = 0
    /// Those of them that just ended, without a lost packet.
    private(set) var short = 0

    private var timestamp: UInt32?
    private var units: [Data] = []
    private var fragment = Data()
    private var order: UInt16?
    /// Whether packets were lost just before the next one, and just before this picture's first one.
    private var lossBefore = false
    private var startsAfterLoss = false
    private var isDamaged = false
    private var isFinished = false
    private var packets = 0
    private var bytes = 0

    init(tile: Int, features: StreamFeatureList, isOrdered: Bool, maximumBytes: Int) {
        self.tile = tile
        self.features = features
        self.isOrdered = isOrdered
        self.maximumBytes = maximumBytes
    }

    /// Whether a picture has begun and nothing says yet that it is lost or complete.
    var isOpen: Bool { timestamp != nil && !isFinished && !isDamaged }

    /// Takes the next event from the source's reorder buffer. Returns the picture it completed, if any,
    /// and whether the chain of reference pictures broke before that.
    mutating func consume(_ event: RTPReorderBuffer.Event) -> (picture: ReceivedPicture?, isBroken: Bool) {
        switch event {
        case .lost:
            // Whether the missing packets belonged to this picture or the next, the chain is broken.
            damage()
            lossBefore = true
            return (nil, true)
        case let .packet(packet, arrival):
            return consume(packet, at: arrival)
        }
    }

    /// Gives the open picture up.
    mutating func abandon() {
        if isOpen { damage() }
    }

    private mutating func consume(_ packet: RTPPacket, at arrival: Double) -> (picture: ReceivedPicture?, isBroken: Bool) {
        defer { lossBefore = false }
        var isBroken = false
        if packet.timestamp != timestamp {
            if isOpen {
                // The picture never ended, though no packet was lost.
                short += 1
                damage()
                isBroken = true
            }
            timestamp = packet.timestamp
            units = []
            fragment = Data()
            order = nil
            startsAfterLoss = lossBefore
            isDamaged = false
            isFinished = false
            packets = 0
            bytes = 0
        } else if isFinished {
            // Another packet for a picture that was already handed on.
            return (nil, false)
        }
        packets += 1
        bytes += packet.payload.count
        guard !isDamaged else { return (nil, isBroken) }
        guard bytes <= maximumBytes, append(packet.payload), !packet.marker || fragment.isEmpty else {
            damage()
            return (nil, true)
        }
        guard packet.marker, let last = units.lastIndex(where: \.isSlice) else { return (nil, isBroken) }
        isFinished = true
        var trailer: ControlTrailer?
        if last == units.count - 1, let parsed = ControlTrailer.parse(units[last], features: features) {
            trailer = parsed
            units[last] = units[last].dropLast(parsed.length)
        }
        let isRandomAccess = units.allSatisfy { !$0.isSlice || (16...21).contains($0.hevcType) }
        let picture = StreamPicture(tile: tile, units: units, trailer: trailer, isRandomAccess: isRandomAccess)
        units = []
        return (ReceivedPicture(picture: picture, timestamp: packet.timestamp, order: order ?? 0,
                                endsFrame: trailer?.endsFrame(in: features) ?? false, startsAfterLoss: startsAfterLoss,
                                arrival: arrival, packets: packets, bytes: bytes), isBroken)
    }

    /// Appends the NAL units of one payload. Returns false when the payload is malformed.
    private mutating func append(_ payload: Data) -> Bool {
        payload.withUnsafeBytes { (bytes: UnsafeRawBufferPointer) -> Bool in
            guard bytes.count >= 3 else { return false }
            let kind = (bytes[0] >> 1) & 63
            guard fragment.isEmpty || kind == 49 else { return false }
            switch kind {
            case 48:
                // Only the first unit has an order number: a device does not send the differences that
                // RFC 7798 puts in front of the others, because they all belong to one picture.
                guard var offset = skipOrder(in: bytes, at: 2), offset + 4 <= bytes.count else { return false }
                while offset + 2 <= bytes.count {
                    let size = Int(bytes.loadUnaligned(fromByteOffset: offset, as: UInt16.self).bigEndian)
                    offset += 2
                    guard size >= 2, offset + size <= bytes.count else { return false }
                    guard add(Data(bytes[offset..<(offset + size)])) else { return false }
                    offset += size
                }
                return offset == bytes.count
            case 49:
                let flags = bytes[2]
                guard flags & 63 < 48, flags & 192 != 192 else { return false }
                // RFC 7798 puts the order number into the first fragment only; a device repeats it in each.
                guard let offset = skipOrder(in: bytes, at: 3) else { return false }
                if flags & 128 != 0 {
                    guard fragment.isEmpty else { return false }
                    fragment = Data([(bytes[0] & 129) | ((flags & 63) << 1), bytes[1]])
                }
                // The headers, and at least one byte of the unit.
                guard offset < bytes.count, !fragment.isEmpty, fragment.hevcType == flags & 63,
                      fragment[fragment.startIndex + 1] == bytes[1] else { return false }
                fragment.append(contentsOf: bytes[offset...])
                if flags & 64 != 0 {
                    let unit = fragment
                    fragment = Data()
                    return add(unit)
                }
                return true
            case 50: // PACI is not negotiated
                return false
            default:
                guard isOrdered else { return add(Data(bytes)) }
                guard let offset = skipOrder(in: bytes, at: 2) else { return false }
                return add(Data(bytes[..<2]) + Data(bytes[offset...]))
            }
        }
    }

    /// Reads the order number at `offset`, when the units carry one, and returns the offset after it. Nil
    /// when it does not fit, or is not the one of the picture's other units.
    private mutating func skipOrder(in bytes: UnsafeRawBufferPointer, at offset: Int) -> Int? {
        guard isOrdered else { return offset }
        guard offset + 2 <= bytes.count else { return nil }
        let number = bytes.loadUnaligned(fromByteOffset: offset, as: UInt16.self).bigEndian
        guard order == nil || order == number else { return nil }
        order = number
        return offset + 2
    }

    /// Adds one NAL unit. Returns false when it is not one of this picture.
    private mutating func add(_ unit: Data) -> Bool {
        guard unit.count >= 2, units.count < Self.maximumUnits else { return false }
        if unit.isSlice {
            guard unit.count >= 3 else { return false }
            // The first slice of a picture says so. Anything else continues a picture whose start never
            // arrived, or starts another one.
            let isFirst = unit[unit.startIndex + 2] & 128 != 0
            guard isFirst != units.contains(where: \.isSlice) else { return false }
        }
        units.append(unit)
        return true
    }

    private mutating func damage() {
        if isOpen { damaged += 1 }
        isDamaged = true
        units = []
        fragment = Data()
    }
}

/// Puts the pictures of a stream together into frames.
///
/// With one picture per frame, every picture is a frame. A stream of `tiles` strips sends each strip from
/// an RTP source of its own, with its own sequence numbers, while all strips are one HEVC sequence: the
/// decoding order number they carry counts them through, over all sources. A frame is the strips with one
/// timestamp up to the one whose control trailer says it ends the frame. A strip that did not change is
/// left out and leaves no gap in the numbers, so a gap is always a strip that was lost.
///
/// After a loss no frame is handed on until a fresh one arrives, and `needsRefresh` asks the session to
/// request one.
struct StreamFrameAssembler {
    struct Counters: Equatable, Sendable {
        var frames = 0
        /// Pictures that lost a packet or came malformed.
        var damaged = 0
        /// Pictures that ended without a marker, though no packet was lost.
        var short = 0
        /// Frames held back because a reference picture before them was missing.
        var withheld = 0
    }

    let tiles: Int
    static let maximumFrameBytes = 16 << 20

    /// How long a missing strip is waited for once a later one is whole.
    var reorderDelay = RTPReorderBuffer().reorderDelay

    private(set) var needsRefresh = true
    private var assemblers: [StreamPictureAssembler]
    private var frames = 0
    private var withheld = 0
    /// Strips lost without a trace in their own source.
    private var missing = 0

    /// The strips that are not in a frame yet, by order number.
    private var waiting: [UInt16: ReceivedPicture] = [:]
    /// The order number the next frame starts with. Nil while a fresh frame is needed.
    private var next: UInt16?

    init(tiles: Int, features: StreamFeatureList) {
        let tiles = max(1, tiles)
        self.tiles = tiles
        assemblers = (0..<tiles).map {
            StreamPictureAssembler(tile: $0, features: features, isOrdered: tiles > 1, maximumBytes: Self.maximumFrameBytes / tiles)
        }
    }

    var counters: Counters {
        Counters(frames: frames, damaged: assemblers.reduce(missing) { $0 + $1.damaged },
                 short: assemblers.reduce(0) { $0 + $1.short }, withheld: withheld)
    }

    /// Takes the next event from the reorder buffer of source `tile` and returns the frames it completed.
    mutating func consume(_ event: RTPReorderBuffer.Event, from tile: Int = 0) -> [StreamFrame] {
        let (picture, isBroken) = assemblers[tile].consume(event)
        if isBroken { breakChain() }
        guard let picture else { return [] }
        return tiles == 1 ? single(picture) : join(picture)
    }

    /// The decoder could not decode a frame: wait for a fresh one.
    mutating func decoderFailed() {
        breakChain()
    }

    /// Whether a frame has begun and nothing says yet that it is lost or complete.
    var isFrameOpen: Bool { assemblers.contains(where: \.isOpen) || (next != nil && !waiting.isEmpty) }

    /// The rest of the open frame is not coming: give it up and wait for a fresh one.
    mutating func abandonFrame() {
        guard isFrameOpen else { return }
        for index in assemblers.indices { assemblers[index].abandon() }
        breakChain()
    }

    /// The time when a missing strip counts as lost, if one is being waited for.
    var deadline: Double? {
        guard var expected = next, !waiting.isEmpty else { return nil }
        while waiting[expected] != nil { expected &+= 1 }
        return waiting.values.filter { Self.distance(from: expected, to: $0.order) > 0 }.map(\.arrival).min().map { $0 + reorderDelay }
    }

    /// Gives up on a strip whose time is up. Call it when `deadline` passes.
    mutating func poll(at time: Double) -> [StreamFrame] {
        guard let deadline, time >= deadline else { return [] }
        missing += 1
        breakChain()
        return complete()
    }

    private mutating func breakChain() {
        needsRefresh = true
        next = nil
    }

    private mutating func single(_ picture: ReceivedPicture) -> [StreamFrame] {
        if needsRefresh, !picture.picture.isRandomAccess || !picture.hasItsStart {
            frames += 1
            withheld += 1
            return []
        }
        needsRefresh = false
        return [frame([picture])]
    }

    /// So many strips wait at most: those of eight frames.
    private var capacity: Int { 8 * tiles }

    private mutating func join(_ strip: ReceivedPicture) -> [StreamFrame] {
        if let next {
            let distance = Self.distance(from: next, to: strip.order)
            if (-capacity..<0).contains(distance) { return [] } // Too late: its frame was given up.
            if abs(distance) >= capacity { breakChain() }
        }
        waiting[strip.order] = strip
        let completed = complete()
        if needsRefresh { keepOnly(from: strip.order &- UInt16(capacity), through: strip.order &+ UInt16(capacity)) }
        return completed
    }

    /// Takes out the frames that are whole and whose turn it is.
    private mutating func complete() -> [StreamFrame] {
        var completed: [StreamFrame] = []
        if needsRefresh {
            let starts = waiting.values.filter { strip in
                guard strip.picture.tile == 0, strip.picture.isRandomAccess, let strips = strips(from: strip.order) else { return false }
                return strips.count == tiles && strips.allSatisfy(\.hasItsStart)
            }
            guard let start = starts.min(by: { $0.arrival < $1.arrival })?.order else { return [] }
            keepOnly(from: start, through: start &+ UInt16(capacity))
            next = start
            needsRefresh = false
        }
        while let first = next, let strips = strips(from: first) {
            for strip in strips { waiting[strip.order] = nil }
            next = first &+ UInt16(strips.count)
            completed.append(frame(strips))
        }
        return completed
    }

    /// The strips of the frame that starts with number `first`, if all of them are here.
    private func strips(from first: UInt16) -> [ReceivedPicture]? {
        var strips: [ReceivedPicture] = []
        var order = first
        while strips.count < tiles, let strip = waiting[order] {
            // The next frame has begun, so this one is over, whatever its last strip said.
            if let timestamp = strips.first?.timestamp, timestamp != strip.timestamp { return strips }
            strips.append(strip)
            if strip.endsFrame { return strips }
            order &+= 1
        }
        return strips.count == tiles ? strips : nil
    }

    /// Throws away the waiting strips with other numbers than these.
    private mutating func keepOnly(from first: UInt16, through last: UInt16) {
        for (order, strip) in waiting where order &- first > last &- first {
            waiting[order] = nil
            if strip.endsFrame { withheld += 1 }
        }
    }

    private mutating func frame(_ pictures: [ReceivedPicture]) -> StreamFrame {
        frames += 1
        return StreamFrame(timestamp: pictures[0].timestamp, pictures: pictures.map(\.picture),
                           isFresh: pictures[0].picture.isRandomAccess && pictures.count == tiles,
                           arrival: pictures.map(\.arrival).max() ?? 0,
                           packets: pictures.reduce(0) { $0 + $1.packets }, bytes: pictures.reduce(0) { $0 + $1.bytes })
    }

    /// How far `other` lies after `order`, both wrapping.
    private static func distance(from order: UInt16, to other: UInt16) -> Int {
        Int(Int16(bitPattern: other &- order))
    }
}
