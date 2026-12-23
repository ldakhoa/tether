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
    let pictures: [StreamPicture]
    /// When the frame's last packet arrived, on the clock the receiver is driven with.
    let arrival: Double
    let packets: Int
    let bytes: Int
}

/// Turns packets in sequence order into frames, following RFC 7798 (single NAL units,
/// aggregation packets and fragmentation units).
///
/// A frame is every packet with one RTP timestamp. It is complete when a packet with the marker
/// bit has arrived and it holds `tiles` pictures (a picture starts at a slice whose
/// `first_slice_segment_in_pic_flag` is set), or when its last picture's control trailer says it
/// ends the frame. Any lost packet, any malformed one and any picture that starts mid-way break the
/// chain of reference pictures; after that no frame is handed on until one arrives whose every
/// picture is a random access picture, and `needsRefresh` asks the session to request one. When
/// packets were lost just before that frame, it must also begin with its parameter sets: otherwise
/// they may be what was lost.
struct StreamFrameAssembler {
    struct Counters: Equatable, Sendable {
        var frames = 0
        var damaged = 0
        /// Frames that ended with fewer strips than negotiated, without a lost packet.
        var short = 0
        /// Frames held back because a reference picture before them was missing.
        var withheld = 0
    }

    let tiles: Int
    let features: StreamFeatureList
    static let maximumFrameBytes = 16 << 20
    static let maximumUnits = 512

    private(set) var needsRefresh = true
    private(set) var counters = Counters()

    private var timestamp: UInt32?
    private var pictures: [StreamPicture] = []
    private var units: [Data] = []
    private var fragment = Data()
    /// Whether packets were lost just before the next one, and just before this frame's first one.
    private var lossBefore = false
    private var startsAfterLoss = false
    private var damaged = false
    private var finished = false
    private var marker = false
    private var packets = 0
    private var bytes = 0

    init(tiles: Int, features: StreamFeatureList) {
        self.tiles = max(1, tiles)
        self.features = features
    }

    /// Takes the next event from the reorder buffer and returns a frame when one completes.
    mutating func consume(_ event: RTPReorderBuffer.Event) -> StreamFrame? {
        switch event {
        case .lost:
            // Whether the missing packets belonged to this frame or the next, the chain of
            // reference pictures is broken.
            damage()
            lossBefore = true
            return nil
        case let .packet(packet, arrival):
            return consume(packet, at: arrival)
        }
    }

    /// The decoder could not decode a frame: wait for a random access picture.
    mutating func decoderFailed() {
        needsRefresh = true
    }

    /// Whether a frame has begun and nothing says yet that it is lost or complete.
    var isFrameOpen: Bool { timestamp != nil && !finished && !damaged }

    /// The rest of the open frame is not coming: give it up and wait for a random access picture.
    mutating func abandonFrame() {
        if isFrameOpen { damage() }
    }

    private mutating func consume(_ packet: RTPPacket, at arrival: Double) -> StreamFrame? {
        defer { lossBefore = false }
        if packet.timestamp != timestamp {
            if timestamp != nil, !finished {
                // The frame never completed. Without a lost packet that means strips were left
                // out, which this receiver cannot place.
                if !damaged { counters.short += 1 }
                damage()
            }
            timestamp = packet.timestamp
            pictures = []
            units = []
            fragment = Data()
            startsAfterLoss = lossBefore
            damaged = false
            finished = false
            marker = false
            packets = 0
            bytes = 0
        } else if finished {
            // Another packet for a frame that was already handed on.
            return nil
        }
        packets += 1
        bytes += packet.payload.count
        guard !damaged else { return nil }
        guard bytes <= Self.maximumFrameBytes, append(packet.payload) else {
            damage()
            return nil
        }
        if packet.marker {
            guard fragment.isEmpty else {
                damage()
                return nil
            }
            marker = true
            closePicture()
        }
        guard !damaged else { return nil }
        let ended = pictures.last?.trailer?.endsFrame(in: features) ?? false
        guard marker, pictures.count >= tiles || ended else { return nil }
        return finish(at: arrival)
    }

