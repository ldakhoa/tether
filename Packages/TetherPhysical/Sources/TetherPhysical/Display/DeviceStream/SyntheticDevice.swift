import CoreMedia
import CoreVideo
import Foundation
import VideoToolbox

/// Produces the coded pictures of one frame: one picture, or one per strip.
protocol SyntheticSource {
    /// Codes frame `index`; `key` asks for a frame that needs no earlier one. A strip that is left out,
    /// because it did not change, has no units.
    mutating func frame(_ index: Int, key: Bool) -> [[Data]]?
}

/// Encodes moving test pictures with VideoToolbox the way the device sends them: HEVC 4:2:0 or
/// 4:4:4, the whole screen as one picture or as `tiles` horizontal strips coded in order as one
/// sequence. As on an iPhone, only the first strip of a key frame is an IDR picture; the others build
/// on it, and repeat its parameter sets.
///
/// Every strip's position `k` (0 to 3, whatever the tiling) carries a row of blocks near its top
/// that spells the frame number and `k`, so a test can check what it decoded.
final class SyntheticEncoder: SyntheticSource {
    let width: Int
    let height: Int
    let tiles: Int
    let codedWidth: Int
    let stripHeight: Int
    let chroma444: Bool
    /// The colour primaries the pictures declare; nil declares nothing about their colours.
    let primaries: String?
    private var session: VTCompressionSession?
    private var pool: CVPixelBufferPool?
    private let texture: SyntheticTexture
    private var frameTime = 0
    /// The strips that do not change in a frame, which is then sent without them.
    var unchanged: @Sendable (_ frame: Int) -> Set<Int> = { _ in [] }
    private var parameterSets: [Data] = []
    /// Encode time of the last frame in milliseconds.
    private(set) var lastEncodeMilliseconds = 0.0

    static let blockSize = 40

    /// The height each strip is coded at: an equal share of the screen, rounded up to whole
    /// 16-row blocks and padded at the bottom. Devices code whole blocks too, and the adaptive
    /// decoder refuses a stream that is cropped to a part of its last block instead. A picture of
    /// the whole screen gets one more row of blocks: an iPhone codes its 2868 rows as 2896.
    static func stripHeight(screenHeight: Int, tiles: Int) -> Int {
        guard tiles > 1 else { return wholeBlocks(screenHeight) + 16 }
        return wholeBlocks((screenHeight + tiles - 1) / tiles)
    }

    /// `length` rounded up to whole 16-pixel blocks; the width is padded on the right like this.
    static func wholeBlocks(_ length: Int) -> Int { (length + 15) / 16 * 16 }
    static let markRows = 4

    init?(width: Int, height: Int, tiles: Int, chroma444: Bool, bitsPerSecond: Int,
          primaries: String? = kCVImageBufferColorPrimaries_P3_D65 as String) {
        self.primaries = primaries
        self.width = width
        self.height = height
        self.tiles = max(1, tiles)
        self.chroma444 = chroma444
        codedWidth = Self.wholeBlocks(width)
        stripHeight = Self.stripHeight(screenHeight: height, tiles: self.tiles)
        texture = SyntheticTexture(width: codedWidth)
        let format = chroma444 ? kCVPixelFormatType_444YpCbCr8BiPlanarFullRange : kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
        let attributes: [CFString: Any] = [kCVPixelBufferPixelFormatTypeKey: format, kCVPixelBufferWidthKey: codedWidth,
                                           kCVPixelBufferHeightKey: stripHeight,
                                           kCVPixelBufferIOSurfacePropertiesKey: [:] as [CFString: Any]]
        CVPixelBufferPoolCreate(nil, nil, attributes as CFDictionary, &pool)
        let specification = [kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder: true] as CFDictionary
        guard pool != nil, VTCompressionSessionCreate(allocator: nil, width: Int32(codedWidth), height: Int32(stripHeight),
            codecType: kCMVideoCodecType_HEVC, encoderSpecification: specification, imageBufferAttributes: attributes as CFDictionary,
            compressedDataAllocator: nil, outputCallback: nil, refcon: nil, compressionSessionOut: &session) == noErr,
            let session else { return nil }
        // The 4:4:4 profile has no constant in the headers; its value is this string.
        let profile = chroma444 ? "HEVC_Main444_AutoLevel" as CFString : kVTProfileLevel_HEVC_Main_AutoLevel
        guard VTSessionSetProperty(session, key: kVTCompressionPropertyKey_ProfileLevel, value: profile) == noErr else { return nil }
        VTSessionSetProperty(session, key: kVTCompressionPropertyKey_RealTime, value: kCFBooleanTrue)
        VTSessionSetProperty(session, key: kVTCompressionPropertyKey_AllowFrameReordering, value: kCFBooleanFalse)
        VTSessionSetProperty(session, key: kVTCompressionPropertyKey_AverageBitRate, value: bitsPerSecond as CFNumber)
        VTSessionSetProperty(session, key: kVTCompressionPropertyKey_ExpectedFrameRate, value: (60 * self.tiles) as CFNumber)
        VTSessionSetProperty(session, key: kVTCompressionPropertyKey_MaxKeyFrameInterval, value: Int32.max as CFNumber)
        if let primaries {
            VTSessionSetProperty(session, key: kVTCompressionPropertyKey_ColorPrimaries, value: primaries as CFString)
            VTSessionSetProperty(session, key: kVTCompressionPropertyKey_TransferFunction, value: kCVImageBufferTransferFunction_sRGB)
            VTSessionSetProperty(session, key: kVTCompressionPropertyKey_YCbCrMatrix, value: kCVImageBufferYCbCrMatrix_ITU_R_709_2)
        }
        VTCompressionSessionPrepareToEncodeFrames(session)
    }

