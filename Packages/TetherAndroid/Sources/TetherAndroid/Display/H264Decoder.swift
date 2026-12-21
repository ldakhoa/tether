import Accelerate
import CoreMedia
import CoreVideo
import Foundation
import IOSurface
import Synchronization
import TetherCore
import VideoToolbox

/// Parses Annex-B H.264 byte streams into NAL units and converts them into AVCC format for
/// `VideoToolbox`.
enum H264AnnexB {
    struct ParsedUnit: Sendable, Equatable {
        /// H.264 NAL unit type (lower 5 bits of the first byte): 7 = SPS, 8 = PPS, 5 = IDR, 1 = non-IDR.
        var type: UInt8
        var data: Data
    }

    /// Splits an Annex-B buffer (`00 00 01` or `00 00 00 01` start codes) into raw NAL units without
    /// their start codes.
    static func split(_ annexB: Data) -> [ParsedUnit] {
        let bytes = [UInt8](annexB)
        let count = bytes.count
        var units: [ParsedUnit] = []
        var i = 0
        var unitStart: Int?

        while i < count {
            var startCodeLen = 0
            if i + 3 < count && bytes[i] == 0 && bytes[i + 1] == 0 && bytes[i + 2] == 0 && bytes[i + 3] == 1 {
                startCodeLen = 4
            } else if i + 2 < count && bytes[i] == 0 && bytes[i + 1] == 0 && bytes[i + 2] == 1 {
                startCodeLen = 3
            }
            if startCodeLen > 0 {
                if let start = unitStart, i > start {
                    let type = bytes[start] & 0x1F
                    units.append(ParsedUnit(type: type, data: Data(bytes[start..<i])))
                }
                i += startCodeLen
                unitStart = i
            } else {
                i += 1
            }
        }
        if let start = unitStart, count > start {
            let type = bytes[start] & 0x1F
            units.append(ParsedUnit(type: type, data: Data(bytes[start..<count])))
        }
        return units
    }

    /// Encodes one or more NAL units into AVCC 4-byte big-endian length-prefixed payload bytes.
    static func avccPayload(from units: [ParsedUnit]) -> Data {
        let total = units.reduce(0) { $0 + 4 + $1.data.count }
        var out = Data(capacity: total)
        for unit in units {
            out.appendBE(UInt32(unit.data.count))
            out.append(unit.data)
        }
        return out
    }
}

/// Hardware-accelerated H.264 display backed by `VideoToolbox` (`VTDecompressionSession`),
/// turning frames from `TetherAndroidAgent` into `IOSurface`-backed `DisplayFrame`s.
///
/// Automatically reallocates its output format whenever the device rotates or a foldable switches
/// displays.
final class AndroidVideoDisplay: DeviceDisplay {
    struct Geometry: Sendable, Equatable {
        /// Logical display pixel size as currently shown (already rotated by `rotation`).
        var logicalWidth: Int
        var logicalHeight: Int
        /// Encoded H.264 stream pixel size (may be scaled down when longest edge > 1920).
        var videoWidth: Int
        var videoHeight: Int
        var densityDpi: Int
        /// Android `Surface.ROTATION_*` (0..3).
        var rotation: Int
        var displayID: Int

        /// Natural (portrait) display size in logical pixels.
        var nativePixelSize: CGSize {
            let swapped = (rotation % 2) != 0
            return swapped
                ? CGSize(width: logicalHeight, height: logicalWidth)
                : CGSize(width: logicalWidth, height: logicalHeight)
        }

        /// Natural (portrait) video size in decoded pixels.
        var nativeVideoPixelSize: CGSize {
            let swapped = (rotation % 2) != 0
            return swapped
                ? CGSize(width: videoHeight, height: videoWidth)
                : CGSize(width: videoWidth, height: videoHeight)
        }

        /// Display points per encoded video pixel, so `info.pointSize` matches the device's real
        /// density-independent point size even when video is capped at 1920 px.
        var effectiveScale: Double {
            let nativeScale = AndroidParsing.scale(density: densityDpi)
            let nativeLogicalW = nativePixelSize.width
            let nativeVideoW = nativeVideoPixelSize.width
            guard nativeLogicalW > 0, nativeVideoW > 0 else { return nativeScale }
            return nativeScale * (nativeVideoW / nativeLogicalW)
        }

