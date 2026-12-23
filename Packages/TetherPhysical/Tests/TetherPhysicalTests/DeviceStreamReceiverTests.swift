import Foundation
import Testing
@testable import TetherPhysical

/// Builds packets and pictures for the receiver tests.
enum StreamSamples {
    static let sender: UInt32 = 7

    /// A slice NAL unit of `type` (19 is IDR, 1 a reference picture, 0 a non-reference picture).
    static func slice(_ type: UInt8, first: Bool = true, body: [UInt8] = [137, 82, 45, 128]) -> Data {
        Data([type << 1, 1, (first ? 128 : 0) | 0x11] + body)
    }

    static func packet(_ sequence: UInt16, _ payload: Data, time: UInt32, marker: Bool) -> RTPPacket {
        RTPPacket(sequence: sequence, timestamp: time, marker: marker, source: sender, payload: payload)
    }

    static func fragments(of unit: Data, size: Int) -> [Data] {
        let header = [UInt8](unit.prefix(2))
        let type = (header[0] >> 1) & 63
        let body = [UInt8](unit.dropFirst(2))
        var parts: [Data] = []
        var offset = 0
        while offset < body.count {
            let end = min(body.count, offset + size)
            var flags = type
            if offset == 0 { flags |= 128 }
            if end == body.count { flags |= 64 }
            parts.append(Data([(header[0] & 129) | (49 << 1), header[1], flags] + body[offset..<end]))
            offset = end
        }
        return parts
    }

    /// Packetizes frames of pictures: units up to `size` bytes go alone, longer ones in fragments.
    static func packets(frames: [[[Data]]], firstSequence: UInt16 = 0, size: Int = 1200,
                        markerPerPicture: Bool = false, timeStep: UInt32 = 400, firstTime: UInt32 = 1000) -> [RTPPacket] {
        var result: [RTPPacket] = []
        var sequence = firstSequence
        for (index, pictures) in frames.enumerated() {
            let time = firstTime &+ UInt32(index) &* timeStep
            for (pictureIndex, units) in pictures.enumerated() {
                var payloads: [Data] = []
                for unit in units {
                    payloads += unit.count > size ? fragments(of: unit, size: size) : [unit]
                }
                for (payloadIndex, payload) in payloads.enumerated() {
                    let lastOfPicture = payloadIndex == payloads.count - 1
                    let marker = lastOfPicture && (markerPerPicture || pictureIndex == pictures.count - 1)
                    result.append(packet(sequence, payload, time: time, marker: marker))
                    sequence &+= 1
                }
            }
        }
        return result
    }
}

struct ControlTrailerTests {
    let standard = StreamFeatureList("VRAE:0;SW:1;FLS")
    let remoteDesktop = DeviceStreamProfile.remoteDesktop.defaultFeatures

    @Test func readsTheFeatureList() {
        #expect(standard.bits == [0: "VRAE", 1: "SW"])
        #expect(standard.hasTrailer)
        #expect(remoteDesktop.bits == [4: "POSE", 2: "HTS", 0: "SW", 5: "POS", 1: "EOD", 3: "RR"])
        #expect(!StreamFeatureList("VRAE:0;SW:1").hasTrailer)
        #expect(StreamFeatureList("").bits.isEmpty)
    }

    /// The trailers a device sent in the standard profile, as the older resolution test has them.
    @Test func readsTheCodedSizeOfTheStandardProfile() throws {
        let slice = Data([2, 1, 137, 82, 45, 128])
        let tag: [UInt8] = [5, 118, 7, 242, 3]
        for (dimensions, separator, expected) in [
            ([5, 128, 8, 0], [0, 3, 0, 0, 3, 0], PanelResolution(width: 1408, height: 2048)),
            ([4, 32, 6, 0], [0, 0, 3, 0, 0], PanelResolution(width: 1056, height: 1536)),
            ([2, 208, 5, 0], [0, 3, 0, 0, 3, 0], PanelResolution(width: 720, height: 1280)),
            ([5, 128, 7, 224], [0, 0, 3, 0, 0], PanelResolution(width: 1408, height: 2016)),
        ] as [([UInt8], [UInt8], PanelResolution)] {
            let unit = slice + Data(dimensions + separator + tag)
            let trailer = try #require(ControlTrailer.parse(unit, features: standard))
            #expect(trailer.resolution == expected)
            #expect(trailer.control == 3)
            #expect(trailer.payloads["SW"] == Data([0, 0, 0, 0, 5, 118, 7, 242]))
            #expect(unit.dropLast(trailer.length) == slice)
        }
    }

