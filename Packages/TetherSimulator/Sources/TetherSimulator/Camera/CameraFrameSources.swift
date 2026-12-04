@preconcurrency import AVFoundation
import CoreImage
import Foundation
import Synchronization
import TetherCore

/// Something that produces pictures for a camera feed: an image, a video or a Mac camera.
///
/// `prepare` checks the source can be used (the file opens, the camera exists and Tether may
/// use it) and throws a sentence when it cannot, before the feed gives up its current source.
/// `start` then delivers frames until `stop`; a problem after that goes to `failed`.
protocol CameraFrameProducer: AnyObject, Sendable {
    func prepare() async throws
    func start(deliver: @escaping @Sendable (CameraFrame) -> Void, failed: @escaping @Sendable (String) -> Void)
    func stop()
}

/// The most frames a second a source hands on; a 60-frame video or camera gives every other one.
let cameraFeedFrameRate = 30.0

// MARK: Image

/// A still image, delivered once; the feed keeps showing it.
final class ImageFrameProducer: CameraFrameProducer {
    let url: URL
    private let image = Mutex<CameraFrame?>(nil)

    init(url: URL) {
        self.url = url
    }

    func prepare() async throws {
        let url = self.url
        let loaded = try await runBlocking { () -> CameraFrame in
            // Turned upright from the file's orientation, as a photo of it would look.
            guard let image = CIImage(contentsOf: url, options: [.applyOrientationProperty: true]), !image.extent.isInfinite, !image.extent.isEmpty else {
                throw DeviceError.operationFailed("\(url.lastPathComponent) isn’t an image Tether can read.")
            }
            return CameraFrame(image: image)
        }
        image.withLock { $0 = loaded }
    }

    func start(deliver: @escaping @Sendable (CameraFrame) -> Void, failed: @escaping @Sendable (String) -> Void) {
        if let frame = image.withLock({ $0 }) { deliver(frame) }
    }

    func stop() {}
}

// MARK: Video

/// A video file played in a loop at its own pace, without sound.
final class VideoFrameProducer: CameraFrameProducer, @unchecked Sendable {
    let url: URL
    // Set by `prepare`, read by the playing queue after `start`.
    private var asset: AVURLAsset?
    private var track: AVAssetTrack?
    private var orientation: CGImagePropertyOrientation = .up
    private let stopped = StopFlag()
    private let queue = DispatchQueue(label: "dev.tether.camera.video", qos: .userInitiated)

    init(url: URL) {
        self.url = url
    }

    func prepare() async throws {
        let asset = AVURLAsset(url: url)
        let tracks: [AVAssetTrack]
        do {
            tracks = try await asset.loadTracks(withMediaType: .video)
        } catch {
            throw DeviceError.operationFailed("\(url.lastPathComponent) isn’t a video Tether can play: \(error.localizedDescription)")
        }
        guard let track = tracks.first else {
            throw DeviceError.operationFailed("\(url.lastPathComponent) has no picture, only sound.")
        }
        let transform = try await track.load(.preferredTransform)
        self.asset = asset
        self.track = track
        orientation = Self.orientation(of: transform)
    }

    /// How a track's preferred transform turns its frames, as an image orientation. A phone
    /// held upright records landscape frames turned a quarter.
    static func orientation(of transform: CGAffineTransform) -> CGImagePropertyOrientation {
        let degrees = (atan2(transform.b, transform.a) * 180 / .pi).rounded()
        switch Int(degrees) {
        case 90: return .right
        case -90, 270: return .left
        case 180, -180: return .down
        default: return .up
        }
    }

    func start(deliver: @escaping @Sendable (CameraFrame) -> Void, failed: @escaping @Sendable (String) -> Void) {
        guard let asset, let track else { return }
        let orientation = self.orientation
        let name = url.lastPathComponent
        nonisolated(unsafe) let unsafeTrack = track
        queue.async { [stopped] in
            Self.play(asset: asset, track: unsafeTrack, orientation: orientation, name: name, stopped: stopped, deliver: deliver, failed: failed)
        }
    }

