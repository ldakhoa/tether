import Foundation
import Testing
@testable import TetherPhysical

/// Strips from sources of their own, put together into frames by their decoding order numbers.
struct StreamStripTests {
    typealias Event = (event: RTPReorderBuffer.Event, tile: Int)

    static let features = DeviceStreamProfile.remoteDesktop.defaultFeatures
    static let sets = [Data([64, 1, 9]), Data([66, 1, 8]), Data([68, 1, 7])]

    /// One frame's strips as the packets of their sources. The last one ends the frame.
    struct Strips {
        var sequences: [UInt16] = [10, 500, 65_535, 3]
        var order: UInt16 = 100
        var time: UInt32 = 1000

        /// The events of a frame made of `tiles`, one array for each strip.
        mutating func frame(_ tiles: [Int] = [0, 1, 2, 3], key: Bool = false, marksEnd: Bool = true, at arrival: Double = 0) -> [[Event]] {
            defer { time += 400 }
            return tiles.map { tile in
                var body = [UInt8](repeating: UInt8(tile + 1), count: 90)
                body.append(tile == tiles.last && marksEnd ? 2 : 0) // The control byte; bit 1 is EOD.
                let slice = StreamSamples.slice(key && tile == 0 ? 19 : 1, body: body)
                let number = Data([UInt8(order >> 8), UInt8(order & 255)])
                var payloads = StreamSamples.fragments(of: slice, size: 40)
                for index in payloads.indices { payloads[index].insert(contentsOf: number, at: 3) }
                if key {
                    payloads.insert(StreamStripTests.sets.reduce(Data([96, 1]) + number) { $0 + Data([0, UInt8($1.count)]) + $1 }, at: 0)
                }
                order &+= 1
                return payloads.enumerated().map { number, payload in
                    let packet = RTPPacket(sequence: sequences[tile], timestamp: time, marker: number == payloads.count - 1,
                                           source: StreamSamples.sender + UInt32(tile), payload: payload)
                    sequences[tile] &+= 1
                    return (.packet(packet, arrival: arrival), tile)
                }
            }
        }
    }

    private func run(_ assembler: inout StreamFrameAssembler, _ strips: [[Event]]) -> [StreamFrame] {
        strips.joined().flatMap { assembler.consume($0.event, from: $0.tile) }
    }

    private func tiles(_ frames: [StreamFrame]) -> [[Int]] { frames.map { $0.pictures.map(\.tile) } }

    @Test func putsTheStripsOfTheirOwnSourcesTogether() throws {
        var assembler = StreamFrameAssembler(tiles: 4, features: Self.features)
        var strips = Strips()
        let frames = run(&assembler, strips.frame(key: true) + strips.frame())
        #expect(tiles(frames) == [[0, 1, 2, 3], [0, 1, 2, 3]])
        #expect(frames.map(\.isFresh) == [true, false])
        #expect(frames.map(\.packets) == [16, 12])
        for (tile, picture) in frames[0].pictures.enumerated() {
            // Neither the order numbers nor the trailer are left in the units.
            let slice = StreamSamples.slice(tile == 0 ? 19 : 1, body: Array(repeating: UInt8(tile + 1), count: 90))
            #expect(picture.units == Self.sets + [slice])
            #expect(picture.isRandomAccess == (tile == 0))
            #expect(picture.trailer?.endsFrame(in: Self.features) == (tile == 3))
        }
    }

    @Test func aStripThatIsLeftOutIsNotWaitedFor() {
        var assembler = StreamFrameAssembler(tiles: 4, features: Self.features)
        var strips = Strips()
        strips.order = 65_530 // The numbers wrap on the way.
        let frames = run(&assembler, strips.frame(key: true) + strips.frame([0, 3]) + strips.frame([0]) + strips.frame([0, 1, 3]))
        #expect(tiles(frames) == [[0, 1, 2, 3], [0, 3], [0], [0, 1, 3]])
        #expect(!assembler.isFrameOpen && assembler.deadline == nil)
    }