    @Test func readsFlagsAndPayloadsInBitOrder() throws {
        let slice = Data([2, 1, 137, 82, 45, 128])
        // SW (bit 0), EOD (bit 1, no payload), POS (bit 5): control 0b100011.
        let sw: [UInt8] = [1, 2, 3, 4, 5, 6, 7, 8]
        let position: [UInt8] = [0, 2, 9]
        let unit = slice + Data(sw + position + [0x23])
        let trailer = try #require(ControlTrailer.parse(unit, features: remoteDesktop))
        #expect(trailer.payloads == ["SW": Data(sw), "POS": Data(position), "EOD": Data()])
        #expect(trailer.endsFrame(in: remoteDesktop))
        #expect(unit.dropLast(trailer.length) == slice)
        // A bare control byte.
        let bare = try #require(ControlTrailer.parse(slice + Data([0]), features: remoteDesktop))
        #expect(bare.length == 1 && !bare.endsFrame(in: remoteDesktop))
    }

    @Test func rejectsTrailersThatDoNotFit() {
        let slice = Data([2, 1, 137, 82, 45, 128])
        // Bit 7, a bit no feature uses, a payload longer than the unit, and no FLS.
        #expect(ControlTrailer.parse(slice + Data([0x80]), features: standard) == nil)
        #expect(ControlTrailer.parse(slice + Data([0x04]), features: standard) == nil)
        #expect(ControlTrailer.parse(Data([2, 1, 0, 0, 1, 2, 3]), features: standard) == nil)
        #expect(ControlTrailer.parse(slice + Data([0]), features: StreamFeatureList("SW:0")) == nil)
        // A coded size that is odd.
        #expect(ControlTrailer.parse(slice + Data([5, 127, 8, 0, 1]), features: standard) == nil)
    }

    @Test func dropsTheEmulationPreventionByteInFrontOfTheTrailer() throws {
        // Slice data ending in two zeros, then a trailer whose first byte is 2: the sender
        // escaped it.
        let unit = Data([2, 1, 137, 0, 0, 3, 2, 208, 5, 0, 1])
        let trailer = try #require(ControlTrailer.parse(unit, features: standard))
        #expect(trailer.resolution == PanelResolution(width: 720, height: 1280))
        #expect(unit.dropLast(trailer.length) == Data([2, 1, 137, 0, 0]))
    }
}

struct RTPReorderBufferTests {
    private func packet(_ sequence: UInt16, time: UInt32 = 1) -> RTPPacket {
        StreamSamples.packet(sequence, Data([2, 1, 128]), time: time, marker: true)
    }

    private func sequences(_ events: [RTPReorderBuffer.Event]) -> [Int] {
        events.map {
            switch $0 {
            case let .packet(packet, _): Int(packet.sequence)
            case let .lost(count): -count
            }
        }
    }

    @Test func parsesHeadersExtensionsAndPadding() throws {
        let bytes: [UInt8] = [0xb1, 0xe4, 0x12, 0x34, 0, 0, 0x5d, 0xc0, 0, 0, 0, 7, 0, 0, 0, 9,
                              0xbe, 0xde, 0, 1, 1, 2, 3, 4, 40, 1, 137, 0, 2]
        let packet = try #require(bytes.withUnsafeBytes { RTPPacket($0) })
        #expect(packet.sequence == 0x1234 && packet.timestamp == 24000 && packet.marker)
        #expect(packet.payloadType == 100 && packet.source == 7)
        #expect(packet.payload == Data([40, 1, 137]))
        #expect([UInt8]([0x81, 0xc9, 0, 1, 0, 0, 0, 7]).withUnsafeBytes { RTPPacket($0) } == nil)
        #expect([UInt8](bytes.prefix(11)).withUnsafeBytes { RTPPacket($0) } == nil)
    }

