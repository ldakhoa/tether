#if os(macOS)
import CoreGraphics
import CoreMedia
import CoreVideo
import Foundation
import IOSurface
import Synchronization
import TetherCore
import VideoToolbox

/// One encoded picture, ready for a `VideoFrame` message.
struct EncodedFrame: Sendable {
    var keyframe: Bool
    /// SPS and PPS on H.264 keyframes.
    var parameterSets: [Data]
    /// A JPEG image or AVCC NAL units with 4-byte big-endian lengths.
    var data: Data
    var captureMicros: UInt64
    /// When the picture reached the stream, before any pacing wait.
    var arrivedMicros: UInt64
    /// The `tag` the picture was given in `VideoEncoder.encode`.
    var tag: UInt64 = 0
}

/// A picture the encoder gave no frame for.
struct EncoderLoss: Sendable, Equatable {
    enum Kind: Sendable, Equatable {
        /// No frame came out for the picture, but the encoder still works and later pictures
        /// will come out. Either rate control left the picture out, as the low-latency encoder
        /// does whenever the target bitrate cannot hold it, or the encoder made a frame that
        /// could not be read; the encoder keeps such a frame as a reference, so `needsKeyframe`
        /// is then set.
        case dropped
        /// The encoder failed with this status. It may not encode anything again.
        case failed(OSStatus)
    }

    var kind: Kind
    /// The `tag` the picture was given in `VideoEncoder.encode`.
    var tag: UInt64
    /// Whether what follows cannot be decoded without a keyframe: the picture was to be one, or
    /// the encoder made a frame for it that could not be sent and that later frames refer to.
    var needsKeyframe: Bool
}

/// Hardware H.264 in low-latency mode: no frame reordering, real-time rate control, keyframes
/// only when asked for (and every 10 s as a safety net).
///
/// Some encoders, such as the software one a virtual Mac has, give no frame at all in low-latency
/// mode at small sizes. The stream then uses an encoder made with `lowLatency` off: the same
/// settings with the encoder's usual rate control, which holds the bitrate over a longer span.
/// A software encoder then keeps pictures to look ahead (about half a second of them), so each
/// picture is completed as it is given: a still screen's last picture comes out, and no picture
/// waits for the ones after it.
///
/// Frames come from an `IOSurface` the device keeps drawing into, so each one is first copied
/// (and scaled, and converted to 4:2:0) into a buffer of the encoder's own pool.
final class VideoEncoder: @unchecked Sendable {
    let width: Int32
    let height: Int32
    /// Whether the encoder uses low-latency rate control.
    let lowLatency: Bool
    /// What the pictures are encoded in. The stream says Display P3 of those that are, and BT.709 of
    /// all others.
    let colours: Colours
    private let pictureColours: CFDictionary?
    /// Whether each picture is completed as it is given: an encoder without low-latency rate
    /// control that runs in software keeps pictures to look ahead. A hardware one gives each
    /// frame as soon without being asked, and asking makes `encode` wait for it.
    private let completesEachPicture: Bool
    private let gaveFrame = Atomic(false)
    /// Whether a frame has come out of this encoder.
    var hasGivenFrame: Bool { gaveFrame.load(ordering: .relaxed) }
    private let encodeTimes = Mutex<Duration?>(nil)
    /// How long a picture takes on its way through the encoder, over the last pictures; zero before
    /// the first has come out.
    var encodeTime: Duration { encodeTimes.withLock { $0 } ?? .zero }
    private let session: VTCompressionSession
    private let transfer: VTPixelTransferSession
    private let output: @Sendable (EncodedFrame) -> Void
    /// Called for a picture the encoder gave no frame for, dropped or failed, on its callback thread.
    private let lost: (@Sendable (EncoderLoss) -> Void)?
    /// The session is used from the pipeline actor only; this guards against invalidation races.
    private let lock = Mutex(false)
    private let liveCounts: HostLiveCounts

    /// Why `encode` could not give a picture to the encoder: the session refused it, or the
    /// buffers it encodes from are gone. The encoder may not encode anything again.
    struct EncodeFailure: Error, LocalizedError, Equatable {
        var status: OSStatus
        var errorDescription: String? { "The video encoder failed (\(status))." }
    }

    /// Why a stream left H.264 when its encoder, with and without low-latency rate control, gave
    /// no frame for any picture it was given.
    struct NoFrames: Error, LocalizedError, Equatable {
        var errorDescription: String? { "The video encoder gives no frames." }
    }

    /// The pictures a second the bitrate is shared out over. An encoder keeps the rate it began with.
    let fps: Int

