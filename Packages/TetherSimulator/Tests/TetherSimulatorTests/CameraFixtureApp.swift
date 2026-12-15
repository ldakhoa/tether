import Foundation
import TetherCore

@testable import TetherSimulator

/// A tiny iOS app for the simulator camera tests. It opens a camera with video data, photo and
/// movie outputs and a preview layer filling the screen. It writes `Documents/camera-<token>.json`
/// a few times a second.
///
/// A test asks for a photo by creating `Documents/capture-<n>.request`; the app deletes the
/// request and writes `photo-<n>.jpg` and `photo-<n>.json`.
///
/// `--token <string>` names the report, `--front` opens the front camera and `--media` adds
/// the microphone to this session and the opposite camera in another session.
enum CameraFixtureApp {
    static let bundleID = "dev.tether.camerafixture"
    static let name = "TetherCameraFixture"

    /// What the app reports.
    struct State: Decodable, Equatable {
        var token: String
        /// Whether `AVCaptureDevice.default(.builtInWideAngleCamera, for: .video, position: .back)` found one.
        var cameraFound: Bool
        /// How many cameras a discovery session for wide-angle cameras in any position found.
        var discovered: Int
        /// `AVCaptureDevice.authorizationStatus(for: .video).rawValue`.
        var authorization: Int
        var running: Bool
        var frameCount: Int
        var width: Int
        var height: Int
        /// The average colour of the middle of the newest frame, 0 to 255.
        var red: Double
        var green: Double
        var blue: Double
        var leftRed: Int?
        var rightRed: Int?
        var previewMirrored: Bool?
        var otherBlue: Double?
        var otherCount: Int?
        var microphoneSample: Int?
        var microphoneRate: Double?
        var microphoneChannels: Int?
        var microphoneCount: Int?
        var recording: Bool?
        var movieName: String?
        var recordedDuration: Double?
        var recordedFileSize: Int64?
        /// What went wrong setting up the session, if anything.
        var problem: String?
    }

    /// What the app reports about a photo it took.
    struct Photo: Decodable, Equatable {
        var width: Int
        var height: Int
        var red: Double
        var green: Double
        var blue: Double
        var bytes: Int
    }

    struct Movie: Decodable, Equatable {
        var started: Bool
        var connections: Int
        var error: String?
    }

    static func stateFileName(token: String) -> String { "camera-\(token).json" }

    /// Builds the app with the iOS Simulator SDK and returns the `.app`.
    static func build(in directory: URL) async throws -> URL {
        let app = directory.appending(path: "\(name).app", directoryHint: .isDirectory)
        try? FileManager.default.removeItem(at: app)
        try FileManager.default.createDirectory(at: app, withIntermediateDirectories: true)
        let sourceURL = directory.appending(path: "camera-main.swift")
        try Data(source.utf8).write(to: sourceURL)
        try Data(infoPlist.utf8).write(to: app.appending(path: "Info.plist"))
        let compile = try await Subprocess.run(
            URL(filePath: "/usr/bin/xcrun"),
            arguments: [
                "--sdk", "iphonesimulator", "swiftc", "-parse-as-library", "-module-name", name,
                "-j", "8", "-swift-version", "6", "-warnings-as-errors",
                "-target", "arm64-apple-ios26.0-simulator", "-Onone",
                sourceURL.path, "-o", app.appending(path: name).path,
            ],
            timeout: .seconds(300)
        )
        guard compile.succeeded else { throw DeviceError.operationFailed("Camera fixture build failed: \(compile.failureMessage)") }
        let sign = try await Subprocess.run(URL(filePath: "/usr/bin/codesign"), arguments: ["--force", "--sign", "-", app.path])
        guard sign.succeeded else { throw DeviceError.operationFailed("Camera fixture signing failed: \(sign.failureMessage)") }
        return app
    }

    static let infoPlist = """
        <?xml version="1.0" encoding="UTF-8"?>
        <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
        <plist version="1.0">
        <dict>
            <key>CFBundleIdentifier</key><string>\(bundleID)</string>
            <key>CFBundleExecutable</key><string>\(name)</string>
            <key>CFBundleName</key><string>\(name)</string>
            <key>CFBundlePackageType</key><string>APPL</string>
            <key>CFBundleShortVersionString</key><string>1.0</string>
            <key>CFBundleVersion</key><string>1</string>
            <key>CFBundleSupportedPlatforms</key><array><string>iPhoneSimulator</string></array>
            <key>MinimumOSVersion</key><string>26.0</string>
            <key>UIDeviceFamily</key><array><integer>1</integer></array>
            <key>UILaunchScreen</key><dict/>
            <key>NSMicrophoneUsageDescription</key><string>Checks the simulated microphone.</string>
            <key>NSCameraUsageDescription</key><string>Shows the camera for Tether's tests.</string>
            <key>UIApplicationSceneManifest</key>
            <dict>
                <key>UIApplicationSupportsMultipleScenes</key><false/>
                <key>UISceneConfigurations</key>
                <dict>
                    <key>UIWindowSceneSessionRoleApplication</key>
                    <array><dict>
                        <key>UISceneConfigurationName</key><string>Default</string>
                        <key>UISceneDelegateClassName</key><string>\(name).SceneDelegate</string>
                    </dict></array>
                </dict>
            </dict>
        </dict>
        </plist>
        """