    deinit {
        if let session { VTCompressionSessionInvalidate(session) }
    }

    func frame(_ index: Int, key: Bool) -> [[Data]]? {
        guard let session, let pool else { return nil }
        let start = ContinuousClock.now
        var pictures: [[Data]] = []
        let leftOut = key ? [] : unchanged(index)
        for strip in 0..<tiles {
            if leftOut.contains(strip) {
                pictures.append([])
                continue
            }
            var buffer: CVPixelBuffer?
            guard CVPixelBufferPoolCreatePixelBuffer(nil, pool, &buffer) == kCVReturnSuccess, let buffer else { return nil }
            Self.draw(buffer, frame: index, top: strip * stripHeight, screenHeight: height, texture: texture)
            if let primaries {
                let attachments: [CFString: CFString] = [kCVImageBufferColorPrimariesKey: primaries as CFString,
                    kCVImageBufferTransferFunctionKey: kCVImageBufferTransferFunction_sRGB,
                    kCVImageBufferYCbCrMatrixKey: kCVImageBufferYCbCrMatrix_ITU_R_709_2]
                CVBufferSetAttachments(buffer, attachments as CFDictionary, .shouldPropagate)
            }
            let time = CMTime(value: CMTimeValue(frameTime), timescale: CMTimeScale(60 * tiles))
            frameTime += 1
            let properties = key && strip == 0 ? [kVTEncodeFrameOptionKey_ForceKeyFrame: true] as CFDictionary : nil
            let output = EncodedOutput()
            let status = VTCompressionSessionEncodeFrame(session, imageBuffer: buffer, presentationTimeStamp: time,
                duration: CMTime(value: 1, timescale: CMTimeScale(60 * tiles)), frameProperties: properties, infoFlagsOut: nil) {
                status, _, sample in
                guard status == noErr, let sample else { return }
                output.units = Self.units(of: sample)
            }
            guard status == noErr, VTCompressionSessionCompleteFrames(session, untilPresentationTimeStamp: time) == noErr,
                  var units = output.units, !units.isEmpty else { return nil }
            if key {
                if strip == 0 {
                    parameterSets = units.filter { (32...34).contains(($0[$0.startIndex] >> 1) & 63) }
                } else {
                    units = parameterSets + units
                }
            }
            pictures.append(units)
        }
        let elapsed = (ContinuousClock.now - start).components
        lastEncodeMilliseconds = Double(elapsed.seconds) * 1000 + Double(elapsed.attoseconds) / 1e15
        return pictures
    }

    /// Where the encoder's callback leaves a strip; read after `CompleteFrames` returns.
    private final class EncodedOutput: @unchecked Sendable {
        var units: [Data]?
    }