    @Test func putsReorderedPacketsBackInOrder() {
        var buffer = RTPReorderBuffer()
        var delivered: [Int] = []
        for number: UInt16 in [10, 13, 11, 12, 16, 14, 15] {
            delivered += sequences(buffer.insert(packet(number), at: 0))
        }
        #expect(delivered == [10, 11, 12, 13, 14, 15, 16])
        #expect(buffer.counters.lost == 0 && buffer.counters.reordered == 4)
    }

    @Test func declaresLossAfterTheDelayOrTheWindow() {
        var buffer = RTPReorderBuffer()
        buffer.reorderPackets = 4
        buffer.reorderDelay = 0.03
        let events1 = sequences(buffer.insert(packet(1), at: 0))
        #expect(events1 == [1])
        let events2 = sequences(buffer.insert(packet(3), at: 0.001))
        #expect(events2.isEmpty)
        #expect(buffer.deadline == 0.031)
        let events3 = sequences(buffer.poll(at: 0.02))
        #expect(events3.isEmpty)
        let events4 = sequences(buffer.poll(at: 0.031))
        #expect(events4 == [-1, 3])
        // Packet 2 turns up after all: late, and not delivered.
        let events5 = sequences(buffer.insert(packet(2), at: 0.04))
        #expect(events5.isEmpty)
        #expect(buffer.counters.late == 1)
        // A window of four later packets settles a gap without waiting.
        var delivered: [Int] = []
        for number: UInt16 in [6, 7, 8, 9] { delivered += sequences(buffer.insert(packet(number), at: 0.05)) }
        #expect(delivered == [-2, 6, 7, 8, 9])
        #expect(buffer.counters.lost == 3)
    }

    @Test func dropsDuplicatesAndFollowsTheWrap() {
        var buffer = RTPReorderBuffer()
        var delivered: [Int] = []
        for number: UInt16 in [65534, 65535, 65535, 1, 0, 1, 2] {
            delivered += sequences(buffer.insert(packet(number), at: 0))
        }
        #expect(delivered == [65534, 65535, 0, 1, 2])
        #expect(buffer.counters.duplicates == 2 && buffer.counters.lost == 0)
    }

    @Test func startsOverWhenTheSequenceJumps() {
        var buffer = RTPReorderBuffer()
        buffer.capacity = 100
        _ = buffer.insert(packet(1), at: 0)
        _ = buffer.insert(packet(3), at: 0)
        let events6 = sequences(buffer.insert(packet(30_000), at: 0))
        // Packet 3, which was waiting for packet 2, goes with everything after it.
        #expect(events6 == [-(30_000 - 2), 30_000])
        #expect(buffer.counters.lost == 30_000 - 2)
        #expect(buffer.counters.resynchronized == 1)
        let events7 = sequences(buffer.insert(packet(30_001), at: 0))
        #expect(events7 == [30_001])
    }

    @Test func aJumpWhileNothingWaitsIsALossToo() {
        var buffer = RTPReorderBuffer()
        buffer.capacity = 100
        _ = buffer.insert(packet(1), at: 0)
        let events = sequences(buffer.insert(packet(5000), at: 0))
        #expect(events == [-4998, 5000])
        #expect(buffer.counters.lost == 4998)
    }

    /// The first packet after the gap starts a picture and looks whole, but builds on ones that never
    /// arrived.
    @Test func aPictureRightAfterAJumpIsNotDecodedUnlessItIsFresh() {
        var receiver = DeviceStreamReceiver(sender: StreamSamples.sender, receiver: 9, profile: .standard,
                                            tiles: 1, features: StreamFeatureList(""))
        func shown(_ sequence: UInt16, _ time: UInt32, _ units: [Data], at now: Double) -> Int {
            units.enumerated().reduce(0) { count, item in
                let datagram = StillScreenTests.datagram(sequence &+ UInt16(item.offset), time: time, item.element,
                                                         marker: item.offset == units.count - 1)
                return count + datagram.withUnsafeBytes { receiver.receive($0, at: now) }.count
            }
        }
        let sets = [Data([64, 1, 9]), Data([66, 1, 8]), Data([68, 1, 7])]
        let opening = shown(1, 1000, sets + [StreamSamples.slice(19)], at: 0)
        #expect(opening == 1)
        #expect(!receiver.needsRefresh)
        let dependent = shown(20_000, 9000, [StreamSamples.slice(1)], at: 1)
        #expect(dependent == 0)
        #expect(receiver.needsRefresh)
        let fresh = shown(20_001, 9400, sets + [StreamSamples.slice(19)], at: 1.1)
        #expect(fresh == 1)
        #expect(!receiver.needsRefresh)
    }