    init(
        width: Int32, height: Int32, fps: Int, bitrate: Int, lowLatency: Bool = true, colours: Colours = .sRGB,
        liveCounts: HostLiveCounts = .unowned,
        lost: (@Sendable (EncoderLoss) -> Void)? = nil,
        output: @escaping @Sendable (EncodedFrame) -> Void
    ) throws {
        if let status = Self.simulatedStartFailure.withLock({ $0 })?(width, height) {
            throw DeviceError.operationFailed("The video encoder could not start (\(status)).")
        }
        self.liveCounts = liveCounts
        self.width = width
        self.fps = fps
        self.height = height
        self.lowLatency = lowLatency
        self.colours = colours
        pictureColours = Self.pictureColours(colours)
        self.output = output
        self.lost = lost

        var specification: [CFString: Any] = [
            kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder: true,
        ]
        if lowLatency { specification[kVTVideoEncoderSpecification_EnableLowLatencyRateControl] = true }
        let sourceAttributes: [CFString: Any] = [
            kCVPixelBufferPixelFormatTypeKey: kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
            kCVPixelBufferWidthKey: width,
            kCVPixelBufferHeightKey: height,
            kCVPixelBufferIOSurfacePropertiesKey: [CFString: Any](),
        ]
        var created: VTCompressionSession?
        let status = VTCompressionSessionCreate(
            allocator: nil, width: width, height: height, codecType: kCMVideoCodecType_H264,
            encoderSpecification: specification as CFDictionary,
            imageBufferAttributes: sourceAttributes as CFDictionary,
            compressedDataAllocator: nil, outputCallback: nil, refcon: nil, compressionSessionOut: &created
        )
        guard status == noErr, let created else {
            throw DeviceError.operationFailed("The video encoder could not start (\(status)).")
        }
        session = created
        // MaximumRealTimeFrameRate is valid only after RealTime is enabled. A dictionary
        // has no iteration order, so set this prerequisite separately for every encoder.
        _ = VTSessionSetProperty(session, key: kVTCompressionPropertyKey_RealTime, value: kCFBooleanTrue)
        let properties: [CFString: Any] = [
            kVTCompressionPropertyKey_AllowFrameReordering: false,
            kVTCompressionPropertyKey_ProfileLevel: kVTProfileLevel_H264_ConstrainedHigh_AutoLevel,
            kVTCompressionPropertyKey_ExpectedFrameRate: fps,
            // The pacer can submit two pictures half an interval apart after a late callback.
            kVTCompressionPropertyKey_MaximumRealTimeFrameRate: fps * 2,
            kVTCompressionPropertyKey_AverageBitRate: bitrate,
            kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration: 10,
            kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality: true,
        ].merging(Self.colourProperties(colours)) { _, colour in colour }
        for (key, value) in properties {
            // Some keys are not supported by every encoder; the defaults are fine then.
            _ = VTSessionSetProperty(session, key: key, value: value as CFTypeRef)
        }
        let prepared = VTCompressionSessionPrepareToEncodeFrames(session)
        guard prepared == noErr else {
            VTCompressionSessionInvalidate(session)
            throw DeviceError.operationFailed("The video encoder could not prepare its buffers (\(prepared)).")
        }
        var hardware: CFTypeRef?
        let asked = withUnsafeMutablePointer(to: &hardware) {
            VTSessionCopyProperty(
                created, key: kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder, allocator: nil, valueOut: $0
            )
        }
        // An encoder that does not say is taken for a software one.
        completesEachPicture = !lowLatency && !(asked == noErr && (hardware as? Bool) == true)

        var transferSession: VTPixelTransferSession?
        guard VTPixelTransferSessionCreate(allocator: nil, pixelTransferSessionOut: &transferSession) == noErr, let transferSession else {
            VTCompressionSessionInvalidate(session)
            throw DeviceError.operationFailed("The video scaler could not start.")
        }
        VTSessionSetProperty(transferSession, key: kVTPixelTransferPropertyKey_ScalingMode, value: kVTScalingMode_Normal)
        VTSessionSetProperty(transferSession, key: kVTPixelTransferPropertyKey_RealTime, value: kCFBooleanTrue)
        VTSessionSetProperty(transferSession, key: kVTPixelTransferPropertyKey_DestinationYCbCrMatrix, value: Self.matrix)
        transfer = transferSession
        liveCounts.add(.encoders)
    }

    deinit {
        invalidate()
    }

    /// What a display's pictures are encoded in, as far as a stream can say it.
    enum Colours: Sendable {
        case sRGB
        case displayP3
        /// Any other space, such as BT.2020 or a linear one.
        case other