    private static func units(of sample: CMSampleBuffer) -> [Data] {
        guard let block = CMSampleBufferGetDataBuffer(sample) else { return [] }
        var length = 0
        var pointer: UnsafeMutablePointer<CChar>?
        guard CMBlockBufferGetDataPointer(block, atOffset: 0, lengthAtOffsetOut: nil, totalLengthOut: &length,
                                          dataPointerOut: &pointer) == kCMBlockBufferNoErr, let pointer else { return [] }
        let bytes = Data(bytes: pointer, count: length)
        var units: [Data] = []
        var offset = 0
        while offset + 4 <= bytes.count {
            let size = bytes[offset..<(offset + 4)].reduce(0) { $0 << 8 | Int($1) }
            offset += 4
            guard size > 0, offset + size <= bytes.count else { break }
            units.append(Data(bytes[offset..<(offset + size)]))
            offset += size
        }
        let random = units.contains { (16...21).contains(($0[$0.startIndex] >> 1) & 63) }
        if random, let format = CMSampleBufferGetFormatDescription(sample) {
            var sets: [Data] = []
            for index in 0..<3 {
                var pointer: UnsafePointer<UInt8>?
                var size = 0
                if CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(format, parameterSetIndex: index, parameterSetPointerOut: &pointer,
                    parameterSetSizeOut: &size, parameterSetCountOut: nil, nalUnitHeaderLengthOut: nil) == noErr, let pointer {
                    sets.append(Data(bytes: pointer, count: size))
                }
            }
            units = sets + units
        }
        return units
    }

    /// Draws the part of the test picture from row `top`: grainy bars that move with the frame number
    /// and, near the top of each of the four strip positions, a row of blocks with the frame number
    /// (bits 0-15) and the position (bits 16-17).
    static func draw(_ buffer: CVPixelBuffer, frame: Int, top: Int, screenHeight: Int, texture: SyntheticTexture) {
        CVPixelBufferLockBaseAddress(buffer, [])
        defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
        let width = CVPixelBufferGetWidth(buffer)
        let rows = CVPixelBufferGetHeight(buffer)
        guard let luma = CVPixelBufferGetBaseAddressOfPlane(buffer, 0)?.assumingMemoryBound(to: UInt8.self),
              let chroma = CVPixelBufferGetBaseAddressOfPlane(buffer, 1)?.assumingMemoryBound(to: UInt8.self) else { return }
        let lumaStride = CVPixelBufferGetBytesPerRowOfPlane(buffer, 0)
        var grain = SeededGenerator(seed: UInt64(truncatingIfNeeded: frame << 16 | top))
        let position = screenHeight / 4
        for row in 0..<rows {
            let y = top + row
            let line = luma.advanced(by: row * lumaStride)
            let strip = y / max(1, position)
            let offset = y - strip * position - blockSize
            if y < screenHeight, strip < 4, offset >= 0, offset < blockSize {
                let value = frame & 0xffff | strip << 16
                for x in 0..<width {
                    let bit = x / blockSize
                    line[x] = bit < 18 && value >> bit & 1 == 1 ? 235 : 16
                }
            } else if y < screenHeight {
                texture.copyRow(Int(grain.next() & 63), shift: frame * 8, to: line, count: width)
            } else {
                line.update(repeating: 16, count: width)
            }
        }
        let chromaRows = CVPixelBufferGetHeightOfPlane(buffer, 1)
        let chromaStride = CVPixelBufferGetBytesPerRowOfPlane(buffer, 1)
        for row in 0..<chromaRows { chroma.advanced(by: row * chromaStride).update(repeating: 128, count: chromaStride) }
    }

    /// Reads back the frame number and strip position at each of the four strip positions of a
    /// decoded BGRA picture of the whole screen; nil where the blocks do not read cleanly.
    static func marks(in surface: IOSurface) -> [(frame: Int, strip: Int)?] {
        surface.lock(options: .readOnly, seed: nil)
        defer { surface.unlock(options: .readOnly, seed: nil) }
        let position = surface.height / 4
        return (0..<4).map { strip in
            let y = strip * position + blockSize + blockSize / 2
            guard y < surface.height else { return nil }
            var value = 0
            for bit in 0..<18 {
                let x = bit * blockSize + blockSize / 2
                guard x < surface.width else { return nil }
                let green = surface.baseAddress.load(fromByteOffset: y * surface.bytesPerRow + x * 4 + 1, as: UInt8.self)
                if green > 200 { value |= 1 << bit } else if green > 60 { return nil }
            }
            return (value & 0xffff, value >> 16)
        }
    }
}