    func stop() {
        stopped.set()
    }

    /// Reads the video from the start again and again, waiting between frames so they arrive at
    /// the video's own pace, until stopped.
    private static func play(
        asset: AVURLAsset, track: AVAssetTrack, orientation: CGImagePropertyOrientation, name: String,
        stopped: StopFlag, deliver: @escaping @Sendable (CameraFrame) -> Void, failed: @escaping @Sendable (String) -> Void
    ) {
        let minimumGap = 1 / cameraFeedFrameRate
        while !stopped.isSet {
            let reader: AVAssetReader
            do {
                reader = try AVAssetReader(asset: asset)
            } catch {
                failed("\(name) can’t be read: \(error.localizedDescription)")
                return
            }
            let output = AVAssetReaderTrackOutput(track: track, outputSettings: [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA])
            output.alwaysCopiesSampleData = false
            reader.add(output)
            guard reader.startReading() else {
                failed("\(name) can’t be read: \(reader.error?.localizedDescription ?? "unknown error")")
                return
            }
            let start = Date()
            var first: Double?
            var lastDelivered = -Double.infinity
            var delivered = 0
            while !stopped.isSet, let sample = output.copyNextSampleBuffer() {
                guard let pixels = CMSampleBufferGetImageBuffer(sample) else { continue }
                let time = CMSampleBufferGetPresentationTimeStamp(sample).seconds
                let offset = time - (first ?? time)
                if first == nil { first = time }
                if offset - lastDelivered < minimumGap * 0.9 { continue }
                let wait = offset - Date().timeIntervalSince(start)
                if wait > 0 { Thread.sleep(forTimeInterval: wait) }
                lastDelivered = offset
                delivered += 1
                deliver(CameraFrame(image: CIImage(cvPixelBuffer: pixels).oriented(orientation)))
            }
            reader.cancelReading()
            if reader.status == .failed {
                failed("\(name) stopped playing: \(reader.error?.localizedDescription ?? "unknown error")")
                return
            }
            if delivered == 0 {
                failed("\(name) has no frames to show.")
                return
            }
        }
    }
}

/// A flag one thread sets and another polls, to end a loop.
final class StopFlag: Sendable {
    private let value = Mutex(false)
    var isSet: Bool { value.withLock { $0 } }
    func set() { value.withLock { $0 = true } }
}

// MARK: Mac camera

/// One of this Mac's cameras. Asks for camera access the first time, and only then.
final class MacCameraFrameProducer: NSObject, CameraFrameProducer, AVCaptureVideoDataOutputSampleBufferDelegate, @unchecked Sendable {
    let cameraID: String?
    private let session = AVCaptureSession()
    private let queue = DispatchQueue(label: "dev.tether.camera.mac", qos: .userInitiated)
    private struct Delivery {
        var deliver: (@Sendable (CameraFrame) -> Void)?
        var failed: (@Sendable (String) -> Void)?
        var last: Double = -.infinity
        var observers: [any NSObjectProtocol] = []
    }
    private let delivery = Mutex(Delivery())
    private var cameraName = "The camera"

    init(cameraID: String?) {
        self.cameraID = cameraID
    }

    /// The device types listed: built-in, Continuity Camera and connected cameras. A connected
    /// iPhone's screen, which macOS also offers as a capture device, is not a camera.
    static let deviceTypes: [AVCaptureDevice.DeviceType] = [.builtInWideAngleCamera, .continuityCamera, .external]

    static func cameras() -> [MacCamera] {
        AVCaptureDevice.DiscoverySession(deviceTypes: deviceTypes, mediaType: .video, position: .unspecified)
            .devices.map { MacCamera(id: $0.uniqueID, name: $0.localizedName) }
    }