    static let source = #"""
        import AVFoundation
        import ImageIO
        import UIKit

        @main
        final class AppDelegate: UIResponder, UIApplicationDelegate {}

        /// Averages the middle 64 × 64 pixels of a BGRA image.
        func averageColor(base: UnsafeRawPointer, width: Int, height: Int, bytesPerRow: Int) -> (Double, Double, Double) {
            let side = min(64, width, height)
            let left = (width - side) / 2, top = (height - side) / 2
            var red = 0.0, green = 0.0, blue = 0.0
            for row in top..<(top + side) {
                let line = base.advanced(by: row * bytesPerRow).assumingMemoryBound(to: UInt8.self)
                for column in left..<(left + side) {
                    blue += Double(line[column * 4]); green += Double(line[column * 4 + 1]); red += Double(line[column * 4 + 2])
                }
            }
            let count = Double(side * side)
            return (red / count, green / count, blue / count)
        }

        final class Camera: NSObject, AVCaptureVideoDataOutputSampleBufferDelegate, AVCapturePhotoCaptureDelegate,
            AVCaptureAudioDataOutputSampleBufferDelegate, AVCaptureFileOutputRecordingDelegate, @unchecked Sendable {
            let token: String
            let documents = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
            let session = AVCaptureSession()
            let videoOutput = AVCaptureVideoDataOutput()
            let otherSession = AVCaptureSession()
            let otherVideo = AVCaptureVideoDataOutput()
            let audio = AVCaptureAudioDataOutput()
            let photoOutput = AVCapturePhotoOutput()
            let movieOutput = AVCaptureMovieFileOutput()
            let queue = DispatchQueue(label: "frames")
            let lock = NSLock()
            var state: [String: Any] = [:]
            var pendingPhotos: [Int64: Int] = [:]
            var startedMovies: Set<URL> = []
            // Set and read on the main thread.
            weak var preview: AVCaptureVideoPreviewLayer?

            init(token: String, front: Bool) {
                self.token = token
                super.init()
                let camera = AVCaptureDevice.default(.builtInWideAngleCamera, for: .video, position: front ? .front : .back)
                let discovery = AVCaptureDevice.DiscoverySession(deviceTypes: [.builtInWideAngleCamera], mediaType: .video, position: .unspecified)
                state = [
                    "token": token, "cameraFound": camera != nil, "discovered": discovery.devices.count,
                    "authorization": AVCaptureDevice.authorizationStatus(for: .video).rawValue,
                    "running": false, "frameCount": 0, "width": 0, "height": 0, "red": 0.0, "green": 0.0, "blue": 0.0,
                ]
                if let camera {
                    do {
                        let input = try AVCaptureDeviceInput(device: camera)
                        session.beginConfiguration()
                        session.sessionPreset = .high
                        if ProcessInfo.processInfo.arguments.contains("--media") {
                            try addMedia(front: front)
                        }
                        if session.canAddInput(input) { session.addInput(input) } else { state["problem"] = "canAddInput said no" }
                        videoOutput.videoSettings = [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA]
                        videoOutput.setSampleBufferDelegate(self, queue: queue)
                        if session.canAddOutput(videoOutput) { session.addOutput(videoOutput) } else { state["problem"] = "canAddOutput(video) said no" }
                        if session.canAddOutput(photoOutput) { session.addOutput(photoOutput) } else { state["problem"] = "canAddOutput(photo) said no" }
                        if session.canAddOutput(movieOutput) { session.addOutput(movieOutput) } else { state["problem"] = "canAddOutput(movie) said no" }
                        videoOutput.connection(with: .video)?.videoRotationAngle = 90
                        session.commitConfiguration()
                    } catch {
                        state["problem"] = "input: \(error.localizedDescription)"
                    }
                }
                Timer.scheduledTimer(withTimeInterval: 0.3, repeats: true) { [weak self] _ in self?.tick() }
            }

            func addMedia(front: Bool) throws {
                guard let mic = AVCaptureDevice.default(for: .audio),
                      let other = AVCaptureDevice.default(.builtInWideAngleCamera, for: .video, position: front ? .back : .front)
                else { state["problem"] = "missing microphone or camera"; return }
                let sound = try AVCaptureDeviceInput(device: mic)
                let lens = try AVCaptureDeviceInput(device: other)
                guard session.canAddInput(sound), session.canAddOutput(audio),
                      otherSession.canAddInput(lens), otherSession.canAddOutput(otherVideo)
                else { state["problem"] = "rejected microphone or camera"; return }
                session.addInput(sound)
                audio.setSampleBufferDelegate(self, queue: queue)
                session.addOutput(audio)
                if audio.connection(with: .audio) == nil || audio.connection(with: .video) != nil {
                    state["problem"] = "missing audio connection"
                }
                otherSession.addInput(lens)
                otherVideo.videoSettings = [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA]
                otherVideo.setSampleBufferDelegate(self, queue: queue)
                otherSession.addOutput(otherVideo)
            }

            func start() {
                DispatchQueue.global(qos: .userInitiated).async {
                    self.session.startRunning()
                    if !self.otherSession.inputs.isEmpty { self.otherSession.startRunning() }
                    self.update { $0["running"] = self.session.isRunning }
                }
            }

            func update(_ change: (inout [String: Any]) -> Void) {
                lock.lock(); change(&state); lock.unlock()
            }

            func captureOutput(_ output: AVCaptureOutput, didOutput sampleBuffer: CMSampleBuffer, from connection: AVCaptureConnection) {
                if output === audio {
                    var sample: Int16 = 0
                    guard let format = CMSampleBufferGetFormatDescription(sampleBuffer),
                          let stream = CMAudioFormatDescriptionGetStreamBasicDescription(format)?.pointee,
                          let data = CMSampleBufferGetDataBuffer(sampleBuffer),
                          CMBlockBufferCopyDataBytes(data, atOffset: 0, dataLength: 2, destination: &sample) == noErr else { return }
                    update {
                        $0["microphoneSample"] = Int(sample)
                        $0["microphoneRate"] = stream.mSampleRate
                        $0["microphoneChannels"] = Int(stream.mChannelsPerFrame)
                        $0["microphoneCount"] = ($0["microphoneCount"] as? Int ?? 0) + 1
                    }
                    return
                }
                guard let pixels = CMSampleBufferGetImageBuffer(sampleBuffer) else { return }
                CVPixelBufferLockBaseAddress(pixels, .readOnly)
                defer { CVPixelBufferUnlockBaseAddress(pixels, .readOnly) }
                let width = CVPixelBufferGetWidth(pixels), height = CVPixelBufferGetHeight(pixels)
                guard let base = CVPixelBufferGetBaseAddress(pixels) else { return }
                let color = averageColor(base: base, width: width, height: height, bytesPerRow: CVPixelBufferGetBytesPerRow(pixels))
                if output === otherVideo {
                    update {
                        $0["otherBlue"] = color.2
                        $0["otherCount"] = ($0["otherCount"] as? Int ?? 0) + 1
                    }
                    return
                }
                let middle = base.advanced(by: (height / 2) * CVPixelBufferGetBytesPerRow(pixels)).assumingMemoryBound(to: UInt8.self)
                update {
                    $0["frameCount"] = ($0["frameCount"] as? Int ?? 0) + 1
                    $0["width"] = width; $0["height"] = height
                    $0["red"] = color.0; $0["green"] = color.1; $0["blue"] = color.2
                    $0["leftRed"] = Int(middle[width / 4 * 4 + 2])
                    $0["rightRed"] = Int(middle[width * 3 / 4 * 4 + 2])
                }
            }

            /// Writes the state and handles requests from the test.
            func tick() {
                lock.lock(); var snapshot = state; lock.unlock()
                if let frames = preview?.sublayers?.first(where: { $0.name == "Tether camera frames" && $0.contents != nil }) {
                    snapshot["previewMirrored"] = frames.affineTransform().a < 0
                }
                if snapshot["cameraFound"] as? Bool == true {
                    snapshot["recording"] = movieOutput.isRecording
                    snapshot["movieName"] = movieOutput.outputFileURL?.lastPathComponent
                    let duration = movieOutput.recordedDuration.seconds
                    if duration.isFinite { snapshot["recordedDuration"] = duration }
                    snapshot["recordedFileSize"] = movieOutput.recordedFileSize
                }
                if let data = try? JSONSerialization.data(withJSONObject: snapshot) {
                    try? data.write(to: documents.appendingPathComponent("camera-\(token).json"), options: .atomic)
                }
                let names = (try? FileManager.default.contentsOfDirectory(atPath: documents.path)) ?? []
                for ext in ["mov", "mp4"] where names.contains("record-\(ext).request") {
                    try? FileManager.default.removeItem(at: documents.appendingPathComponent("record-\(ext).request"))
                    movieOutput.stopRecording()
                    movieOutput.startRecording(to: documents.appendingPathComponent("movie.\(ext)"), recordingDelegate: self)
                    movieOutput.startRecording(to: documents.appendingPathComponent("duplicate.\(ext)"), recordingDelegate: self)
                }
                if names.contains("stop-movie.request") {
                    try? FileManager.default.removeItem(at: documents.appendingPathComponent("stop-movie.request"))
                    movieOutput.stopRecording()
                }
                if names.contains("stop-session.request") {
                    try? FileManager.default.removeItem(at: documents.appendingPathComponent("stop-session.request"))
                    queue.async {
                        self.session.stopRunning()
                        self.update { $0["running"] = self.session.isRunning }
                    }
                }
                for name in names where name.hasPrefix("capture-") && name.hasSuffix(".request") {
                    try? FileManager.default.removeItem(at: documents.appendingPathComponent(name))
                    guard let number = Int(name.dropFirst("capture-".count).dropLast(".request".count)) else { continue }
                    let settings = AVCapturePhotoSettings(format: [AVVideoCodecKey: AVVideoCodecType.jpeg])
                    lock.lock(); pendingPhotos[settings.uniqueID] = number; lock.unlock()
                    photoOutput.capturePhoto(with: settings, delegate: self)
                }
            }

            func fileOutput(_ output: AVCaptureFileOutput, didStartRecordingTo fileURL: URL, from connections: [AVCaptureConnection]) {
                lock.withLock { _ = startedMovies.insert(fileURL) }
            }

            func fileOutput(_ output: AVCaptureFileOutput, didFinishRecordingTo fileURL: URL, from connections: [AVCaptureConnection], error: Error?) {
                let started = lock.withLock { startedMovies.remove(fileURL) != nil }
                var report: [String: Any] = ["started": started, "connections": connections.count]
                report["error"] = error?.localizedDescription
                if let data = try? JSONSerialization.data(withJSONObject: report) {
                    try? data.write(to: fileURL.appendingPathExtension("json"), options: .atomic)
                }
            }

            func photoOutput(_ output: AVCapturePhotoOutput, didFinishProcessingPhoto photo: AVCapturePhoto, error: Error?) {
                lock.lock(); let number = pendingPhotos[photo.resolvedSettings.uniqueID] ?? 0; lock.unlock()
                var report: [String: Any] = ["width": 0, "height": 0, "red": 0.0, "green": 0.0, "blue": 0.0, "bytes": 0]
                if let data = photo.fileDataRepresentation() {
                    try? data.write(to: documents.appendingPathComponent("photo-\(number).jpg"))
                    report["bytes"] = data.count
                    if let source = CGImageSourceCreateWithData(data as CFData, nil), let image = CGImageSourceCreateImageAtIndex(source, 0, nil) {
                        let width = image.width, height = image.height
                        var bytes = [UInt8](repeating: 0, count: width * height * 4)
                        let context = CGContext(data: &bytes, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGBitmapInfo.byteOrder32Little.rawValue | CGImageAlphaInfo.noneSkipFirst.rawValue)
                        context?.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
                        let color = bytes.withUnsafeBytes { averageColor(base: $0.baseAddress!, width: width, height: height, bytesPerRow: width * 4) }
                        report["width"] = width; report["height"] = height
                        report["red"] = color.0; report["green"] = color.1; report["blue"] = color.2
                    }
                }
                if let data = try? JSONSerialization.data(withJSONObject: report) {
                    try? data.write(to: documents.appendingPathComponent("photo-\(number).json"), options: .atomic)
                }
            }
        }