    /// Nothing in the source of the lost strip shows that it is missing, only the numbers do.
    @Test func aStripThatIsLostIsWaitedForAndThenAskedFor() throws {
        var assembler = StreamFrameAssembler(tiles: 4, features: Self.features)
        var strips = Strips()
        var lost = strips.frame(key: true) + strips.frame([0, 2, 3], at: 1)
        lost.remove(at: 5)
        #expect(run(&assembler, lost).count == 1)
        #expect(assembler.deadline == 1.03)
        let early = assembler.poll(at: 1.029)
        #expect(early.isEmpty && !assembler.needsRefresh && assembler.isFrameOpen)
        let due = assembler.poll(at: 1.03)
        #expect(due.isEmpty && assembler.needsRefresh && !assembler.isFrameOpen)
        #expect(assembler.counters.damaged == 1)
        #expect(run(&assembler, strips.frame()).isEmpty)
        #expect(tiles(run(&assembler, strips.frame(key: true) + strips.frame([0]))) == [[0, 1, 2, 3], [0]])
        // The frame that lost the strip, and the whole one behind it.
        #expect(assembler.counters.withheld == 2)
    }

    @Test func theEndOfAFrameLostBeforeAStillScreenIsNoticed() {
        var assembler = StreamFrameAssembler(tiles: 4, features: Self.features)
        var strips = Strips()
        let frames = run(&assembler, strips.frame(key: true) + strips.frame().dropLast())
        #expect(frames.count == 1)
        // No later strip came, so only the receiver's clock can end the wait.
        #expect(assembler.deadline == nil && assembler.isFrameOpen)
        assembler.abandonFrame()
        #expect(assembler.needsRefresh && !assembler.isFrameOpen)
    }

    @Test func stripsThatOvertakeEachOtherAreSorted() {
        var assembler = StreamFrameAssembler(tiles: 4, features: Self.features)
        var strips = Strips()
        let sent = strips.frame(key: true) + strips.frame() + strips.frame([0, 3])
        let frames = run(&assembler, [3, 1, 0, 2, 5, 9, 4, 8, 7, 6].map { sent[$0] })
        #expect(frames.map(\.timestamp) == [1000, 1400, 1800])
        #expect(tiles(frames) == [[0, 1, 2, 3], [0, 1, 2, 3], [0, 3]])
        #expect(assembler.counters.damaged == 0)
    }

    @Test func aFreshFrameNeedsAllItsStrips() {
        var assembler = StreamFrameAssembler(tiles: 4, features: Self.features)
        var strips = Strips()
        // Not an IDR picture, then a key frame that lost a packet of its third strip.
        #expect(run(&assembler, strips.frame()).isEmpty)
        var damaged = strips.frame(key: true)
        damaged[2][1].event = .lost(count: 1)
        #expect(run(&assembler, damaged).isEmpty)
        #expect(assembler.needsRefresh)
        #expect(assembler.counters.damaged == 1)
        #expect(run(&assembler, strips.frame(key: true)).count == 1)
        #expect(!assembler.needsRefresh)
    }

    /// The end of a loss can come to light after the first strips of the fresh frame arrived.
    @Test func aLossBeforeAFreshFrameLeavesItWhole() {
        var assembler = StreamFrameAssembler(tiles: 4, features: Self.features)
        var strips = Strips()
        _ = run(&assembler, strips.frame(key: true))
        _ = strips.frame()
        var fresh = strips.frame(key: true)
        fresh[3].insert((.lost(count: 3), 3), at: 0)
        #expect(tiles(run(&assembler, fresh)) == [[0, 1, 2, 3]])
        #expect(!assembler.needsRefresh)
    }

    /// The parameter sets of a lower strip came with the first one too, but what was lost is not known.
    @Test func aFreshFrameThatLostTheStartOfAStripIsNotShown() {
        var assembler = StreamFrameAssembler(tiles: 4, features: Self.features)
        var strips = Strips()
        var fresh = strips.frame(key: true)
        fresh[2][0].event = .lost(count: 1)
        #expect(run(&assembler, fresh).isEmpty)
        #expect(assembler.needsRefresh)
        #expect(run(&assembler, strips.frame(key: true)).count == 1)
    }