    func prepare() async throws {
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized:
            break
        case .notDetermined:
            guard await AVCaptureDevice.requestAccess(for: .video) else { throw Self.notAllowed }
        default:
            throw Self.notAllowed
        }
        let devices = AVCaptureDevice.DiscoverySession(deviceTypes: Self.deviceTypes, mediaType: .video, position: .unspecified).devices
        let device: AVCaptureDevice
        if let cameraID {
            guard let match = devices.first(where: { $0.uniqueID == cameraID }) else {
                throw DeviceError.operationFailed("That camera isn’t connected to this Mac any more. Choose another one.")
            }
            device = match
        } else {
            guard let first = devices.first else {
                throw DeviceError.operationFailed("This Mac has no camera. Connect one, or use an image or a video.")
            }
            device = first
        }
        cameraName = device.localizedName
        let input: AVCaptureDeviceInput
        do {
            input = try AVCaptureDeviceInput(device: device)
        } catch {
            throw DeviceError.operationFailed("\(device.localizedName) can’t be used: \(error.localizedDescription)")
        }
        let output = AVCaptureVideoDataOutput()
        output.videoSettings = [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA]
        output.alwaysDiscardsLateVideoFrames = true
        output.setSampleBufferDelegate(self, queue: queue)
        session.beginConfiguration()
        session.sessionPreset = .high
        guard session.canAddInput(input), session.canAddOutput(output) else {
            session.commitConfiguration()
            throw DeviceError.operationFailed("\(device.localizedName) is in use by another app.")
        }
        session.addInput(input)
        session.addOutput(output)
        session.commitConfiguration()
    }

    private static let notAllowed = DeviceError.operationFailed(
        "Tether isn’t allowed to use this Mac’s camera. Allow it in System Settings › Privacy & Security › Camera.")

    func start(deliver: @escaping @Sendable (CameraFrame) -> Void, failed: @escaping @Sendable (String) -> Void) {
        let name = cameraName
        let center = NotificationCenter.default
        let observers = [
            center.addObserver(forName: AVCaptureSession.runtimeErrorNotification, object: session, queue: nil) { note in
                let error = note.userInfo?[AVCaptureSessionErrorKey] as? NSError
                failed("\(name) stopped: \(error?.localizedDescription ?? "unknown error")")
            },
            center.addObserver(forName: AVCaptureDevice.wasDisconnectedNotification, object: nil, queue: nil) { note in
                guard (note.object as? AVCaptureDevice)?.localizedName == name else { return }
                failed("\(name) was disconnected.")
            },
        ]
        delivery.withLock {
            $0.deliver = deliver
            $0.failed = failed
            $0.observers = observers
        }
        let session = self.session
        nonisolated(unsafe) let unsafeSession = session
        queue.async { unsafeSession.startRunning() }
    }

    func stop() {
        let observers = delivery.withLock { state -> [any NSObjectProtocol] in
            state.deliver = nil
            state.failed = nil
            defer { state.observers = [] }
            return state.observers
        }
        observers.forEach(NotificationCenter.default.removeObserver)
        nonisolated(unsafe) let unsafeSession = session
        queue.async { unsafeSession.stopRunning() }
    }

    func captureOutput(_ output: AVCaptureOutput, didOutput sampleBuffer: CMSampleBuffer, from connection: AVCaptureConnection) {
        let now = CMSampleBufferGetPresentationTimeStamp(sampleBuffer).seconds
        let deliver = delivery.withLock { state -> (@Sendable (CameraFrame) -> Void)? in
            guard now - state.last >= 1 / cameraFeedFrameRate * 0.9 else { return nil }
            state.last = now
            return state.deliver
        }
        guard let deliver, let pixels = CMSampleBufferGetImageBuffer(sampleBuffer) else { return }
        deliver(CameraFrame(image: CIImage(cvPixelBuffer: pixels)))
    }
}
