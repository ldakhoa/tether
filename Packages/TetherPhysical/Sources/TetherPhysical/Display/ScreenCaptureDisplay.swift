@preconcurrency import AVFoundation
import CoreMedia
import CoreMediaIO
import CoreVideo
import Foundation
import IOSurface
import Synchronization
import TetherCore

/// Finds the screen-capture source macOS offers for an iOS device on USB, the same public route
/// QuickTime Player's "New Movie Recording" uses.
public enum ScreenCaptureSources {
    /// Lets AVFoundation list the screens of connected iOS devices. They are hidden until a
    /// process opts in with this documented CoreMediaIO property.
    public static func enable() {
        var address = CMIOObjectPropertyAddress(
            mSelector: CMIOObjectPropertySelector(kCMIOHardwarePropertyAllowScreenCaptureDevices),
            mScope: CMIOObjectPropertyScope(kCMIOObjectPropertyScopeGlobal),
            mElement: CMIOObjectPropertyElement(kCMIOObjectPropertyElementMain)
        )
        var allow: UInt32 = 1
        _ = CMIOObjectSetPropertyData(
            CMIOObjectID(kCMIOObjectSystemObject), &address, 0, nil, UInt32(MemoryLayout<UInt32>.size), &allow
        )
    }

    public struct Source: Sendable, Hashable {
        public var uniqueID: String
        public var name: String
        public var modelID: String
    }

    /// External muxed sources that are not Continuity Cameras: the screens of iOS devices on USB.
    /// The Continuity Camera of the same phone appears too and is never opened.
    public static func sources() -> [Source] {
        enable()
        let discovery = AVCaptureDevice.DiscoverySession(deviceTypes: [.external], mediaType: .muxed, position: .unspecified)
        return discovery.devices
            .filter { !$0.isContinuityCamera }
            .map { Source(uniqueID: $0.uniqueID, name: $0.localizedName, modelID: $0.modelID) }
    }

    /// The source whose unique ID is the device's UDID. Compared without dashes and case, as
    /// the forms differ between device generations.
    static func device(forUDID udid: String) -> AVCaptureDevice? {
        enable()
        let wanted = normalize(udid)
        let discovery = AVCaptureDevice.DiscoverySession(deviceTypes: [.external], mediaType: .muxed, position: .unspecified)
        return discovery.devices.first { !$0.isContinuityCamera && normalize($0.uniqueID) == wanted }
    }

    public static func matches(uniqueID: String, udid: String) -> Bool {
        normalize(uniqueID) == normalize(udid)
    }

    private static func normalize(_ text: String) -> String {
        text.lowercased().filter { $0 != "-" }
    }

    /// Camera permission covers screen capture of a device. `.notDetermined` means asking would
    /// show a prompt, which only the user can answer.
    public static var authorization: AVAuthorizationStatus {
        AVCaptureDevice.authorizationStatus(for: .video)
    }

    /// Shows the macOS camera prompt. Call only in answer to something the user did.
    public static func requestAccess() async -> Bool {
        await AVCaptureDevice.requestAccess(for: .video)
    }
}

/// Live frames from a device's screen over USB through AVFoundation. Every frame is a
/// `CVPixelBuffer` backed by an IOSurface, handed on without copying.
public final class ScreenCaptureDisplay: NSObject, DeviceDisplay, @unchecked Sendable {
    // `session` and `output` are configured once in `init` and then only started and stopped on
    // `sessionQueue`; mutable state lives in `state`.
    private let session = AVCaptureSession()
    private let output = AVCaptureVideoDataOutput()
    private let sessionQueue = DispatchQueue(label: "dev.tether.physical.capture.session")
    private let frameQueue = DispatchQueue(label: "dev.tether.physical.capture.frames")
    private let broadcaster = Broadcaster<DisplayFrame>(delivery: .latestOnly, replaysLatest: true)

    public let sourceName: String