    @Test func aFrameWithoutAnEndMarkEndsWhereTheNextBegins() {
        var assembler = StreamFrameAssembler(tiles: 4, features: Self.features)
        var strips = Strips()
        // All strips are there: nothing to wait for.
        #expect(run(&assembler, strips.frame(key: true, marksEnd: false)).count == 1)
        #expect(run(&assembler, strips.frame([0, 1], marksEnd: false)).isEmpty)
        #expect(tiles(run(&assembler, strips.frame([0]))) == [[0, 1], [0]])
    }

    /// A sender that starts its numbers over, or a pause in which many strips were lost.
    @Test(arguments: [40_000, 160, 5])
    func numbersThatJumpAskForAFreshFrame(order: UInt16) {
        var assembler = StreamFrameAssembler(tiles: 4, features: Self.features)
        var strips = Strips()
        #expect(run(&assembler, strips.frame(key: true)).count == 1)
        strips.order = order
        #expect(run(&assembler, strips.frame()).isEmpty)
        #expect(assembler.needsRefresh)
        #expect(run(&assembler, strips.frame(key: true) + strips.frame()).count == 2)
        #expect(!assembler.isFrameOpen)
    }

    @Test func rejectsPayloadsWithoutAProperOrderNumber() {
        for payload in [
            Data([96, 1, 0]), Data([96, 1, 0, 5]), // An aggregation packet that ends in or after the number.
            Data([2, 1, 0]), Data([2, 1, 0, 5]), Data([2, 1, 0, 5, 0x91]), // A single unit; the last has no slice data.
            Data([98, 1, 0x81, 0]), Data([98, 1, 0x81, 0, 5]), // The start of a fragmented one.
            Data([98, 1, 1, 0, 5, 9]), // A later fragment of a unit that never began.
            Data([2, 1, 0, 6, 0x91, 1, 2]), // Whole, with another number than the unit before it.
        ] {
            var assembler = StreamFrameAssembler(tiles: 4, features: Self.features)
            let first = RTPPacket(sequence: 1, timestamp: 5, marker: false, source: 7, payload: Data([78, 1, 0, 5, 1, 1]))
            let second = RTPPacket(sequence: 2, timestamp: 5, marker: true, source: 7, payload: payload)
            _ = assembler.consume(.packet(first, arrival: 0))
            #expect(assembler.counters.damaged == 0)
            _ = assembler.consume(.packet(second, arrival: 0))
            #expect(assembler.counters.damaged == (payload.count == 5 && payload[0] == 2 ? 0 : 1), "\([UInt8](payload))")
        }
    }

    /// A device puts the number into every fragment, not only into the first as RFC 7798 has it.
    @Test func everyFragmentCarriesTheOrderNumber() {
        func run(_ second: Data) -> (picture: ReceivedPicture?, damaged: Int) {
            var assembler = StreamPictureAssembler(tile: 0, features: StreamFeatureList(""), isOrdered: true, maximumBytes: 1000)
            let first = RTPPacket(sequence: 1, timestamp: 5, marker: false, source: 7, payload: Data([98, 1, 0x81, 1, 2, 0x91, 10, 11]))
            let last = RTPPacket(sequence: 2, timestamp: 5, marker: true, source: 7, payload: second)
            _ = assembler.consume(.packet(first, arrival: 0))
            return (assembler.consume(.packet(last, arrival: 0)).picture, assembler.damaged)
        }
        let whole = run(Data([98, 1, 0x41, 1, 2, 12, 13]))
        #expect(whole.picture?.order == 258)
        #expect(whole.picture?.picture.units == [Data([2, 1, 0x91, 10, 11, 12, 13])])
        #expect(run(Data([98, 1, 0x41, 1, 3, 12, 13])).damaged == 1)
        #expect(run(Data([98, 1, 0x41, 1])).damaged == 1)
    }