        /// From what the display says of its pictures; one that says nothing is sRGB.
        init(of info: DisplayInfo) {
            let name = info.colorSpaceName ?? CGColorSpace.sRGB as String
            self = name == CGColorSpace.displayP3 as String ? .displayP3 : name == CGColorSpace.sRGB as String ? .sRGB : .other
        }
    }

    /// What the stream says its pictures are, in the SPS's VUI: Display P3 or BT.709 primaries, and the
    /// BT.709 transfer function and Y'CbCr matrix. A Display P3 display's pictures are not converted:
    /// they are sent as Display P3, which a viewer shows as such (or maps to sRGB), where BT.709
    /// primaries would make it show them less saturated than they are. Browsers draw the BT.709
    /// transfer function as sRGB's, which both kinds of display use.
    static func colourProperties(_ colours: Colours) -> [CFString: Any] {
        [
            kVTCompressionPropertyKey_ColorPrimaries: primaries(colours),
            kVTCompressionPropertyKey_TransferFunction: transferFunction,
            kVTCompressionPropertyKey_YCbCrMatrix: matrix,
        ]
    }

    /// The same, said of a picture for the encoder. A picture that says anything else of its colours,
    /// or nothing, goes through a conversion of the encoder's own. That takes time, and a picture that
    /// names other colours comes out less sharp and in other colours. Nil for a picture that needs the
    /// conversion: the stream has no words for what it is encoded in.
    private static func pictureColours(_ colours: Colours) -> CFDictionary? {
        guard colours != .other else { return nil }
        return [
            kCVImageBufferColorPrimariesKey: primaries(colours),
            kCVImageBufferTransferFunctionKey: transferFunction,
            kCVImageBufferYCbCrMatrixKey: matrix,
        ] as CFDictionary
    }

    private static func primaries(_ colours: Colours) -> CFString {
        colours == .displayP3 ? kCVImageBufferColorPrimaries_P3_D65 : kCVImageBufferColorPrimaries_ITU_R_709_2
    }
    private static var transferFunction: CFString { kCVImageBufferTransferFunction_ITU_R_709_2 }
    private static var matrix: CFString { kCVImageBufferYCbCrMatrix_ITU_R_709_2 }

    func invalidate() {
        let wasInvalid = lock.withLock { invalid -> Bool in
            defer { invalid = true }
            return invalid
        }
        guard !wasInvalid else { return }
        liveCounts.remove(.encoders)
        VTCompressionSessionCompleteFrames(session, untilPresentationTimeStamp: .invalid)
        VTCompressionSessionInvalidate(session)
        VTPixelTransferSessionInvalidate(transfer)
    }

    /// Waits for the frames already given to the encoder to come out, so none of them follows
    /// whatever is sent next. The session stays usable.
    func finishFrames() {
        guard !lock.withLock({ $0 }) else { return }
        VTCompressionSessionCompleteFrames(session, untilPresentationTimeStamp: .invalid)
    }

    func setBitrate(_ bitrate: Int) {
        VTSessionSetProperty(session, key: kVTCompressionPropertyKey_AverageBitRate, value: bitrate as CFNumber)
    }