/// Rows of light and dark bars with grain on them. Taking another row of it for each line of each
/// frame makes a picture no earlier one predicts, so an encoder spends the bits it is given.
struct SyntheticTexture {
    private static let rows = 64
    /// The width of a dark and a light bar.
    private static let period = 96
    private let stride: Int
    private let pixels: [UInt8]

    init(width: Int) {
        let stride = width + Self.period
        self.stride = stride
        var generator = SeededGenerator(seed: 1)
        pixels = (0..<Self.rows * stride).map { index in
            let bar = index % stride / (Self.period / 2) % 2 == 0 ? 56 : 176
            return UInt8(bar + Int(generator.next() & 15))
        }
    }

    /// Copies row `row` (0 to 63) of the bars, moved left by `shift` pixels.
    func copyRow(_ row: Int, shift: Int, to line: UnsafeMutablePointer<UInt8>, count: Int) {
        pixels.withUnsafeBufferPointer { pixels in
            line.update(from: pixels.baseAddress! + row * stride + shift % Self.period, count: count)
        }
    }
}

/// Codes frames of random bytes shaped like the device's: parameter sets on every strip and an IDR
/// picture in the first one for a key frame, one reference picture per strip otherwise. Fast enough for hours of
/// simulated time; nothing decodes it.
struct SyntheticNoise: SyntheticSource {
    let tiles: Int
    let keyBytes: Int
    let frameBytes: Int
    var generator: SeededGenerator

    /// Random bytes without zeros, which every slice takes a piece of.
    private static let noise: [UInt8] = {
        var generator = SeededGenerator(seed: 11)
        return (0..<(1 << 17)).map { _ in UInt8(truncatingIfNeeded: generator.next()) | 4 }
    }()

    func frame(_ index: Int, key: Bool) -> [[Data]]? {
        var generator = self.generator
        generator.state &+= UInt64(index)
        return (0..<tiles).map { tile in
            let size = max(8, key ? keyBytes : frameBytes)
            let start = Int(generator.next() % UInt64(Self.noise.count - size))
            var body = Array(Self.noise[start..<(start + size)])
            body[0] |= 0x80
            let slice = Data([(key && tile == 0 ? 19 : 1) << 1, 1] + body)
            return key ? [Data([64, 1, 12, 1]), Data([66, 1, 1, 1]), Data([68, 1, 193])] + [slice] : [slice]
        }
    }
}

/// A small, fast generator that repeats for a seed (SplitMix64).
struct SeededGenerator: RandomNumberGenerator, Sendable {
    var state: UInt64

    init(seed: UInt64) { state = seed }

    mutating func next() -> UInt64 {
        state &+= 0x9e37_79b9_7f4a_7c15
        var z = state
        z = (z ^ (z >> 30)) &* 0xbf58_476d_1ce4_e5b9
        z = (z ^ (z >> 27)) &* 0x94d0_49bb_1331_11eb
        return z ^ (z >> 31)
    }

    mutating func chance(_ probability: Double) -> Bool {
        probability > 0 && Double(next() >> 11) / Double(1 << 53) < probability
    }

    mutating func uniform(_ upper: Double) -> Double {
        upper * Double(next() >> 11) / Double(1 << 53)
    }
}

/// Turns coded pictures into RTP packets the way the device does (RFC 7798, payload type 100,
/// 24 kHz timestamps) and adds the control trailer to the last NAL unit of each picture.
///
/// Strips travel as an iPhone sends them: each from a source of its own, `source` and the numbers after
/// it, with its own sequence numbers and a marker at its end. The payloads then carry a decoding order
/// number that counts the strips over all sources.
struct SyntheticPacketizer {
    /// The next sequence number of each source.
    private var sequences: [UInt16]
    /// The decoding order number of the next strip. It starts so that it soon wraps.
    private var order: UInt16 = 65_500
    private var frames: UInt16 = 0
    let source: UInt32
    var maximumPayload = 1200
    let profile: DeviceStreamProfile
    let screen: PanelResolution