    @Test func neverHoldsMoreThanItsCapacity() {
        var buffer = RTPReorderBuffer()
        buffer.capacity = 16
        buffer.reorderPackets = 1000
        buffer.reorderDelay = 1000
        _ = buffer.insert(packet(0), at: 0)
        for number in 2...200 {
            _ = buffer.insert(packet(UInt16(number)), at: 0)
            #expect(buffer.waitingCount <= 16)
        }
        #expect(buffer.counters.lost == 1)
    }
}

struct StreamFrameAssemblerTests {
    let features = StreamFeatureList("")

    private func run(_ assembler: inout StreamFrameAssembler, _ packets: [RTPPacket]) -> [StreamFrame] {
        packets.compactMap { assembler.consume(.packet($0, arrival: 0)) }
    }

    @Test func assemblesSingleAggregatedAndFragmentedUnits() throws {
        var assembler = StreamFrameAssembler(tiles: 1, features: features)
        let parameters = [Data([64, 1, 9]), Data([66, 1, 8]), Data([68, 1, 7])]
        var aggregate = Data([96, 1])
        for unit in parameters { aggregate += Data([0, UInt8(unit.count)]) + unit }
        let key = StreamSamples.slice(19, body: Array(repeating: 9, count: 3000))
        let packets = [StreamSamples.packet(65535, aggregate, time: 1, marker: false)]
            + StreamSamples.packets(frames: [[[key]]], firstSequence: 0, firstTime: 1)
        let frames = run(&assembler, packets)
        let frame = try #require(frames.first)
        #expect(frames.count == 1)
        #expect(frame.pictures.count == 1)
        #expect(frame.pictures[0].units == parameters + [key])
        #expect(frame.pictures[0].isRandomAccess)
        #expect(!assembler.needsRefresh)
    }

    @Test func splitsStripsAtTheirFirstSliceWhicheverWayTheMarkerIsSet() throws {
        for markerPerPicture in [false, true] {
            var assembler = StreamFrameAssembler(tiles: 4, features: features)
            let key = (0..<4).map { _ in [StreamSamples.slice(19)] }
            let next = (0..<4).map { _ in [StreamSamples.slice(1, body: Array(repeating: 1, count: 1500))] }
            let frames = run(&assembler, StreamSamples.packets(frames: [key, next], markerPerPicture: markerPerPicture))
            #expect(frames.count == 2)
            #expect(frames.map(\.pictures.count) == [4, 4])
            #expect(frames[1].pictures.map(\.tile) == [0, 1, 2, 3])
            #expect(frames[0].pictures.allSatisfy { $0.isRandomAccess })
        }
    }

    @Test func endsAFrameWhereTheTrailerSaysSo() throws {
        let features = DeviceStreamProfile.remoteDesktop.defaultFeatures
        var assembler = StreamFrameAssembler(tiles: 4, features: features)
        // Every strip carries a control byte; the last has EOD (bit 1).
        let pictures = (0..<4).map { [StreamSamples.slice(19) + Data([$0 == 3 ? 2 : 0])] }
        let frames = run(&assembler, StreamSamples.packets(frames: [pictures], markerPerPicture: true))
        let frame = try #require(frames.first)
        #expect(frame.pictures.map { $0.units.last } == Array(repeating: StreamSamples.slice(19), count: 4))
        #expect(frame.pictures.last?.trailer?.endsFrame(in: features) == true)
    }

    @Test func holdsFramesBackAfterALossUntilEveryStripIsFresh() {
        var assembler = StreamFrameAssembler(tiles: 2, features: features)
        let key = [[StreamSamples.slice(19)], [StreamSamples.slice(19)]]
        let delta = [[StreamSamples.slice(1)], [StreamSamples.slice(1)]]
        let mixed = [[StreamSamples.slice(19)], [StreamSamples.slice(1)]]
        let packets = StreamSamples.packets(frames: [key, delta, delta, mixed, key, delta])
        var shown: [Int] = []
        for (index, packet) in packets.enumerated() {
            // Lose the first strip of the second frame.
            if index == 2 {
                _ = assembler.consume(.lost(count: 1))
                continue
            }
            if let frame = assembler.consume(.packet(packet, arrival: 0)) { shown.append(Int((frame.timestamp - 1000) / 400)) }
        }
        #expect(shown == [0, 4, 5])
        #expect(assembler.counters.withheld == 2)
        #expect(!assembler.needsRefresh)
    }