        final class CameraViewController: UIViewController {
            let camera: Camera
            let preview: AVCaptureVideoPreviewLayer

            init(camera: Camera) {
                self.camera = camera
                self.preview = AVCaptureVideoPreviewLayer(session: camera.session)
                super.init(nibName: nil, bundle: nil)
                camera.preview = preview
            }

            required init?(coder: NSCoder) { fatalError() }

            override func viewDidLoad() {
                super.viewDidLoad()
                view.backgroundColor = .darkGray
                preview.videoGravity = .resizeAspectFill
                view.layer.addSublayer(preview)
                camera.start()
            }

            override func viewDidLayoutSubviews() {
                super.viewDidLayoutSubviews()
                preview.frame = view.bounds
            }
        }

        final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
            var window: UIWindow?
            func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options connectionOptions: UIScene.ConnectionOptions) {
                guard let scene = scene as? UIWindowScene else { return }
                let arguments = ProcessInfo.processInfo.arguments
                let token = arguments.firstIndex(of: "--token").flatMap { $0 + 1 < arguments.count ? arguments[$0 + 1] : nil } ?? "none"
                let window = UIWindow(windowScene: scene)
                window.rootViewController = CameraViewController(camera: Camera(token: token, front: arguments.contains("--front")))
                window.makeKeyAndVisible()
                self.window = window
            }
        }
        """#
}
