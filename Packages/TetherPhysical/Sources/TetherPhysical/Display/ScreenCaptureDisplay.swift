@preconcurrency import AVFoundation
import CoreMedia
import CoreMediaIO
import CoreVideo
import Foundation
import IOSurface
import OSLog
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

    private static func screens() -> [AVCaptureDevice] {
        enable()
        return AVCaptureDevice.DiscoverySession(deviceTypes: [.external], mediaType: .muxed, position: .unspecified)
            .devices.filter { !$0.isContinuityCamera }
    }

    /// External muxed sources that are not Continuity Cameras: the screens of iOS devices on USB.
    /// The Continuity Camera of the same phone appears too and is never opened.
    public static func sources() -> [Source] {
        screens().map { Source(uniqueID: $0.uniqueID, name: $0.localizedName, modelID: $0.modelID) }
    }

    /// The source with this unique ID, as `sources` lists it.
    static func device(withUniqueID uniqueID: String) -> AVCaptureDevice? {
        screens().first { $0.uniqueID == uniqueID }
    }

    enum MatchKey: String, Sendable { case udid, coreDeviceID, name }

    /// A real device the backend knows, connected or not.
    struct KnownDevice: Hashable, Sendable {
        var udid: String?
        var coreDeviceID: String
        var name: String
        /// How it is connected, as CoreDevice says it; nil when it is not connected in any way.
        var transport: String?
    }

    /// Why no source is taken for a device. The raw values go into the log, so they name nobody.
    enum NoMatch: String, Error {
        case notListed = "no source has its identifier or its name"
        case nameless = "no source has its identifier, and it has no name"
        case severalSourcesNamed = "several sources have its name"
        case sourceOfAnotherDevice = "the source with its name belongs to another device"
        case nameOfAnotherDevice = "another device has the same name"
    }

    /// The index of the source for the device, and what it was matched by.
    ///
    /// Older devices give their source the UDID as its unique ID, compared without dashes and case
    /// as the forms differ between device generations; newer ones a UUID, which is tried against the
    /// CoreDevice identifier. When neither matches, the one source named like the device is taken, as
    /// macOS names a source after its device. A name proves little, though: people have two devices
    /// called "iPhone", and only one of them on the cable. So a name counts only when no other source
    /// and no other device in `known`, the latest listing, has it, and never for a source with the
    /// identifier of another device. Devices stay listed long after they are gone, though, and their
    /// successors often have their names: another device with the name does no harm while it has no
    /// connection at all and the wanted one is listed on the cable.
    static func match(
        _ sources: [(uniqueID: String, name: String)], udid: String, coreDeviceID: String? = nil, name: String?,
        known: [KnownDevice] = []
    ) throws(NoMatch) -> (index: Int, key: MatchKey) {
        let wanted = normalize(udid)
        if let index = sources.firstIndex(where: { normalize($0.uniqueID) == wanted }) { return (index, .udid) }
        if let coreDeviceID, !coreDeviceID.isEmpty {
            let wantedID = normalize(coreDeviceID)
            if let index = sources.firstIndex(where: { normalize($0.uniqueID) == wantedID }) { return (index, .coreDeviceID) }
        }
        let shown = shownName(name ?? "")
        guard !shown.isEmpty else { throw .nameless }
        let named = sources.indices.filter { shownName(sources[$0].name) == shown }
        guard let index = named.first else { throw .notListed }
        guard named.count == 1 else { throw .severalSourcesNamed }
        // A device paired anew can be listed under its old identifier as well: that is no other device.
        let isWanted = { (device: KnownDevice) in
            device.udid.map(normalize) == wanted || coreDeviceID.map(normalize) == normalize(device.coreDeviceID)
        }
        let others = known.filter { !isWanted($0) }
        let identifier = normalize(sources[index].uniqueID)
        if others.contains(where: { $0.udid.map(normalize) == identifier || normalize($0.coreDeviceID) == identifier }) {
            throw .sourceOfAnotherDevice
        }
        let twins = others.filter { shownName($0.name) == shown }
        if !twins.isEmpty {
            let isOnCable = known.contains { isWanted($0) && PhysicalMapping.connectionKind($0.transport) == .usb }
            guard isOnCable, twins.allSatisfy({ $0.transport == nil }) else { throw .nameOfAnotherDevice }
        }
        return (index, .name)
    }

    /// Looks for the device's source until `wait` has passed. What `sources` and `known` answer can
    /// change meanwhile, so both are asked anew at each look.
    ///
    /// - Returns: The source's unique ID and what it was matched by. Throws the last look's reason.
    static func find(
        udid: String, coreDeviceID: String?, name: String?, wait: Duration, every pause: Duration = .milliseconds(100),
        sources: @Sendable () -> [(uniqueID: String, name: String)], known: @Sendable () -> [KnownDevice]
    ) async throws(NoMatch) -> (uniqueID: String, key: MatchKey) {
        let start = ContinuousClock.now
        while true {
            let listed = sources()
            do {
                let found = try match(listed, udid: udid, coreDeviceID: coreDeviceID, name: name, known: known())
                return (listed[found.index].uniqueID, found.key)
            } catch {
                guard ContinuousClock.now - start < wait, (try? await Task.sleep(for: pause)) != nil else { throw error }
            }
        }
    }

    /// The length and dash count of each source's unique ID and of the UDID, for the log: enough
    /// to see why they differ without writing the identifiers themselves.
    static func idShapes(udid: String) -> String {
        func shape(_ id: String) -> String { "\(id.count) chars, \(id.filter { $0 == "-" }.count) dashes" }
        let sources = screens().map { shape($0.uniqueID) }
        return "UDID \(shape(udid)); sources: \(sources.joined(separator: " | "))"
    }

    public static func matches(uniqueID: String, udid: String) -> Bool {
        normalize(uniqueID) == normalize(udid)
    }

    private static func normalize(_ text: String) -> String {
        text.lowercased().filter { $0 != "-" }
    }

    /// A device's name as a person reads it: two names that look the same are the same.
    private static func shownName(_ name: String) -> String {
        name.replacing("\u{2019}", with: "'")
            .split(whereSeparator: \.isWhitespace).joined(separator: " ")
            .folding(options: [.caseInsensitive, .widthInsensitive], locale: nil)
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

/// Why a capture sends nothing any more.
enum CaptureStop: Sendable {
    /// macOS ended or interrupted it.
    case failed
    /// macOS does not offer the device's screen any more, as when the cable is pulled.
    case disconnected
}

/// A display that works only while someone has its frames.
protocol OnDemandDisplay: DeviceDisplay {
    /// Whether someone has them now.
    var isRunning: Bool { get }
    /// Set once nothing more will come by itself.
    var stop: CaptureStop? { get }
    /// Stops for good: every stream of frames ends, and so does one that is taken later, at once.
    func close()
}

/// Live frames from a device's screen over USB through AVFoundation. Every frame is a
/// `CVPixelBuffer` backed by an IOSurface, handed on without copying.
public final class ScreenCaptureDisplay: NSObject, OnDemandDisplay, DeviceAudioPreview, @unchecked Sendable {
    private let session = AVCaptureSession()
    private let output = AVCaptureVideoDataOutput()
    private var audioPreview: AVCaptureAudioPreviewOutput?
    private let sessionQueue = DispatchQueue(label: "dev.tether.physical.capture.session")
    private let frameQueue = DispatchQueue(label: "dev.tether.physical.capture.frames")
    private let broadcaster = Broadcaster<DisplayFrame>(delivery: .latestOnly, replaysLatest: true)

    public let sourceName: String

    public struct Statistics: Sendable, Hashable {
        public var frames: UInt64
        /// Frames the device sent that macOS gave up before they came here.
        public var dropped: UInt64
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
        var dropped: UInt64 = 0
        var droppedLogged: ContinuousClock.Instant?
        var arrivals: [ContinuousClock.Instant] = []
        var latencies: [Double] = []
        var colorPrimaries: String?
        var transferFunction: String?
        var subscribers = 0
        var running = false
        var closed = false
        var stop: CaptureStop?
    }

    private let state: Mutex<State>

    /// Opens the screen source whose identifier is the device's UDID. Throws `.unsupported` when
    /// there is none (the device is on Wi-Fi), and `.operationFailed` when camera access has not been
    /// granted.
    public convenience init(udid: String, fallbackInfo: DisplayInfo) throws {
        try self.init(uniqueID: ScreenCaptureSources.sources().first { ScreenCaptureSources.matches(uniqueID: $0.uniqueID, udid: udid) }?.uniqueID,
                      fallbackInfo: fallbackInfo)
    }

    /// Opens the source with this unique ID, which was found to be the device's.
    private init(uniqueID: String?, fallbackInfo: DisplayInfo) throws {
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
        guard let device = uniqueID.flatMap(ScreenCaptureSources.device(withUniqueID:)) else {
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

        // Nothing else tells: the last picture just stays. Observers of this kind end with the object.
        let center = NotificationCenter.default
        center.addObserver(self, selector: #selector(sessionFailed), name: AVCaptureSession.runtimeErrorNotification, object: session)
        center.addObserver(self, selector: #selector(sessionInterrupted), name: AVCaptureSession.wasInterruptedNotification, object: session)
        center.addObserver(self, selector: #selector(interruptionEnded), name: AVCaptureSession.interruptionEndedNotification, object: session)
        center.addObserver(self, selector: #selector(deviceDisconnected), name: AVCaptureDevice.wasDisconnectedNotification, object: device)
    }

    @objc private func sessionFailed(_ notification: Notification) {
        let error = notification.userInfo?[AVCaptureSessionErrorKey] as? NSError
        Self.logger.error("The USB mirror stopped: \(error?.domain ?? "no reason", privacy: .public) \(error?.code ?? 0, privacy: .public)")
        stopped(.failed)
    }

    @objc private func sessionInterrupted(_ notification: Notification) {
        Self.logger.notice("The USB mirror was interrupted")
        stopped(.failed)
    }

    @objc private func interruptionEnded(_ notification: Notification) {
        state.withLock { if $0.stop == .failed { $0.stop = nil } }
    }

    @objc private func deviceDisconnected(_ notification: Notification) {
        Self.logger.notice("The screen source of the USB mirror is gone")
        stopped(.disconnected)
    }

    private func stopped(_ stop: CaptureStop) {
        state.withLock { if $0.stop != .disconnected { $0.stop = stop } }
    }

    /// Opens the device's screen source for a session, or returns nil when the mirror has to
    /// fall back to screenshots: no camera access, or no source for this device.
    ///
    /// macOS lists a device's screen only to a process that has camera access, and only a
    /// moment after the process first asks for such sources. So access is asked for first, and
    /// the source is then looked for until `wait` has passed.
    ///
    /// - Parameters:
    ///   - asksForAccess: Whether to show the macOS camera prompt when the person has not
    ///     answered it yet. Without it, an unanswered prompt means screenshots.
    ///   - known: The real devices in the latest listing: the screens of the others must not be opened.
    static func open(
        udid: String, coreDeviceID: String?, name: String?, fallbackInfo: DisplayInfo, asksForAccess: Bool,
        wait: Duration = .seconds(10), known: @Sendable () -> [ScreenCaptureSources.KnownDevice]
    ) async -> ScreenCaptureDisplay? {
        ScreenCaptureSources.enable()
        if ScreenCaptureSources.authorization == .notDetermined, asksForAccess {
            _ = await ScreenCaptureSources.requestAccess()
        }
        guard ScreenCaptureSources.authorization == .authorized else {
            logger.info("No live mirror: camera access is \(ScreenCaptureSources.authorization.rawValue, privacy: .public)")
            return nil
        }
        let start = ContinuousClock.now
        let lastCount = Mutex(-1)
        do {
            let found = try await ScreenCaptureSources.find(udid: udid, coreDeviceID: coreDeviceID, name: name, wait: wait, sources: {
                let screens = ScreenCaptureSources.sources()
                if lastCount.withLock({ last in defer { last = screens.count }; return last != screens.count }) {
                    logger.info(
                        "Looking for the device's screen: \(screens.count, privacy: .public) screen source(s) listed (\(screens.map(\.modelID).joined(separator: ", "), privacy: .public)) after \(ContinuousClock.now - start, privacy: .public)"
                    )
                }
                return screens.map { ($0.uniqueID, $0.name) }
            }, known: known)
            let display = try ScreenCaptureDisplay(uniqueID: found.uniqueID, fallbackInfo: fallbackInfo)
            logger.info(
                "Live mirror opened after \(ContinuousClock.now - start, privacy: .public), matched by \(found.key.rawValue, privacy: .public) (\(ScreenCaptureSources.idShapes(udid: udid), privacy: .public))"
            )
            return display
        } catch let reason as ScreenCaptureSources.NoMatch {
            logger.info(
                "No live mirror after \(ContinuousClock.now - start, privacy: .public): \(reason.rawValue, privacy: .public) (\(ScreenCaptureSources.idShapes(udid: udid), privacy: .public))"
            )
            return nil
        } catch {
            logger.error("No live mirror: \(error.localizedDescription, privacy: .public)")
            return nil
        }
    }

    private static let logger = Logger(subsystem: Tether.identity.loggerSubsystem, category: "ScreenCapture")

    deinit {
        let session = self.session
        sessionQueue.async { session.stopRunning() }
        broadcaster.finish()
    }

    public var info: DisplayInfo { state.withLock { $0.info } }
    public var latestFrame: DisplayFrame? { broadcaster.latest }

    public func setAudioPreviewEnabled(_ enabled: Bool, preferred: Bool) {
        sessionQueue.async { [self] in
            if enabled, audioPreview == nil {
                let preview = AVCaptureAudioPreviewOutput()
                guard session.canAddOutput(preview) else {
                    Self.logger.info("Audio preview unavailable for the USB mirror")
                    return
                }
                session.addOutput(preview)
                preview.volume = 1
                audioPreview = preview
                if preview.connections.isEmpty {
                    Self.logger.info("The USB screen source has no audio connection")
                }
            } else if !enabled, let preview = audioPreview {
                preview.volume = 0
                session.removeOutput(preview)
                audioPreview = nil
            }
        }
    }

    public func frames() -> AsyncStream<DisplayFrame> { frames(keeping: 1) }

    /// Captures while someone has the stream. The frames come straight from the capture's own queue.
    public func frames(keeping count: Int) -> AsyncStream<DisplayFrame> {
        retain()
        return broadcaster.stream(keeping: count) { [weak self] in self?.release() }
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
                dropped: state.dropped,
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
            guard !state.running, !state.closed else { return false }
            state.running = true
            // What went wrong before can be over; a source that is gone stays gone.
            if state.stop == .failed { state.stop = nil }
            return true
        }
        if start {
            let session = self.session
            sessionQueue.async { session.startRunning() }
        }
    }

    var isRunning: Bool { state.withLock { $0.running } }
    var stop: CaptureStop? { state.withLock { $0.stop } }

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

    func close() {
        state.withLock { state in
            state.closed = true
            state.running = false
        }
        let session = self.session
        sessionQueue.async { session.stopRunning() }
        broadcaster.finish()
    }

    fileprivate func received(_ sampleBuffer: CMSampleBuffer) {
        guard
            let pixelBuffer = CMSampleBufferGetImageBuffer(sampleBuffer),
            let surfaceRef = CVPixelBufferGetIOSurface(pixelBuffer)?.takeUnretainedValue()
        else { return }
        let surface = unsafeBitCast(surfaceRef, to: IOSurface.self)
        let presentation = CMSampleBufferGetPresentationTimeStamp(sampleBuffer)
        let arrival = HostClock.now
        // On the host clock, unless the session follows another one: the figure is then out of
        // range and is left out below.
        let latency = presentation.isNumeric ? arrival - presentation.seconds : nil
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
            return DisplayFrame(
                surface: surface, sequence: state.sequence,
                sourceTime: presentation.isNumeric ? presentation.seconds : nil, arrivalTime: arrival, info: state.info
            )
        }
        broadcaster.send(frame)
    }

    /// Says in the log why the mirror has gaps, at most every ten seconds.
    fileprivate func dropped(_ sampleBuffer: CMSampleBuffer) {
        let reason = CMGetAttachment(sampleBuffer, key: kCMSampleBufferAttachmentKey_DroppedFrameReason, attachmentModeOut: nil) as? String
        let total = state.withLock { state -> UInt64? in
            state.dropped += 1
            let now = ContinuousClock.now
            if let logged = state.droppedLogged, now - logged < .seconds(10) { return nil }
            state.droppedLogged = now
            return state.dropped
        }
        guard let total else { return }
        Self.logger.notice("\(total, privacy: .public) frame(s) of the USB mirror dropped so far, the last one for \(reason ?? "no reason given", privacy: .public)")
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

    public func captureOutput(_ output: AVCaptureOutput, didDrop sampleBuffer: CMSampleBuffer, from connection: AVCaptureConnection) {
        dropped(sampleBuffer)
    }
}