    /// The packet lost before a fresh picture may have been its first one, with the parameter sets:
    /// what is left looks whole, but could be decoded with the wrong ones.
    @Test func aFreshPictureRightAfterALossNeedsItsParameterSets() {
        let sets = [Data([64, 1, 9]), Data([66, 1, 8]), Data([68, 1, 7])]
        for complete in [false, true] {
            var assembler = StreamFrameAssembler(tiles: 1, features: features)
            let key = complete ? sets + [StreamSamples.slice(19)] : [StreamSamples.slice(19)]
            let first = run(&assembler, StreamSamples.packets(frames: [[sets + [StreamSamples.slice(19)]]]))
            #expect(first.count == 1)
            _ = assembler.consume(.lost(count: 1))
            let second = run(&assembler, StreamSamples.packets(frames: [[key]], firstSequence: 9, firstTime: 5000))
            #expect(second.count == (complete ? 1 : 0))
            #expect(assembler.needsRefresh == !complete)
            // Without a loss in front of it, a picture that leaves its sets out is whole.
            let third = run(&assembler, StreamSamples.packets(frames: [[[StreamSamples.slice(19)]]], firstSequence: 20, firstTime: 9000))
            #expect(third.count == 1)
        }
    }

    @Test func aDecoderFailureAlsoWaitsForAFreshPicture() {
        var assembler = StreamFrameAssembler(tiles: 1, features: features)
        let frames: [[[Data]]] = [[[StreamSamples.slice(19)]], [[StreamSamples.slice(1)]], [[StreamSamples.slice(1)]], [[StreamSamples.slice(19)]]]
        let packets = StreamSamples.packets(frames: frames)
        let result1 = assembler.consume(.packet(packets[0], arrival: 0))
        #expect(result1 != nil)
        assembler.decoderFailed()
        let result2 = assembler.consume(.packet(packets[1], arrival: 0))
        #expect(result2 == nil)
        let result3 = assembler.consume(.packet(packets[2], arrival: 0))
        #expect(result3 == nil)
        let result4 = assembler.consume(.packet(packets[3], arrival: 0))
        #expect(result4 != nil)
    }

    @Test func aFrameMissingStripsIsNeverShown() {
        var assembler = StreamFrameAssembler(tiles: 4, features: features)
        let three = (0..<3).map { _ in [StreamSamples.slice(19)] }
        let four = (0..<4).map { _ in [StreamSamples.slice(19)] }
        let frames = run(&assembler, StreamSamples.packets(frames: [three, four]))
        #expect(frames.count == 1)
        #expect(frames.first?.timestamp == 1400)
        #expect(assembler.counters.short == 1)
    }

    @Test func rejectsMalformedPayloadsAndOrphanFragments() {
        var assembler = StreamFrameAssembler(tiles: 1, features: features)
        let key = StreamSamples.slice(19, body: Array(repeating: 5, count: 100))
        let parts = StreamSamples.fragments(of: key, size: 40)
        // The middle fragment of a unit whose start was never seen.
        let result5 = assembler.consume(.packet(StreamSamples.packet(1, parts[1], time: 5, marker: false), arrival: 0))
        #expect(result5 == nil)
        let result6 = assembler.consume(.packet(StreamSamples.packet(2, parts[2], time: 5, marker: true), arrival: 0))
        #expect(result6 == nil)
        #expect(assembler.counters.damaged == 1)
        // An aggregation packet whose length runs past its end.
        let result7 = assembler.consume(.packet(StreamSamples.packet(3, Data([96, 1, 0, 9, 40, 1]), time: 6, marker: true), arrival: 0))
        #expect(result7 == nil)
        // A slice that continues a picture whose first slice is missing.
        let result8 = assembler.consume(.packet(StreamSamples.packet(4, StreamSamples.slice(19, first: false), time: 7, marker: true), arrival: 0))
        #expect(result8 == nil)
        let result9 = assembler.consume(.packet(StreamSamples.packet(5, key, time: 8, marker: true), arrival: 0))
        #expect(result9 != nil)
    }

