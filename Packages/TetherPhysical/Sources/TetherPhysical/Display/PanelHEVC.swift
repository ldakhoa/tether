import Accelerate
import CoreMedia
import CoreVideo
import Foundation
import IOSurface
import TetherCore
import VideoToolbox

struct PanelRTP {
    private var fragment = Data()
    private var units: [Data] = []
    private(set) var timestamp: UInt32?
    private(set) var packets: UInt32 = 0
    private(set) var framePackets: UInt32 = 0
    private var frameBytes = 0
    private(set) var sequence: UInt32?
    private var damaged = false
    private(set) var needsPicture = true

    static func isSenderReport(_ packet: UnsafeRawBufferPointer, sender: UInt32) -> Bool {
        guard packet.count >= 28, packet[0] >> 6 == 2, packet[1] == 200,
              packet.loadUnaligned(fromByteOffset: 4, as: UInt32.self).bigEndian == sender else { return false }
        let length = Int(packet.loadUnaligned(fromByteOffset: 2, as: UInt16.self).bigEndian)
        return length >= 6 && (length + 1) * 4 <= packet.count
    }

    mutating func consume(_ packet: UnsafeRawBufferPointer, sender: UInt32) -> [Data]? {
        guard packet.count >= 12, packet[0] >> 6 == 2, !(64...95).contains(packet[1] & 127),
              packet.loadUnaligned(fromByteOffset: 8, as: UInt32.self).bigEndian == sender else { return nil }
        var offset = 12 + 4 * Int(packet[0] & 15)
        if packet[0] & 16 != 0 {
            guard offset + 4 <= packet.count else { return nil }
            offset += 4 + 4 * Int(packet.loadUnaligned(fromByteOffset: offset + 2, as: UInt16.self).bigEndian)
        }
        let padding = packet[0] & 32 == 0 ? 0 : Int(packet[packet.count - 1])
        let end = packet.count - padding
        let number = packet.loadUnaligned(fromByteOffset: 2, as: UInt16.self).bigEndian
        let time = packet.loadUnaligned(fromByteOffset: 4, as: UInt32.self).bigEndian
        let sameFrame = timestamp == time
        if let previous = sequence {
            let delta = number &- UInt16(truncatingIfNeeded: previous)
            guard delta > 0, delta < 32768 else { return nil }
            if delta > 1 || (!sameFrame && (!fragment.isEmpty || !units.isEmpty)) {
                losePicture()
            }
            sequence = previous &+ UInt32(delta)
        } else { sequence = UInt32(number) }
        if !sameFrame { framePackets = 0; frameBytes = 0; damaged = false }
        timestamp = time
        packets &+= 1
        framePackets &+= 1
        guard !damaged, offset + 2 <= end, packet[0] & 32 == 0 || padding != 0 else { return losePicture() }
        frameBytes += end - offset
        guard frameBytes <= 8_388_608 else { return losePicture() }
        let kind = (packet[offset] >> 1) & 63
        guard fragment.isEmpty || kind == 49 else { return losePicture() }
        switch kind {
        case 48:
            guard offset + 6 <= end else { return losePicture() }
            offset += 2
            while offset + 2 <= end {
                let size = Int(packet.loadUnaligned(fromByteOffset: offset, as: UInt16.self).bigEndian)
                offset += 2
                guard size >= 2, offset + size <= end, units.count < 128 else { return losePicture() }
                units.append(Data(packet[offset..<(offset + size)]))
                offset += size
            }
            guard offset == end else { return losePicture() }
        case 49:
            guard offset + 3 < end else { return losePicture() }
            let flags = packet[offset + 2]
            guard flags & 63 < 48, flags & 192 != 192 else { return losePicture() }
            if flags & 128 != 0 {
                guard fragment.isEmpty else { return losePicture() }
                fragment = Data([(packet[offset] & 129) | ((flags & 63) << 1), packet[offset + 1]])
            }
            guard !fragment.isEmpty, (fragment[0] >> 1) & 63 == flags & 63,
                  fragment[1] == packet[offset + 1] else { return losePicture() }
            fragment.append(contentsOf: packet[(offset + 3)..<end])
            if flags & 64 != 0 {
                units.append(fragment)
                fragment = Data()
            }
        default:
            units.append(Data(packet[offset..<end]))
        }
        guard units.count <= 128 else { return losePicture() }
        guard packet[1] & 128 != 0 else { return nil }
        guard fragment.isEmpty else { return losePicture() }
        defer { units = [] }
        if let slice = units.first(where: { ($0[0] >> 1) & 63 < 32 }) {
            let type = (slice[0] >> 1) & 63
            guard slice.count > 2, slice[2] & 128 != 0 else { return losePicture() }
            if (16...21).contains(type) { needsPicture = false }
            if needsPicture { return units.filter { (32...34).contains(($0[0] >> 1) & 63) } }
        }
        return units
    }

    mutating func decoderFailed() {
        needsPicture = true
    }

    @discardableResult
    private mutating func losePicture() -> [Data]? {
        fragment = Data()
        units = []
        damaged = true
        needsPicture = true
        return nil
    }
}