    public struct Statistics: Sendable, Hashable {
        public var frames: UInt64
        public var framesPerSecond: Double
        public var pixelSize: CGSize
        /// From the frame's presentation time to its arrival here.
        public var averageLatency: Duration?
        public var colorPrimaries: String?
        public var transferFunction: String?
    }

    private struct State {
        var info: DisplayInfo
        var sequence: UInt64 = 0
        var arrivals: [ContinuousClock.Instant] = []
        var latencies: [Double] = []
        var colorPrimaries: String?
        var transferFunction: String?
        var subscribers = 0
        var running = false
    }

    private let state: Mutex<State>

    /// Opens the device's screen source. Throws `.unsupported` when there is none (the device
    /// is on Wi-Fi), and `.operationFailed` when camera access has not been granted.
    public init(udid: String, fallbackInfo: DisplayInfo) throws {
        switch ScreenCaptureSources.authorization {
        case .authorized:
            break
        case .notDetermined:
            throw DeviceError.operationFailed(
                "Live mirroring needs camera access for Tether. Choose Allow when macOS asks, or turn it on in System Settings › Privacy & Security › Camera."
            )
        default:
            throw DeviceError.operationFailed(
                "Live mirroring needs camera access. Turn it on for Tether in System Settings › Privacy & Security › Camera."
            )
        }
        guard let device = ScreenCaptureSources.device(forUDID: udid) else {
            throw DeviceError.unsupported("live screen capture (connect the device with a USB cable and unlock it)")
        }
        sourceName = device.localizedName
        state = Mutex(State(info: fallbackInfo))
        super.init()

        let input = try AVCaptureDeviceInput(device: device)
        session.beginConfiguration()
        guard session.canAddInput(input) else {
            session.commitConfiguration()
            throw DeviceError.operationFailed("The screen of \(device.localizedName) is in use by another app.")
        }
        session.addInput(input)
        output.alwaysDiscardsLateVideoFrames = true
        output.videoSettings = [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
            kCVPixelBufferIOSurfacePropertiesKey as String: [String: Any](),
        ]
        output.setSampleBufferDelegate(self, queue: frameQueue)
        guard session.canAddOutput(output) else {
            session.commitConfiguration()
            throw DeviceError.operationFailed("Could not read frames from \(device.localizedName).")
        }
        session.addOutput(output)
        session.commitConfiguration()
    }

    deinit {
        let session = self.session
        sessionQueue.async { session.stopRunning() }
        broadcaster.finish()
    }

    public var info: DisplayInfo { state.withLock { $0.info } }
    public var latestFrame: DisplayFrame? { broadcaster.latest }

    public func frames() -> AsyncStream<DisplayFrame> {
        let upstream = broadcaster.stream()
        retain()
        return AsyncStream(bufferingPolicy: .bufferingNewest(1)) { continuation in
            let forward = Task {
                for await frame in upstream { continuation.yield(frame) }
                continuation.finish()
            }
            continuation.onTermination = { [weak self] _ in
                forward.cancel()
                self?.release()
            }
        }
    }

    /// Starts capture and waits for the first frame, for screenshots and measurements.
    public func firstFrame(timeout: Duration = .seconds(10)) async throws -> DisplayFrame {
        retain()
        defer { release() }
        let stream = broadcaster.stream()
        return try await withThrowingTaskGroup(of: DisplayFrame?.self) { group in
            group.addTask {
                for await frame in stream { return frame }
                return nil
            }
            group.addTask {
                try await Task.sleep(for: timeout)
                return nil
            }
            defer { group.cancelAll() }
            guard let first = try await group.next(), let frame = first else {
                throw DeviceError.timedOut("the first frame of the screen capture")
            }
            return frame
        }
    }