    /// Encodes `surface`. `tag` comes back in the `EncodedFrame`, or in the `EncoderLoss` if the
    /// picture gives no frame.
    ///
    /// Throws `EncodeFailure` when the encoder could not take the picture, and `DeviceError` when
    /// the display's surface could not be read.
    func encode(_ surface: IOSurface, captureMicros: UInt64, arrivedMicros: UInt64, forceKeyframe: Bool, tag: UInt64 = 0) throws {
        guard !lock.withLock({ $0 }) else { return }
        if let status = Self.simulatedEncodeFailure.withLock({ $0 })?(width, height, forceKeyframe) {
            throw EncodeFailure(status: status)
        }
        if let loss = Self.simulatedLoss.withLock({ $0 })?(width, height, forceKeyframe)
            ?? (lowLatency ? Self.simulatedLowLatencyLoss.withLock({ $0 })?(width, height, forceKeyframe) : nil) {
            let lost = self.lost
            let report = EncoderLoss(kind: loss, tag: tag, needsKeyframe: forceKeyframe)
            if let deliver = Self.simulatedLossReport.withLock({ $0 }) {
                deliver { lost?(report) }
            } else {
                DispatchQueue.global().async { lost?(report) }
            }
            return
        }
        let begun = ContinuousClock.now
        var source: Unmanaged<CVPixelBuffer>?
        let surfaceRef = unsafeBitCast(surface, to: IOSurfaceRef.self)
        guard CVPixelBufferCreateWithIOSurface(nil, surfaceRef, nil, &source) == kCVReturnSuccess, let source = source?.takeRetainedValue() else {
            throw DeviceError.operationFailed("Could not read the display surface.")
        }
        // A session that has lost its pool can no longer encode: an invalidated session does that.
        guard let pool = VTCompressionSessionGetPixelBufferPool(session) else {
            throw EncodeFailure(status: kVTInvalidSessionErr)
        }
        var destination: CVPixelBuffer?
        let allocated = CVPixelBufferPoolCreatePixelBuffer(nil, pool, &destination)
        guard allocated == kCVReturnSuccess, let destination else {
            throw EncodeFailure(status: allocated == kCVReturnSuccess ? kVTInvalidSessionErr : allocated)
        }
        let copied = VTPixelTransferSessionTransferImage(transfer, from: source, to: destination)
        guard copied == noErr else {
            throw EncodeFailure(status: copied)
        }
        // The scaled picture took over what the surface says of its colours. Those are not the stream's
        // words, and what the display says is what counts: a simulator's surface says Display P3
        // although it holds sRGB.
        if let pictureColours {
            CVBufferRemoveAllAttachments(destination)
            CVBufferSetAttachments(destination, pictureColours, .shouldPropagate)
        }
        let options: CFDictionary? = forceKeyframe ? [kVTEncodeFrameOptionKey_ForceKeyFrame: true] as CFDictionary : nil
        let output = self.output
        let lost = self.lost
        let status = VTCompressionSessionEncodeFrame(
            session,
            imageBuffer: destination,
            presentationTimeStamp: CMTime(value: CMTimeValue(captureMicros), timescale: 1_000_000),
            duration: .invalid,
            frameProperties: options,
            infoFlagsOut: nil
        ) { [weak self] status, _, sample in
            guard status == noErr else {
                lost?(EncoderLoss(kind: .failed(status), tag: tag, needsKeyframe: forceKeyframe))
                return
            }
            // No sample: rate control left the picture out, and nothing refers to it.
            guard let sample else {
                lost?(EncoderLoss(kind: .dropped, tag: tag, needsKeyframe: forceKeyframe))
                return
            }
            // A frame that cannot be read is still a reference for the frames after it.
            guard var frame = Self.extract(sample, captureMicros: captureMicros, arrivedMicros: arrivedMicros) else {
                lost?(EncoderLoss(kind: .dropped, tag: tag, needsKeyframe: true))
                return
            }
            frame.tag = tag
            // An encoder's first picture takes several times as long as those after it.
            if let self, gaveFrame.exchange(true, ordering: .relaxed) {
                let time = ContinuousClock.now - begun
                encodeTimes.withLock { $0 = $0.map { $0 + (time - $0) / 8 } ?? time }
            }
            output(frame)
        }
        guard status == noErr else {
            throw EncodeFailure(status: status)
        }
        if completesEachPicture {
            VTCompressionSessionCompleteFrames(
                session, untilPresentationTimeStamp: CMTime(value: CMTimeValue(captureMicros), timescale: 1_000_000)
            )
        }
    }

    /// For tests: decides, for each picture given to an encoder of a width and height, whether
    /// it gives no frame, as a real encoder's rate control or a failing encoder would. Nil (the
    /// default) encodes every picture.
    static let simulatedLoss = Mutex<(@Sendable (_ width: Int32, _ height: Int32, _ forcedKeyframe: Bool) -> EncoderLoss.Kind?)?>(nil)

    /// For tests: delivers the report of a simulated loss, as late as the test likes. Nil (the
    /// default) reports each at once, on a queue of the system's.
    static let simulatedLossReport = Mutex<(@Sendable (_ report: @escaping @Sendable () -> Void) -> Void)?>(nil)

    /// For tests: as `simulatedLoss`, for low-latency encoders only, as an encoder that gives no
    /// frame in low-latency mode at some sizes does. Checked after `simulatedLoss`.
    static let simulatedLowLatencyLoss = Mutex<(@Sendable (_ width: Int32, _ height: Int32, _ forcedKeyframe: Bool) -> EncoderLoss.Kind?)?>(nil)

    /// For tests: decides, for each picture given to an encoder of a width and height, whether
    /// `encode` refuses it with a status, as an encoder whose session has died does. Nil (the
    /// default) refuses none. Checked before `simulatedLoss`.
    static let simulatedEncodeFailure = Mutex<(@Sendable (_ width: Int32, _ height: Int32, _ forcedKeyframe: Bool) -> OSStatus?)?>(nil)