    init(sequence: UInt16, source: UInt32, tiles: Int, profile: DeviceStreamProfile, screen: PanelResolution) {
        sequences = (0..<tiles).map { sequence &+ UInt16($0) &* 9001 }
        self.source = source
        self.profile = profile
        self.screen = screen
    }

    /// The datagrams of one frame. Strips without units are left out.
    mutating func packets(_ pictures: [[Data]], timestamp: UInt32) -> [Data] {
        var datagrams: [Data] = []
        let isKey = pictures.first?.contains { (16...21).contains(($0[$0.startIndex] >> 1) & 63) } ?? false
        let last = pictures.lastIndex { !$0.isEmpty }
        for (tile, picture) in pictures.enumerated() where !picture.isEmpty {
            var units = picture
            units[units.count - 1] = Self.appendTrailer(to: units[units.count - 1], trailer(strip: tile, isLast: tile == last, isKey: isKey))
            let payloads = payloads(of: units)
            for (number, payload) in payloads.enumerated() {
                let marker = number == payloads.count - 1
                // With a header extension: how many packets the picture has, and the number of the frame.
                let words: [UInt16] = [0x9000 | (marker ? 128 : 0) | 100, sequences[tile]]
                    + [UInt16(timestamp >> 16), UInt16(timestamp & 0xffff)]
                    + [UInt16((source &+ UInt32(tile)) >> 16), UInt16((source &+ UInt32(tile)) & 0xffff)]
                    + [0x9011, 1, UInt16(payloads.count), frames]
                datagrams.append(words.reduce(into: Data()) { $0 += [UInt8($1 >> 8), UInt8($1 & 255)] } + payload)
                sequences[tile] &+= 1
            }
            order &+= 1
        }
        frames &+= 1
        return datagrams
    }

    private func payloads(of picture: [Data]) -> [Data] {
        var units = picture
        var payloads: [Data] = []
        let number = sequences.count > 1 ? Data([UInt8(order >> 8), UInt8(order & 255)]) : Data()
        let parameters = units.prefix { (32...34).contains(($0[$0.startIndex] >> 1) & 63) }
        if parameters.count > 1, parameters.reduce(4, { $0 + 2 + $1.count }) <= maximumPayload {
            var aggregate = Data([96, 1]) + number
            for unit in parameters { aggregate += Data([UInt8(unit.count >> 8), UInt8(unit.count & 255)]) + unit }
            payloads.append(aggregate)
            units.removeFirst(parameters.count)
        }
        for unit in units {
            if unit.count + number.count <= maximumPayload {
                payloads.append(unit.prefix(2) + number + unit.dropFirst(2))
                continue
            }
            let header = [UInt8](unit.prefix(2))
            let type = (header[0] >> 1) & 63
            var offset = 2
            while offset < unit.count {
                let end = min(unit.count, offset + maximumPayload - 3 - number.count)
                var flags = type
                if offset == 2 { flags |= 128 }
                if end == unit.count { flags |= 64 }
                payloads.append(Data([(header[0] & 129) | (49 << 1), header[1], flags]) + number
                    + unit[(unit.startIndex + offset)..<(unit.startIndex + end)])
                offset = end
            }
        }
        return payloads
    }

    /// The raw trailer of a picture: the coded size, padding included (standard), or the place of the strip
    /// and, on the last strip that is sent, the end-of-frame flag (Remote Desktop), each with an 8-byte SW
    /// payload.
    private func trailer(strip tile: Int, isLast: Bool, isKey: Bool) -> [UInt8] {
        let sw: [UInt8] = [0, 0, 0, 0, 5, 118, 7, 242]
        switch profile {
        case .standard:
            let width = SyntheticEncoder.wholeBlocks(screen.width)
            let height = SyntheticEncoder.stripHeight(screenHeight: screen.height, tiles: 1)
            let size = [UInt8(width >> 8), UInt8(width & 255), UInt8(height >> 8), UInt8(height & 255)]
            return size + sw + [0b11]
        case .remoteDesktop:
            let top = tile * SyntheticEncoder.stripHeight(screenHeight: screen.height, tiles: sequences.count)
            let position = [0, 0, UInt8(top >> 8), UInt8(top & 255), 0, 0]
            return sw + (isKey ? [0, 0, 0, 1] : []) + position + [0b1_0001 | (isLast ? 0b10 : 0) | (isKey ? 0b1000 : 0)]
        }
    }