        var displayInfo: DisplayInfo {
            let density = AndroidParsing.scale(density: densityDpi)
            let points = CGSize(width: nativePixelSize.width / density, height: nativePixelSize.height / density)
            return DisplayInfo(pixelSize: nativeVideoPixelSize, scale: effectiveScale, logicalPointSize: points)
        }
    }

    private struct SendableVTSession: @unchecked Sendable {
        let raw: VTDecompressionSession
    }

    private struct SendableFormatDescription: @unchecked Sendable {
        let raw: CMVideoFormatDescription
    }

    private struct State {
        var info: DisplayInfo
        var geometry: Geometry?
        var sequence: UInt64 = 0
        var sps: Data?
        var pps: Data?
        var formatDescription: SendableFormatDescription?
        var session: SendableVTSession?
        var rotationSurfaces: [IOSurface] = []
        var rotationSurfaceSize: (Int, Int) = (0, 0)
        var nextSurface = 0
        var invalidated = false
    }

    private let state: Mutex<State>
    private let broadcaster = Broadcaster<DisplayFrame>(delivery: .latestOnly, replaysLatest: true)

    init(initialInfo: DisplayInfo) {
        self.state = Mutex(State(info: initialInfo))
    }

    deinit {
        invalidate()
    }

    var info: DisplayInfo { state.withLock { $0.info } }

    var geometry: Geometry? { state.withLock { $0.geometry } }

    var latestFrame: DisplayFrame? { broadcaster.latest }

    func frames() -> AsyncStream<DisplayFrame> { broadcaster.stream() }

    func invalidate() {
        let session = state.withLock { state -> SendableVTSession? in
            state.invalidated = true
            let s = state.session
            state.session = nil
            state.formatDescription = nil
            state.rotationSurfaces = []
            return s
        }
        if let session {
            VTDecompressionSessionInvalidate(session.raw)
        }
        broadcaster.finish()
    }

    /// Updates the stream's geometry before a new SPS/PPS and IDR arrive (rotation or fold).
    func updateGeometry(_ geometry: Geometry) {
        let oldSession = state.withLock { state -> SendableVTSession? in
            let s = state.session
            state.session = nil
            state.formatDescription = nil
            state.sps = nil
            state.pps = nil
            state.geometry = geometry
            state.info = geometry.displayInfo
            return s
        }
        if let oldSession {
            VTDecompressionSessionInvalidate(oldSession.raw)
        }
        broadcaster.clearLatest()
    }

    /// Feeds one Annex-B H.264 access unit from the agent into the hardware decoder.
    func receiveH264(_ annexB: Data, presentationTimeUs: Int64) {
        let units = H264AnnexB.split(annexB)
        guard !units.isEmpty else { return }

        var sps: Data?
        var pps: Data?
        var sliceUnits: [H264AnnexB.ParsedUnit] = []
        for unit in units {
            switch unit.type {
            case 7: sps = unit.data
            case 8: pps = unit.data
            case 6, 9: break  // SEI / AUD
            default: sliceUnits.append(unit)
            }
        }

        if sps != nil || pps != nil {
            reconfigureDecoderIfReady(newSPS: sps, newPPS: pps)
        }

        guard !sliceUnits.isEmpty else { return }
        let (session, formatDesc) = state.withLock { ($0.session, $0.formatDescription) }
        guard let session, let formatDesc else { return }

        let avcc = H264AnnexB.avccPayload(from: sliceUnits)
        decode(avcc: avcc, ptsUs: presentationTimeUs, session: session.raw, formatDescription: formatDesc.raw)
    }