    /// Appends the NAL units of one payload. Returns false when the payload is malformed.
    private mutating func append(_ payload: Data) -> Bool {
        payload.withUnsafeBytes { (bytes: UnsafeRawBufferPointer) -> Bool in
            guard bytes.count >= 3 else { return false }
            let kind = (bytes[0] >> 1) & 63
            guard fragment.isEmpty || kind == 49 else { return false }
            switch kind {
            case 48:
                var offset = 2
                guard bytes.count >= 6 else { return false }
                while offset + 2 <= bytes.count {
                    let size = Int(bytes.loadUnaligned(fromByteOffset: offset, as: UInt16.self).bigEndian)
                    offset += 2
                    guard size >= 2, offset + size <= bytes.count else { return false }
                    guard add(Data(bytes[offset..<(offset + size)])) else { return false }
                    offset += size
                }
                return offset == bytes.count
            case 49:
                // The two header bytes, the fragment's own, and at least one of the unit.
                guard bytes.count >= 4 else { return false }
                let flags = bytes[2]
                guard flags & 63 < 48, flags & 192 != 192 else { return false }
                if flags & 128 != 0 {
                    guard fragment.isEmpty else { return false }
                    fragment = Data([(bytes[0] & 129) | ((flags & 63) << 1), bytes[1]])
                }
                guard !fragment.isEmpty, (fragment[fragment.startIndex] >> 1) & 63 == flags & 63,
                      fragment[fragment.startIndex + 1] == bytes[1] else { return false }
                fragment.append(contentsOf: bytes[3...])
                if flags & 64 != 0 {
                    let unit = fragment
                    fragment = Data()
                    return add(unit)
                }
                return true
            case 50: // PACI is not negotiated
                return false
            default:
                return add(Data(bytes))
            }
        }
    }

    /// Adds one NAL unit, starting a new picture at a first slice.
    private mutating func add(_ unit: Data) -> Bool {
        guard unit.count >= 2, units.count + pictures.count < Self.maximumUnits else { return false }
        let kind = (unit[unit.startIndex] >> 1) & 63
        if kind < 32 {
            guard unit.count >= 3 else { return false }
            let first = unit[unit.startIndex + 2] & 128 != 0
            let hasSlice = units.contains { ($0[$0.startIndex] >> 1) & 63 < 32 }
            if first, hasSlice { closePicture() }
            // A slice that continues a picture whose start never arrived.
            if !first, !units.contains(where: { ($0[$0.startIndex] >> 1) & 63 < 32 }) { return false }
        } else if [32, 33, 34, 35, 39].contains(kind), units.contains(where: { ($0[$0.startIndex] >> 1) & 63 < 32 }) {
            // Parameter sets, delimiters and prefix SEI after a slice open the next picture.
            closePicture()
        }
        units.append(unit)
        return true
    }

    /// Ends the picture collected so far, if it has a slice.
    private mutating func closePicture() {
        guard let last = units.lastIndex(where: { ($0[$0.startIndex] >> 1) & 63 < 32 }) else { return }
        var picture = units
        units = []
        var trailer: ControlTrailer?
        if last == picture.count - 1, let parsed = ControlTrailer.parse(picture[last], features: features) {
            trailer = parsed
            picture[last] = picture[last].dropLast(parsed.length)
        }
        let slices = picture.filter { ($0[$0.startIndex] >> 1) & 63 < 32 }
        let randomAccess = slices.allSatisfy { (16...21).contains(($0[$0.startIndex] >> 1) & 63) }
        guard pictures.count < tiles else {
            // More strips than negotiated.
            damage()
            return
        }
        pictures.append(StreamPicture(tile: pictures.count, units: picture, trailer: trailer, isRandomAccess: randomAccess))
    }

    private mutating func finish(at arrival: Double) -> StreamFrame? {
        finished = true
        counters.frames += 1
        if pictures.count < tiles {
            // The sender ended the frame early; strips left out cannot be placed.
            counters.short += 1
            needsRefresh = true
            return nil
        }
        if needsRefresh {
            guard pictures.allSatisfy(\.isRandomAccess), !startsAfterLoss || beginsWithParameterSets else {
                counters.withheld += 1
                return nil
            }
            needsRefresh = false
        }
        return StreamFrame(timestamp: timestamp ?? 0, pictures: pictures, arrival: arrival, packets: packets, bytes: bytes)
    }

    private var beginsWithParameterSets: Bool {
        guard let units = pictures.first?.units else { return false }
        let kinds = units.map { ($0[$0.startIndex] >> 1) & 63 }
        return [32, 33, 34].allSatisfy(kinds.contains)
    }

    private mutating func damage() {
        if timestamp != nil, !finished, !damaged { counters.damaged += 1 }
        damaged = true
        needsRefresh = true
        units = []
        fragment = Data()
    }
}