    /// The source a datagram comes from.
    static func source(of datagram: Data) -> UInt32 {
        datagram.dropFirst(8).prefix(4).reduce(0) { $0 << 8 | UInt32($1) }
    }

    /// Whether a datagram carries the parameter sets of a picture and nothing of the picture itself.
    static func hasOnlyParameterSets(_ datagram: Data) -> Bool {
        // The RTP header and its extension come first. Only parameter sets are sent several to a packet.
        datagram.dropFirst(20).first.map { $0 >> 1 & 63 == 48 } ?? false
    }

    /// Appends `raw` to a NAL unit, inserting emulation prevention bytes as the sender must.
    static func appendTrailer(to unit: Data, _ raw: [UInt8]) -> Data {
        var result = unit
        var zeros = 0
        for byte in unit.suffix(2).reversed() {
            guard byte == 0 else { break }
            zeros += 1
        }
        for byte in raw {
            if zeros >= 2, byte <= 3 {
                result.append(3)
                zeros = 0
            }
            result.append(byte)
            zeros = byte == 0 ? zeros + 1 : 0
        }
        return result
    }
}

/// What the simulated network does to packets, from a seed.
public struct NetworkConditions: Sendable {
    /// Chance that any one packet is dropped.
    public var loss = 0.0
    /// Windows of time, in seconds from the start, in which every packet is dropped.
    public var bursts: [ClosedRange<Double>] = []
    /// Every `reorderEvery`-th packet arrives after the `reorderDistance` packets behind it, or
    /// after the last one of its frame when fewer follow.
    public var reorderEvery = 0
    public var reorderDistance = 3
    /// Chance that a packet arrives twice.
    public var duplicate = 0.0
    /// Extra delay of each packet, uniform from zero to this many seconds.
    public var jitter = 0.0
    /// The link's capacity in bits per second; packets queue behind it, and are dropped when the
    /// queue holds more than `queueLimit` seconds.
    public var bandwidth: Double?
    public var queueLimit = 0.2
    /// One-way delay in seconds.
    public var latency = 0.002
    public var seed: UInt64 = 1

    public init() {}
}

/// A one-way simulated link that applies `NetworkConditions`.
struct ImpairedLink {
    let conditions: NetworkConditions
    private var generator: SeededGenerator
    private var busyUntil = 0.0
    /// The packets held back, each with its place in the order they were sent.
    private var held: [(count: Int, datagram: Data)] = []
    private var count = 0
    private(set) var dropped = 0

    init(_ conditions: NetworkConditions) {
        self.conditions = conditions
        generator = SeededGenerator(seed: conditions.seed)
    }

    /// Sends a datagram at `time`; returns its deliveries (none, one or two) with their times.
    mutating func send(_ datagram: Data, at time: Double) -> [(time: Double, datagram: Data)] {
        count += 1
        if conditions.bursts.contains(where: { $0.contains(time) }) || generator.chance(conditions.loss) {
            dropped += 1
            return []
        }
        var departure = time
        if let bandwidth = conditions.bandwidth {
            if busyUntil - time > conditions.queueLimit {
                dropped += 1
                return []
            }
            departure = max(time, busyUntil) + Double(datagram.count * 8) / bandwidth
            busyUntil = departure
        }
        // Jitter never reorders on its own: a packet leaves no earlier than the one before.
        var arrival = departure + conditions.latency + generator.uniform(conditions.jitter)
        arrival = max(arrival, lastArrival)
        lastArrival = arrival
        var deliveries: [(time: Double, datagram: Data)] = []
        if conditions.reorderEvery > 0, count % conditions.reorderEvery == 0 {
            held.append((count, datagram))
        } else {
            deliveries.append((arrival, datagram))
        }
        while let first = held.first, count - first.count >= conditions.reorderDistance {
            deliveries.append((arrival, first.datagram))
            held.removeFirst()
        }
        if generator.chance(conditions.duplicate) { deliveries.append((arrival + 0.001, datagram)) }
        return deliveries
    }

    /// The packets held back for reordering. Call it after the last packet of a frame: a network
    /// does not keep a packet until the next frame.
    mutating func flush() -> [(time: Double, datagram: Data)] {
        defer { held.removeAll() }
        return held.map { (lastArrival, $0.datagram) }
    }

    private var lastArrival = 0.0
}