    private func reconfigureDecoderIfReady(newSPS: Data?, newPPS: Data?) {
        let (sps, pps, invalidated) = state.withLock { state -> (Data?, Data?, Bool) in
            if let newSPS { state.sps = newSPS }
            if let newPPS { state.pps = newPPS }
            return (state.sps, state.pps, state.invalidated)
        }
        guard !invalidated, let sps, let pps else { return }

        var formatDesc: CMVideoFormatDescription?
        let status: OSStatus = sps.withUnsafeBytes { spsBuf in
            pps.withUnsafeBytes { ppsBuf in
                guard let spsPtr = spsBuf.bindMemory(to: UInt8.self).baseAddress,
                    let ppsPtr = ppsBuf.bindMemory(to: UInt8.self).baseAddress
                else { return -1 }
                let pointers: [UnsafePointer<UInt8>] = [spsPtr, ppsPtr]
                let sizes: [Int] = [sps.count, pps.count]
                return CMVideoFormatDescriptionCreateFromH264ParameterSets(
                    allocator: kCFAllocatorDefault,
                    parameterSetCount: 2,
                    parameterSetPointers: pointers,
                    parameterSetSizes: sizes,
                    nalUnitHeaderLength: 4,
                    formatDescriptionOut: &formatDesc
                )
            }
        }
        guard status == noErr, let formatDesc else { return }

        let attributes: [CFString: Any] = [
            kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_32BGRA,
            kCVPixelBufferIOSurfacePropertiesKey: [CFString: Any](),
        ]
        var newSession: VTDecompressionSession?
        let created = VTDecompressionSessionCreate(
            allocator: kCFAllocatorDefault,
            formatDescription: formatDesc,
            decoderSpecification: nil,
            imageBufferAttributes: attributes as CFDictionary,
            outputCallback: nil,
            decompressionSessionOut: &newSession
        )
        guard created == noErr, let newSession else { return }
        VTSessionSetProperty(newSession, key: kVTDecompressionPropertyKey_RealTime, value: kCFBooleanTrue)

        let wrappedSession = SendableVTSession(raw: newSession)
        let wrappedFormat = SendableFormatDescription(raw: formatDesc)
        let oldSession = state.withLock { state -> SendableVTSession? in
            if state.invalidated { return wrappedSession }
            let old = state.session
            state.formatDescription = wrappedFormat
            state.session = wrappedSession
            return old
        }
        if let oldSession {
            VTDecompressionSessionInvalidate(oldSession.raw)
        }
    }

    private func decode(
        avcc: Data,
        ptsUs: Int64,
        session: VTDecompressionSession,
        formatDescription: CMVideoFormatDescription
    ) {
        var blockBuffer: CMBlockBuffer?
        let length = avcc.count
        guard CMBlockBufferCreateWithMemoryBlock(
            allocator: kCFAllocatorDefault,
            memoryBlock: nil,
            blockLength: length,
            blockAllocator: kCFAllocatorDefault,
            customBlockSource: nil,
            offsetToData: 0,
            dataLength: length,
            flags: 0,
            blockBufferOut: &blockBuffer
        ) == kCMBlockBufferNoErr, let blockBuffer else { return }

        let copied = avcc.withUnsafeBytes { bytes -> OSStatus in
            guard let base = bytes.baseAddress else { return -1 }
            return CMBlockBufferReplaceDataBytes(with: base, blockBuffer: blockBuffer, offsetIntoDestination: 0, dataLength: length)
        }
        guard copied == kCMBlockBufferNoErr else { return }

        var timing = CMSampleTimingInfo(
            duration: .invalid,
            presentationTimeStamp: CMTime(value: ptsUs, timescale: 1_000_000),
            decodeTimeStamp: .invalid
        )
        var sampleSize = length
        var sampleBuffer: CMSampleBuffer?
        guard CMSampleBufferCreateReady(
            allocator: kCFAllocatorDefault,
            dataBuffer: blockBuffer,
            formatDescription: formatDescription,
            sampleCount: 1,
            sampleTimingEntryCount: 1,
            sampleTimingArray: &timing,
            sampleSizeEntryCount: 1,
            sampleSizeArray: &sampleSize,
            sampleBufferOut: &sampleBuffer
        ) == noErr, let sampleBuffer else { return }

        var infoFlags: VTDecodeInfoFlags = []
        VTDecompressionSessionDecodeFrame(
            session,
            sampleBuffer: sampleBuffer,
            flags: [],
            infoFlagsOut: &infoFlags
        ) { [weak self] status, _, imageBuffer, presentationTime, _ in
            guard status == noErr, let imageBuffer else { return }
            self?.deliver(pixelBuffer: imageBuffer, sourceTime: presentationTime.isNumeric ? presentationTime.seconds : nil)
        }
    }

