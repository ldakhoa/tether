import Foundation
import TetherCore

@testable import TetherSimulator

/// A tiny iOS app for the simulator camera tests. It opens the back camera the way a camera
/// screen does (a capture session with a video data output, a photo output and a preview layer
/// filling the screen) and reports what it receives in `Documents/camera-<token>.json`, rewritten
/// a few times a second.
///
/// A test asks for a photo by creating `Documents/capture-<n>.request`; the app deletes the
/// request and writes `photo-<n>.jpg` and `photo-<n>.json`.
///
/// Launch arguments: `--token <string>`, put in the file name so a test can tell launches apart.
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

        final class Camera: NSObject, AVCaptureVideoDataOutputSampleBufferDelegate, AVCapturePhotoCaptureDelegate {
            let token: String
            let documents = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
            let session = AVCaptureSession()
            let videoOutput = AVCaptureVideoDataOutput()
            let photoOutput = AVCapturePhotoOutput()
            let queue = DispatchQueue(label: "frames")
            let lock = NSLock()
            var state: [String: Any] = [:]
            var pendingPhotos: [Int64: Int] = [:]

            init(token: String) {
                self.token = token
                super.init()
                let camera = AVCaptureDevice.default(.builtInWideAngleCamera, for: .video, position: .back)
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
                        if session.canAddInput(input) { session.addInput(input) } else { state["problem"] = "canAddInput said no" }
                        videoOutput.videoSettings = [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA]
                        videoOutput.setSampleBufferDelegate(self, queue: queue)
                        if session.canAddOutput(videoOutput) { session.addOutput(videoOutput) } else { state["problem"] = "canAddOutput(video) said no" }
                        if session.canAddOutput(photoOutput) { session.addOutput(photoOutput) } else { state["problem"] = "canAddOutput(photo) said no" }
                        videoOutput.connection(with: .video)?.videoRotationAngle = 90
                        session.commitConfiguration()
                    } catch {
                        state["problem"] = "input: \(error.localizedDescription)"
                    }
                }
                Timer.scheduledTimer(withTimeInterval: 0.3, repeats: true) { [weak self] _ in self?.tick() }
            }

            func start() {
                DispatchQueue.global(qos: .userInitiated).async {
                    self.session.startRunning()
                    self.update { $0["running"] = self.session.isRunning }
                }
            }

            func update(_ change: (inout [String: Any]) -> Void) {
                lock.lock(); change(&state); lock.unlock()
            }

            func captureOutput(_ output: AVCaptureOutput, didOutput sampleBuffer: CMSampleBuffer, from connection: AVCaptureConnection) {
                guard let pixels = CMSampleBufferGetImageBuffer(sampleBuffer) else { return }
                CVPixelBufferLockBaseAddress(pixels, .readOnly)
                defer { CVPixelBufferUnlockBaseAddress(pixels, .readOnly) }
                let width = CVPixelBufferGetWidth(pixels), height = CVPixelBufferGetHeight(pixels)
                guard let base = CVPixelBufferGetBaseAddress(pixels) else { return }
                let color = averageColor(base: base, width: width, height: height, bytesPerRow: CVPixelBufferGetBytesPerRow(pixels))
                update {
                    $0["frameCount"] = ($0["frameCount"] as? Int ?? 0) + 1
                    $0["width"] = width; $0["height"] = height
                    $0["red"] = color.0; $0["green"] = color.1; $0["blue"] = color.2
                }
            }

            /// Writes the state and takes the photos a test asked for.
            func tick() {
                lock.lock(); let snapshot = state; lock.unlock()
                if let data = try? JSONSerialization.data(withJSONObject: snapshot) {
                    try? data.write(to: documents.appendingPathComponent("camera-\(token).json"), options: .atomic)
                }
                let names = (try? FileManager.default.contentsOfDirectory(atPath: documents.path)) ?? []
                for name in names where name.hasPrefix("capture-") && name.hasSuffix(".request") {
                    try? FileManager.default.removeItem(at: documents.appendingPathComponent(name))
                    guard let number = Int(name.dropFirst("capture-".count).dropLast(".request".count)) else { continue }
                    let settings = AVCapturePhotoSettings(format: [AVVideoCodecKey: AVVideoCodecType.jpeg])
                    lock.lock(); pendingPhotos[settings.uniqueID] = number; lock.unlock()
                    photoOutput.capturePhoto(with: settings, delegate: self)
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
                window.rootViewController = CameraViewController(camera: Camera(token: token))
                window.makeKeyAndVisible()
                self.window = window
            }
        }
        """#
}