    /// Each time the unit's bytes are all there, and one more fragment brings none: RFC 7798 has no such.
    @Test(arguments: ["start", "middle", "end"])
    func refusesAFragmentWithoutAPayload(empty: String) {
        let key = StreamSamples.slice(19, body: Array(repeating: 5, count: 100))
        var parts = StreamSamples.fragments(of: key, size: 40)
        func fragment(_ part: Data, flags: UInt8, body: Bool) -> Data {
            Data([part[0], part[1], (part[2] & 63) | flags]) + (body ? part.dropFirst(3) : Data())
        }
        switch empty {
        case "start":
            parts.insert(fragment(parts[0], flags: 128, body: false), at: 0)
            parts[1] = fragment(parts[1], flags: 0, body: true)
        case "middle":
            parts.insert(fragment(parts[1], flags: 0, body: false), at: 1)
        default:
            parts.append(fragment(parts[2], flags: 64, body: false))
            parts[2] = fragment(parts[2], flags: 0, body: true)
        }
        var assembler = StreamFrameAssembler(tiles: 1, features: features)
        let refused = run(&assembler, parts.enumerated().map {
            StreamSamples.packet(UInt16($0.offset), $0.element, time: 5, marker: $0.offset == parts.count - 1)
        })
        #expect(refused.isEmpty)
        #expect(assembler.counters.damaged == 1)
        let next = run(&assembler, StreamSamples.packets(frames: [[[key]]], firstSequence: 9, size: 40, firstTime: 6))
        #expect(next.count == 1)
    }

    @Test func aLatePacketCannotJoinTheNextFrame() {
        var assembler = StreamFrameAssembler(tiles: 1, features: features)
        let frames = StreamSamples.packets(frames: [[[StreamSamples.slice(19)]], [[StreamSamples.slice(1)]]])
        let result10 = assembler.consume(.packet(frames[0], arrival: 0))
        #expect(result10 != nil)
        // A repeat of the finished frame's packet is ignored, and the next frame is intact.
        let result11 = assembler.consume(.packet(frames[0], arrival: 0))
        #expect(result11 == nil)
        let result12 = assembler.consume(.packet(frames[1], arrival: 0))
        #expect(result12 != nil)
        #expect(assembler.counters.damaged == 0)
    }
}

struct RTCPFeedbackTests {
    @Test func reportsLossJitterAndTheLastSenderReport() {
        var statistics = ReceptionStatistics()
        // 10 packets expected, 8 received, one every 1/60 s with no jitter.
        for (index, number) in [100, 101, 102, 104, 105, 106, 108, 109].enumerated() {
            statistics.packet(extendedSequence: Int64(number), timestamp: UInt32(400 * number), arrival: Double(number) / 60)
            _ = index
        }
        let report: [UInt8] = [0x80, 200, 0, 6, 0, 0, 0, 7, 0xaa, 0xbb, 0x12, 0x34, 0x56, 0x78, 0xcc, 0xdd] + Array(repeating: 0, count: 12)
        report.withUnsafeBytes { statistics.senderReport($0, at: 2) }
        let block = statistics.reportBlock(source: 7, at: 2.5)
        #expect(block[0] == 7)
        #expect(block[1] >> 24 == 51) // 2 of 10 lost: 0.2 * 256
        #expect(block[1] & 0xffffff == 2)
        #expect(block[2] == 109)
        #expect(block[3] == 0)
        #expect(block[4] == 0x1234_5678)
        #expect(block[5] == 32768) // half a second in 1/65536 s
        // The next interval counts from here.
        statistics.packet(extendedSequence: 110, timestamp: 44000, arrival: 110.0 / 60)
        #expect(statistics.reportBlock(source: 7, at: 3)[1] >> 24 == 0)
        let words = RTCPFeedback.receiverReport(receiver: 9, block: block)
        #expect(words.count == 11 && words[0] == 0x81c9_0007 && words[8] == 0x81ca_0002)
    }