    /// - Parameter sourceTime: When the device drew the picture, on its own clock.
    private func deliver(pixelBuffer: CVPixelBuffer, sourceTime: TimeInterval?) {
        let geometry = state.withLock { $0.geometry }
        let rotation = geometry?.rotation ?? 0
        let turns = AndroidDisplay.clockwiseTurnsToNative(emulatorRotation: rotation)

        // Always copy into our own 3-surface ring buffer (even when `turns == 0`) so VideoToolbox
        // can recycle its internal CVPixelBuffer pool immediately without overwriting a frame
        // while Core Animation or the remote H.264 encoder is still reading it.
        guard let surface = copyAndRotate(pixelBuffer: pixelBuffer, clockwiseTurns: turns) else {
            return
        }

        let frame = state.withLock { state -> DisplayFrame? in
            guard !state.invalidated else { return nil }
            state.sequence += 1
            return DisplayFrame(surface: surface, sequence: state.sequence, sourceTime: sourceTime)
        }
        if let frame {
            broadcaster.send(frame)
        }
    }

    private func copyAndRotate(pixelBuffer: CVPixelBuffer, clockwiseTurns turns: Int) -> IOSurface? {
        CVPixelBufferLockBaseAddress(pixelBuffer, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(pixelBuffer, .readOnly) }
        guard let baseAddress = CVPixelBufferGetBaseAddress(pixelBuffer) else { return nil }

        let srcW = CVPixelBufferGetWidth(pixelBuffer)
        let srcH = CVPixelBufferGetHeight(pixelBuffer)
        let srcRowBytes = CVPixelBufferGetBytesPerRow(pixelBuffer)
        let normalizedTurns = ((turns % 4) + 4) % 4
        let swapped = normalizedTurns % 2 == 1
        let dstW = swapped ? srcH : srcW
        let dstH = swapped ? srcW : srcH

        guard let surface = nextRotationSurface(width: dstW, height: dstH) else { return nil }
        surface.lock(options: [], seed: nil)
        defer { surface.unlock(options: [], seed: nil) }

        var src = vImage_Buffer(
            data: baseAddress,
            height: vImagePixelCount(srcH),
            width: vImagePixelCount(srcW),
            rowBytes: srcRowBytes
        )
        var dst = vImage_Buffer(
            data: surface.baseAddress,
            height: vImagePixelCount(dstH),
            width: vImagePixelCount(dstW),
            rowBytes: surface.bytesPerRow
        )
        if normalizedTurns == 0 {
            guard vImageCopyBuffer(&src, &dst, 4, vImage_Flags(kvImageNoFlags)) == kvImageNoError else { return nil }
            return surface
        }
        let constant: UInt8 =
            switch normalizedTurns {
            case 1: UInt8(kRotate90DegreesClockwise)
            case 2: UInt8(kRotate180DegreesClockwise)
            default: UInt8(kRotate90DegreesCounterClockwise)
            }
        var black: [UInt8] = [0, 0, 0, 255]
        guard vImageRotate90_ARGB8888(&src, &dst, constant, &black, vImage_Flags(kvImageNoFlags)) == kvImageNoError else {
            return nil
        }
        return surface
    }

    private func nextRotationSurface(width: Int, height: Int) -> IOSurface? {
        state.withLock { state -> IOSurface? in
            if state.rotationSurfaceSize != (width, height) || state.rotationSurfaces.isEmpty {
                let allocated = (0..<3).compactMap { _ in try? AndroidDisplay.makeSurface(width: width, height: height) }
                guard !allocated.isEmpty else { return nil }
                state.rotationSurfaces = allocated
                state.rotationSurfaceSize = (width, height)
                state.nextSurface = 0
            }
            let surface = state.rotationSurfaces[state.nextSurface]
            state.nextSurface = (state.nextSurface + 1) % state.rotationSurfaces.count
            return surface
        }
    }
}