struct PanelResolution: Equatable, Sendable {
    let width: Int
    let height: Int

    static func trailer(in slice: Data) -> (resolution: PanelResolution, length: Int)? {
        slice.withUnsafeBytes { (bytes: UnsafeRawBufferPointer) in
            guard bytes.count >= 17 else { return nil }
            let tag = bytes.count - 5
            let prefix = bytes[..<tag]
            let separatorLength: Int
            if prefix.suffix(5).elementsEqual([0, 0, 3, 0, 0]) {
                separatorLength = 5
            } else if prefix.suffix(7).elementsEqual([0, 0, 3, 0, 0, 3, 0]) ||
                (bytes[tag] <= 3 && prefix.suffix(6).elementsEqual([0, 0, 3, 0, 0, 3])) {
                separatorLength = 6
            } else { return nil }
            let start = tag - separatorLength - 4
            guard start >= 3 else { return nil }
            let width = Int(bytes.loadUnaligned(fromByteOffset: start, as: UInt16.self).bigEndian)
            let height = Int(bytes.loadUnaligned(fromByteOffset: start + 2, as: UInt16.self).bigEndian)
            guard width > 0, height > 0, width.isMultiple(of: 2), height.isMultiple(of: 2) else { return nil }
            return (PanelResolution(width: width, height: height), bytes.count - start)
        }
    }

    /// The picture in the top left corner of `surface`, scaled up to `full` in a surface out of `ring`
    /// and in the same colours; `surface` itself when it is that size. Nil when the sizes do not fit
    /// or every surface of the ring is in use.
    func expanded(_ surface: IOSurface, to full: PanelResolution, into ring: inout SurfaceRing) -> IOSurface? {
        guard width > 0, height > 0, width <= surface.width, height <= surface.height,
              surface.bytesPerElement == 4 else { return nil }
        if self == full { return surface }
        guard let output = ring.next(width: full.width, height: full.height, pixelFormat: surface.pixelFormat) else { return nil }
        output.copyColor(from: surface)
        surface.lock(options: .readOnly, seed: nil)
        defer { surface.unlock(options: .readOnly, seed: nil) }
        output.lock(options: [], seed: nil)
        defer { output.unlock(options: [], seed: nil) }
        var source = vImage_Buffer(data: surface.baseAddress, height: vImagePixelCount(height),
            width: vImagePixelCount(width), rowBytes: surface.bytesPerRow)
        var destination = vImage_Buffer(data: output.baseAddress, height: vImagePixelCount(full.height),
            width: vImagePixelCount(full.width), rowBytes: output.bytesPerRow)
        guard vImageScale_ARGB8888(&source, &destination, nil, vImage_Flags(kvImageNoFlags)) == kvImageNoError else { return nil }
        return output
    }
}

final class PanelHEVC {
    private var parameters: [Int: Data] = [:]
    private var format: CMVideoFormatDescription?
    private var session: VTDecompressionSession?
    private var adaptive = false
    private var lastResolution: PanelResolution?
    /// What the parameter sets say about the colours.
    private var color = PictureColor()
    private var ring = SurfaceRing()
    /// Whether the sender may code pictures smaller than the stream's size (the standard
    /// profile's resolution adaptation). Strips of the Remote Desktop profile are always whole.
    private let adaptiveResolution: Bool
    /// Whether to fail rather than fall back to decoding in software.
    private let requiresHardware: Bool

    init(adaptiveResolution: Bool = true, requiresHardware: Bool = false) {
        self.adaptiveResolution = adaptiveResolution
        self.requiresHardware = requiresHardware
    }

    /// Whether this Mac's hardware decodes `units`, a random access picture with its parameter
    /// sets (VPS, SPS and PPS first).
    static func decodesInHardware(_ units: [Data]) -> Bool {
        PanelHEVC(adaptiveResolution: false, requiresHardware: true).decode(units, display: false) { _ in }
    }

    deinit {
        if let session { VTDecompressionSessionInvalidate(session) }
    }

    private func configure() -> Bool {
        guard let video = parameters[32], let sequence = parameters[33], let picture = parameters[34] else { return false }
        var description: CMVideoFormatDescription?
        let status = video.withUnsafeBytes { videoBytes in
            sequence.withUnsafeBytes { sequenceBytes in
                picture.withUnsafeBytes { pictureBytes in
                    let pointers = [videoBytes, sequenceBytes, pictureBytes].map { $0.bindMemory(to: UInt8.self).baseAddress! }
                    return CMVideoFormatDescriptionCreateFromHEVCParameterSets(allocator: nil, parameterSetCount: 3,
                        parameterSetPointers: pointers, parameterSetSizes: [video.count, sequence.count, picture.count],
                        nalUnitHeaderLength: 4, extensions: nil, formatDescriptionOut: &description)
                }
            }
        }
        guard status == noErr, let description else { return false }
        let attributes: [CFString: Any] = [kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_32BGRA,
            kCVPixelBufferIOSurfacePropertiesKey: [:] as [CFString: Any], kCVPixelBufferMetalCompatibilityKey: true]
        if let session { VTDecompressionSessionInvalidate(session) }
        session = nil
        lastResolution = nil
        var specification: [String: Any] = ["DecoderUsage": 1]
        if requiresHardware {
            specification[kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder as String] = true
        }
        guard VTDecompressionSessionCreate(allocator: nil, formatDescription: description, decoderSpecification: specification as CFDictionary,
            imageBufferAttributes: attributes as CFDictionary, outputCallback: nil, decompressionSessionOut: &session) == noErr,
            let session else { return false }
        format = description
        color = PictureColor(description)
        VTSessionSetProperty(session, key: kVTDecompressionPropertyKey_RealTime, value: kCFBooleanTrue)
        adaptive = adaptiveResolution && VTSessionSetProperty(session, key: "NegotiationDetails" as CFString, value: "RVRA1:0;SW:1;FLS" as CFString) == noErr
            && VTSessionSetProperty(session, key: "VideoResolutionAdaptationType" as CFString, value: 3 as CFNumber) == noErr
        return true
    }