    // MARK: The receiver

    @Test func everySourceIsReceivedAndReportedOnByItself() throws {
        var receiver = DeviceStreamReceiver(sender: 0xffff_fffe, receiver: 9, profile: .remoteDesktop)
        func report(at time: Double) throws -> [UInt32] {
            try #require(receiver.tick(at: time).feedback.first { $0[0] >> 16 & 0xff == 0xc9 })
        }
        // Nothing has come: a report on the first source alone, as for a stream with one.
        #expect(try report(at: 0).prefix(3) == [0x81c9_0007, 9, 0xffff_fffe])
        var packetizer = SyntheticPacketizer(sequence: 65_534, source: 0xffff_fffe, tiles: 4, profile: .remoteDesktop,
                                             screen: StreamSimulationTests.full)
        var shown = 0
        for index in 0..<3 {
            let source = SyntheticNoise(tiles: 4, keyBytes: 3000, frameBytes: 700, generator: SeededGenerator(seed: 5))
            let pictures = try #require(source.frame(index, key: index == 0))
            for datagram in packetizer.packets(pictures, timestamp: UInt32(index) * 400) {
                shown += datagram.withUnsafeBytes { receiver.receive($0, at: 0.1) }.count
            }
        }
        #expect(shown == 3)
        // A fifth source is not one of the stream.
        var other = SyntheticPacketizer(sequence: 1, source: 2, tiles: 1, profile: .standard, screen: StreamSimulationTests.full)
        for datagram in other.packets([[StreamSamples.slice(19)]], timestamp: 0) {
            #expect(datagram.withUnsafeBytes { receiver.receive($0, at: 0.1) }.isEmpty)
        }
        let words = try report(at: 1.1)
        #expect(words.count == 29 && words[0] == 0x84c9_0019)
        // The sources follow the first one, past the end of the numbers too.
        let sources: [UInt32] = [words[2], words[8], words[14], words[20]]
        #expect(sources == [0xffff_fffe, 0xffff_ffff, 0, 1])
        let losses: [UInt32] = [words[3], words[9], words[15], words[21]]
        #expect(losses == [0, 0, 0, 0])
        #expect(receiver.statistics.packets == 24 && receiver.statistics.packetsLost == 0)
        #expect(receiver.statistics.lossFraction == 0)
    }

    /// The deadline of a missing strip wakes the receiver, and passing it asks for a fresh frame.
    @Test func aLostStripIsAskedForWhenItsTimeIsUp() throws {
        var receiver = DeviceStreamReceiver(sender: 7, receiver: 9, profile: .remoteDesktop)
        var packetizer = SyntheticPacketizer(sequence: 1, source: 7, tiles: 4, profile: .remoteDesktop, screen: StreamSimulationTests.full)
        let source = SyntheticNoise(tiles: 4, keyBytes: 700, frameBytes: 700, generator: SeededGenerator(seed: 5))
        func send(_ index: Int, without lost: UInt32? = nil, at time: Double) throws -> Int {
            let pictures = try #require(source.frame(index, key: index == 0))
            return packetizer.packets(pictures, timestamp: UInt32(index) * 400).reduce(0) { count, datagram in
                if SyntheticPacketizer.source(of: datagram) == lost { return count }
                return count + datagram.withUnsafeBytes { receiver.receive($0, at: time) }.count
            }
        }
        _ = receiver.tick(at: 0)
        #expect(try send(0, at: 0.001) == 1)
        _ = receiver.tick(at: 0.001)
        #expect(try send(1, without: 8, at: 0.010) == 0)
        #expect(receiver.nextDeadline(after: 0.011) == 0.010 + 0.030)
        let ticked = receiver.tick(at: 0.040)
        #expect(ticked.frames.isEmpty)
        #expect(ticked.feedback.contains(RTCPFeedback.pictureLoss(receiver: 9, sender: 7)))
    }
}