    /// For tests: decides, for each encoder of a width and height about to be created, whether
    /// it cannot start, with this status. Nil (the default) starts every encoder.
    static let simulatedStartFailure = Mutex<(@Sendable (_ width: Int32, _ height: Int32) -> OSStatus?)?>(nil)

    // MARK: Sizes low-latency mode gives nothing at

    private struct Size: Hashable {
        var width: Int32
        var height: Int32
    }

    /// The encoded sizes at which a low-latency encoder of this Mac gave no frame for a sustained
    /// time, so that later encoders of that size, in any stream, start without it. The encoder
    /// VideoToolbox picks does not change while the app runs, and few sizes are ever encoded,
    /// so this stays small; it is capped all the same.
    private static let lowLatencyGivesNothing = Mutex<Set<Size>>([])

    /// Whether an encoder of this size should use low-latency rate control.
    static func lowLatencyWorks(width: Int32, height: Int32) -> Bool {
        !lowLatencyGivesNothing.withLock { $0.contains(Size(width: width, height: height)) }
    }

    /// Records that a low-latency encoder of this size gave no frames.
    static func lowLatencyGaveNothing(width: Int32, height: Int32) {
        lowLatencyGivesNothing.withLock { sizes in
            guard sizes.count < 64 else { return }
            sizes.insert(Size(width: width, height: height))
        }
    }

    /// For tests: forgets the sizes `lowLatencyGaveNothing` recorded.
    static func forgetLowLatencySizes() {
        lowLatencyGivesNothing.withLock { $0.removeAll() }
    }

    private static func extract(_ sample: CMSampleBuffer, captureMicros: UInt64, arrivedMicros: UInt64) -> EncodedFrame? {
        guard let block = CMSampleBufferGetDataBuffer(sample) else { return nil }
        let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false) as? [[CFString: Any]]
        let notSync = attachments?.first?[kCMSampleAttachmentKey_NotSync] as? Bool ?? false
        let keyframe = !notSync

        var parameterSets: [Data] = []
        if keyframe, let format = CMSampleBufferGetFormatDescription(sample) {
            var count = 0
            CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                format, parameterSetIndex: 0, parameterSetPointerOut: nil, parameterSetSizeOut: nil,
                parameterSetCountOut: &count, nalUnitHeaderLengthOut: nil
            )
            for index in 0..<count {
                var pointer: UnsafePointer<UInt8>?
                var size = 0
                if CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                    format, parameterSetIndex: index, parameterSetPointerOut: &pointer, parameterSetSizeOut: &size,
                    parameterSetCountOut: nil, nalUnitHeaderLengthOut: nil
                ) == noErr, let pointer {
                    parameterSets.append(Data(bytes: pointer, count: size))
                }
            }
        }

        let length = CMBlockBufferGetDataLength(block)
        var data = Data(count: length)
        let copied = data.withUnsafeMutableBytes { buffer in
            CMBlockBufferCopyDataBytes(block, atOffset: 0, dataLength: length, destination: buffer.baseAddress!)
        }
        guard copied == kCMBlockBufferNoErr else { return nil }
        return EncodedFrame(keyframe: keyframe, parameterSets: parameterSets, data: data, captureMicros: captureMicros, arrivedMicros: arrivedMicros)
    }

    /// `fps`, or 60 when pictures of this size at that rate are more than H.264 level 5.2 allows:
    /// browsers and devices may refuse to decode a higher level. A rate in between would leave out
    /// some of the device's pictures and make its movement uneven.
    static func rateWithinLevel(_ fps: Int, width: Int32, height: Int32) -> Int {
        let macroblocks = Int((width + 15) / 16) * Int((height + 15) / 16)
        return macroblocks * fps <= 2_073_600 ? fps : min(fps, 60)
    }

    /// The encoded size for a source of `pixelSize` whose longer side may not exceed `maxLongSide`
    /// (0: no limit). Both sides even, as the encoder needs.
    static func encodedSize(for pixelSize: CGSize, maxLongSide: Int) -> (width: Int32, height: Int32) {
        var width = Double(pixelSize.width)
        var height = Double(pixelSize.height)
        let longSide = max(width, height)
        if maxLongSide > 0, longSide > Double(maxLongSide) {
            let scale = Double(maxLongSide) / longSide
            width *= scale
            height *= scale
        }
        let even = { (value: Double) -> Int32 in max(2, Int32((value / 2).rounded()) * 2) }
        return (even(width), even(height))
    }
}
#endif