    public var statistics: Statistics {
        state.withLock { state in
            let now = ContinuousClock.now
            let recent = state.arrivals.filter { now - $0 < .seconds(5) }
            var fps = 0.0
            if let first = recent.first, recent.count > 1 {
                let span = now - first
                let seconds = Double(span.components.seconds) + Double(span.components.attoseconds) / 1e18
                fps = seconds > 0 ? Double(recent.count - 1) / seconds : 0
            }
            let latency = state.latencies.isEmpty ? nil : state.latencies.reduce(0, +) / Double(state.latencies.count)
            return Statistics(
                frames: state.sequence,
                framesPerSecond: fps,
                pixelSize: state.info.pixelSize,
                averageLatency: latency.map { .milliseconds(Int64($0 * 1000)) },
                colorPrimaries: state.colorPrimaries,
                transferFunction: state.transferFunction
            )
        }
    }

    private func retain() {
        let start = state.withLock { state -> Bool in
            state.subscribers += 1
            guard !state.running else { return false }
            state.running = true
            return true
        }
        if start {
            let session = self.session
            sessionQueue.async { session.startRunning() }
        }
    }

    private func release() {
        let stop = state.withLock { state -> Bool in
            state.subscribers = max(0, state.subscribers - 1)
            guard state.subscribers == 0, state.running else { return false }
            state.running = false
            return true
        }
        if stop {
            let session = self.session
            sessionQueue.async { session.stopRunning() }
        }
    }

    fileprivate func received(_ sampleBuffer: CMSampleBuffer) {
        guard
            let pixelBuffer = CMSampleBufferGetImageBuffer(sampleBuffer),
            let surfaceRef = CVPixelBufferGetIOSurface(pixelBuffer)?.takeUnretainedValue()
        else { return }
        let surface = unsafeBitCast(surfaceRef, to: IOSurface.self)
        let presentation = CMSampleBufferGetPresentationTimeStamp(sampleBuffer)
        let hostNow = CMClockGetTime(CMClockGetHostTimeClock())
        let latency = presentation.isValid ? CMTimeGetSeconds(CMTimeSubtract(hostNow, presentation)) : nil
        let primaries = CVBufferCopyAttachment(pixelBuffer, kCVImageBufferColorPrimariesKey, nil) as? String
        let transfer = CVBufferCopyAttachment(pixelBuffer, kCVImageBufferTransferFunctionKey, nil) as? String
        let width = CVPixelBufferGetWidth(pixelBuffer)
        let height = CVPixelBufferGetHeight(pixelBuffer)

        let frame = state.withLock { state -> DisplayFrame in
            state.sequence += 1
            state.arrivals.append(.now)
            if state.arrivals.count > 600 { state.arrivals.removeFirst(state.arrivals.count - 600) }
            if let latency, latency >= 0, latency < 5 {
                state.latencies.append(latency)
                if state.latencies.count > 120 { state.latencies.removeFirst() }
            }
            state.colorPrimaries = primaries
            state.transferFunction = transfer
            let size = CGSize(width: width, height: height)
            if state.info.pixelSize != size {
                state.info.pixelSize = size
            }
            if let primaries {
                state.info.colorSpaceName = Self.colorSpaceName(primaries: primaries)
            }
            return DisplayFrame(surface: surface, sequence: state.sequence)
        }
        broadcaster.send(frame)
    }

    /// The `CGColorSpace` name for a frame's colour primaries attachment.
    static func colorSpaceName(primaries: String) -> String {
        if primaries == (kCVImageBufferColorPrimaries_P3_D65 as String) { return CGColorSpace.displayP3 as String }
        if primaries == (kCVImageBufferColorPrimaries_ITU_R_2020 as String) { return CGColorSpace.itur_2020 as String }
        return CGColorSpace.sRGB as String
    }
}

extension ScreenCaptureDisplay: AVCaptureVideoDataOutputSampleBufferDelegate {
    public func captureOutput(_ output: AVCaptureOutput, didOutput sampleBuffer: CMSampleBuffer, from connection: AVCaptureConnection) {
        received(sampleBuffer)
    }
}