    /// Decodes one picture and hands its pixels to `receive`, scaled up to the full picture when
    /// the sender coded it smaller. `resolution` is the coded size when the caller already read it
    /// from the control trailer (and removed the trailer); otherwise the last slice is searched for
    /// one. With `display` false the picture is decoded as a reference only and `receive` is not
    /// called; nor is it when every surface to scale it into is still in use.
    func decode(_ units: [Data], resolution: PanelResolution? = nil, display: Bool = true,
                receive: @escaping @Sendable (IOSurface) -> Void) -> Bool {
        var bytes = Data()
        var active = resolution
        let lastSlice = units.lastIndex { $0.count >= 2 && ($0[$0.startIndex] >> 1) & 63 < 32 }
        for (index, unit) in units.enumerated() where unit.count >= 2 {
            let kind = Int((unit[unit.startIndex] >> 1) & 63)
            if (32...34).contains(kind) {
                if parameters[kind] != unit { parameters[kind] = unit; format = nil }
            } else if kind < 32 {
                if (16...21).contains(kind) { lastResolution = nil }
                // Only a stream that adapts its resolution carries the coded size in its slices.
                let trailer = index == lastSlice && resolution == nil && adaptiveResolution ? PanelResolution.trailer(in: unit) : nil
                if trailer != nil { active = trailer?.resolution }
                let size = unit.count - (trailer?.length ?? 0)
                withUnsafeBytes(of: UInt32(size).bigEndian) { bytes.append(contentsOf: $0) }
                bytes.append(unit.prefix(size))
            }
        }
        if bytes.isEmpty { return true }
        guard (format != nil && session != nil) || configure(), let format, let session else { return false }
        let extent = CMVideoFormatDescriptionGetDimensions(format)
        let full = PanelResolution(width: Int(extent.width), height: Int(extent.height))
        let coded = active ?? lastResolution ?? full
        guard coded.width <= full.width, coded.height <= full.height, adaptive || coded == full else { return false }
        let options = ["ActiveVideoResolution": ["Width": coded.width, "Height": coded.height]]
        var block: CMBlockBuffer?
        var sample: CMSampleBuffer?
        guard CMBlockBufferCreateWithMemoryBlock(allocator: nil, memoryBlock: nil, blockLength: bytes.count,
            blockAllocator: nil, customBlockSource: nil, offsetToData: 0, dataLength: bytes.count, flags: 0,
            blockBufferOut: &block) == noErr, let block,
            bytes.withUnsafeBytes({ CMBlockBufferReplaceDataBytes(with: $0.baseAddress!, blockBuffer: block,
                offsetIntoDestination: 0, dataLength: bytes.count) }) == noErr,
            CMSampleBufferCreateReady(allocator: nil, dataBuffer: block, formatDescription: format, sampleCount: 1,
                sampleTimingEntryCount: 0, sampleTimingArray: nil, sampleSizeEntryCount: 1,
                sampleSizeArray: [bytes.count], sampleBufferOut: &sample) == noErr, let sample else { return false }
        let decoded = DecodedPicture()
        let result = VTDecompressionSessionDecodeFrame(session, sampleBuffer: sample, flags: display ? [] : [._DoNotOutputFrame],
            frameOptions: adaptive ? options as CFDictionary : nil, infoFlagsOut: nil) {
            status, flags, image, _, _ in
            decoded.succeeded = status == noErr && (!display || !flags.contains(.frameDropped))
            if display { decoded.image = image }
        }
        guard result == noErr, decoded.succeeded else { return false }
        if display {
            guard let image = decoded.image, let reference = CVPixelBufferGetIOSurface(image)?.takeUnretainedValue() else { return false }
            let surface = unsafeBitCast(reference, to: IOSurface.self)
            guard coded.width <= surface.width, coded.height <= surface.height else { return false }
            color.apply(to: surface)
            if let output = coded.expanded(surface, to: full, into: &ring) { receive(output) }
        }
        lastResolution = coded
        return true
    }

    /// Where the decoder's callback leaves a picture. It is called before the decode call returns.
    private final class DecodedPicture: @unchecked Sendable {
        var succeeded = false
        var image: CVImageBuffer?
    }
}
