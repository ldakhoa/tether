@preconcurrency import AVFoundation
import CoreImage
import Foundation

/// Check in: a camera preview that looks for the QR code on the confirmation (`LK-2048`).
///
/// It uses only what Tether's simulator camera feeds (`AVCaptureVideoDataOutput` frames and an
/// `AVCaptureVideoPreviewLayer`), and reads the code from the frames itself with Core Image,
/// because `AVCaptureMetadataOutput` never reports codes from that feed.
@MainActor
@Observable
final class CheckInScanner {
    enum State: Equatable, Sendable {
        /// Waiting for the camera permission.
        case asking
        /// The camera is running and no code has been read yet.
        case scanning
        /// The code on the confirmation was read.
        case checkedIn
        /// The camera permission was refused.
        case denied
        /// This device has no camera (a simulator that Tether did not launch with its camera).
        case noCamera
    }

    static let expectedCode = "LK-2048"

    private(set) var state = State.asking
    let camera = CameraSession()

    /// Asks for the camera when the screen opens, then starts it.
    func start() async {
        let granted: Bool
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized: granted = true
        case .notDetermined: granted = await AVCaptureDevice.requestAccess(for: .video)
        default: granted = false
        }
        AppLog.info("camera \(granted ? "granted" : "denied")")
        guard granted else {
            state = .denied
            return
        }
        let started = camera.start { [weak self] code in
            Task { @MainActor in self?.read(code) }
        }
        state = started ? .scanning : .noCamera
    }

    func stop() {
        camera.stop()
    }

    private func read(_ code: String) {
        guard state == .scanning, code == Self.expectedCode else { return }
        state = .checkedIn
        AppLog.info("check_in ok")
    }
}

/// The capture session and the QR reader, which work on their own queue.
final class CameraSession: NSObject, AVCaptureVideoDataOutputSampleBufferDelegate, @unchecked Sendable {
    let session = AVCaptureSession()
    private let queue = DispatchQueue(label: "com.example.LakesideDemo.camera")
    // Used only on `queue`.
    private var onCode: (@Sendable (String) -> Void)?
    private var frame = 0
    private lazy var detector = CIDetector(
        ofType: CIDetectorTypeQRCode, context: CIContext(options: [.useSoftwareRenderer: false]),
        options: [CIDetectorAccuracy: CIDetectorAccuracyHigh])

    /// Starts the back camera; false when the device has none.
    func start(onCode: @escaping @Sendable (String) -> Void) -> Bool {
        guard let device = AVCaptureDevice.default(.builtInWideAngleCamera, for: .video, position: .back)
            ?? AVCaptureDevice.default(for: .video)
        else { return false }
        queue.async { [self] in
            self.onCode = onCode
            if session.inputs.isEmpty {
                session.beginConfiguration()
                if let input = try? AVCaptureDeviceInput(device: device), session.canAddInput(input) {
                    session.addInput(input)
                }
                let output = AVCaptureVideoDataOutput()
                output.videoSettings = [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA]
                output.alwaysDiscardsLateVideoFrames = true
                output.setSampleBufferDelegate(self, queue: queue)
                if session.canAddOutput(output) {
                    session.addOutput(output)
                }
                session.commitConfiguration()
            }
            session.startRunning()
        }
        return true
    }

    func stop() {
        queue.async { [self] in
            onCode = nil
            session.stopRunning()
        }
    }

    func captureOutput(_ output: AVCaptureOutput, didOutput sampleBuffer: CMSampleBuffer, from connection: AVCaptureConnection) {
        // A few looks a second are plenty for a code held still in front of the camera.
        frame += 1
        guard frame % 6 == 0, let onCode, let pixels = CMSampleBufferGetImageBuffer(sampleBuffer) else { return }
        let features = detector?.features(in: CIImage(cvPixelBuffer: pixels)) ?? []
        for case let feature as CIQRCodeFeature in features {
            if let message = feature.messageString {
                onCode(message)
            }
        }
    }
}