    /// The highest sequence number in the report that goes out, with the wraps above it (RFC 3550,
    /// section 6.4.1): a sender takes a wrong count of wraps for packets it never sent.
    @Test(arguments: [
        ([5, 6, 7], 7),
        ([65534, 65535, 0, 1], 0x1_0001),
        // The first packet to arrive overtook the one before it, which is then too late to use.
        ([0, 65535, 1], 1),
        ([1, 0, 2], 2),
    ] as [([UInt16], UInt32)])
    func theReportCountsWrapsFromZero(sequences: [UInt16], highest: UInt32) throws {
        var receiver = DeviceStreamReceiver(sender: StreamSamples.sender, receiver: 9, profile: .standard, tiles: 1, features: StreamFeatureList(""))
        for (index, sequence) in sequences.enumerated() {
            let datagram = StillScreenTests.datagram(sequence, time: UInt32(index) * 400, StreamSamples.slice(19))
            _ = datagram.withUnsafeBytes { receiver.receive($0, at: Double(index) / 60) }
        }
        let feedback = receiver.tick(at: 1).feedback
        let report = try #require(feedback.first { $0[0] == 0x81c9_0007 })
        #expect(report[2] == StreamSamples.sender)
        #expect(report[3] == 0)
        #expect(report[4] == highest)
    }

    @Test func jitterGrowsWithUnevenArrival() {
        var statistics = ReceptionStatistics()
        for index in 0..<200 {
            let wobble = index.isMultiple(of: 2) ? 0.0 : 0.010
            statistics.packet(extendedSequence: Int64(index), timestamp: UInt32(index * 400), arrival: Double(index) / 60 + wobble)
        }
        // About 240 ticks (10 ms at 24 kHz) of alternating delay.
        #expect((200...260).contains(statistics.jitter))
    }

    @Test func spacesOutRefreshRequestsAndEscalates() {
        var requests = RefreshRequests()
        var sent: [(Double, RefreshRequests.Request)] = []
        for step in 0..<400 {
            let time = Double(step) / 100
            if let request = requests.update(needed: true, at: time) { sent.append((time, request)) }
        }
        // Each pause is twice the last, up to 1.6 s (the loop ticks every 10 ms).
        let expected = [0, 0.2, 0.6, 1.4, 3.0]
        #expect(sent.count == expected.count)
        #expect(zip(sent.map(\.0), expected).allSatisfy { abs($0 - $1) < 0.05 })
        #expect(sent.prefix(3).allSatisfy { $0.1 == .pictureLoss })
        #expect(sent[3].1 == .fullIntra(sequence: 1) && sent[4].1 == .fullIntra(sequence: 2))
        let result13 = requests.update(needed: false, at: 4)
        #expect(result13 == nil)
        let result14 = requests.update(needed: true, at: 4.01)
        #expect(result14 == .pictureLoss)
    }
}

struct DecodeBacklogTests {
    private func frame(_ time: UInt32, type: UInt8 = 1) -> StreamFrame {
        StreamFrame(timestamp: time, pictures: [StreamPicture(tile: 0, units: [StreamSamples.slice(type)], trailer: nil,
                                                              isRandomAccess: type >= 16)],
                    arrival: 0, packets: 1, bytes: 10)
    }

    @Test func showsOnlyTheNewestButDecodesEveryReference() {
        var backlog = DecodeBacklog(capacity: 8)
        for time: UInt32 in [1, 2, 3] {
            let accepted = backlog.push(frame(time))
            #expect(accepted)
        }
        let fourth = backlog.push(frame(4, type: 0))
        let fifth = backlog.push(frame(5))
        #expect(fourth && fifth)
        var order: [(UInt32, Bool)] = []
        while let next = backlog.pop() { order.append((next.frame.timestamp, next.display)) }
        #expect(order.map(\.0) == [1, 2, 3, 5])
        #expect(order.map(\.1) == [false, false, false, true])
        #expect(backlog.dropped == 1)
    }

    @Test func emptiesItselfWhenItOverflows() {
        var backlog = DecodeBacklog(capacity: 3)
        for time: UInt32 in [1, 2, 3] {
            let accepted = backlog.push(frame(time))
            #expect(accepted)
        }
        let overflowed = !backlog.push(frame(4))
        #expect(overflowed)
        #expect(backlog.isEmpty && backlog.overflows == 1 && backlog.dropped == 4)
    }
}
