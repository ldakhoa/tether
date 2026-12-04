import CoreGraphics
import Foundation
import ImageIO
import TetherCore

@testable import TetherSimulator

/// A tiny iOS app the live tests build for the simulator at test time, into a temporary folder.
/// Each control exists to prove one feature: pinch scale for multi-touch, a button that moves
/// with rotation, a text field for typing, a notification prompt for system alerts, a crash
/// button, a web view, a file in Documents and a log line at launch.
enum FixtureApp {
    static let bundleID = "dev.tether.fixture"
    static let name = "TetherFixture"
    static let subsystem = "dev.tether.fixture"

    /// Builds the app with the iOS Simulator SDK and returns the `.app`.
    static func build(in directory: URL) async throws -> URL {
        let app = directory.appending(path: "\(name).app", directoryHint: .isDirectory)
        try? FileManager.default.removeItem(at: app)
        try FileManager.default.createDirectory(at: app, withIntermediateDirectories: true)
        let sourceURL = directory.appending(path: "main.swift")
        try Data(source.utf8).write(to: sourceURL)
        try Data(infoPlist.utf8).write(to: app.appending(path: "Info.plist"))
        try iconPNG(pixels: 120).write(to: app.appending(path: "\(iconName)@2x.png"))
        let compile = try await Subprocess.run(
            URL(filePath: "/usr/bin/xcrun"),
            arguments: [
                "--sdk", "iphonesimulator", "swiftc", "-parse-as-library", "-module-name", name,
                "-target", "arm64-apple-ios26.0-simulator", "-Onone",
                sourceURL.path, "-o", app.appending(path: name).path,
            ],
            timeout: .seconds(240)
        )
        guard compile.succeeded else { throw DeviceError.operationFailed("Fixture build failed: \(compile.failureMessage)") }
        let sign = try await Subprocess.run(URL(filePath: "/usr/bin/codesign"), arguments: ["--force", "--sign", "-", app.path])
        guard sign.succeeded else { throw DeviceError.operationFailed("Fixture signing failed: \(sign.failureMessage)") }
        return app
    }

    /// A loose icon file named in Info.plist (CFBundleIconFiles), the older of the two ways an
    /// app ships its icon; system apps use an asset catalogue instead.
    static let iconName = "FixtureIcon60x60"

    /// A solid orange square with a white bar, drawn with Core Graphics.
    static func iconPNG(pixels: Int) throws -> Data {
        guard let context = CGContext(
            data: nil, width: pixels, height: pixels, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { throw DeviceError.operationFailed("Could not draw the fixture icon.") }
        context.setFillColor(CGColor(red: 1, green: 0.5, blue: 0, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: pixels, height: pixels))
        context.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 1))
        context.fill(CGRect(x: pixels / 4, y: pixels * 2 / 5, width: pixels / 2, height: pixels / 5))
        let data = NSMutableData()
        guard let image = context.makeImage(),
            let destination = CGImageDestinationCreateWithData(data, "public.png" as CFString, 1, nil)
        else { throw DeviceError.operationFailed("Could not encode the fixture icon.") }
        CGImageDestinationAddImage(destination, image, nil)
        guard CGImageDestinationFinalize(destination) else { throw DeviceError.operationFailed("Could not encode the fixture icon.") }
        return data as Data
    }

    static let infoPlist = """
        <?xml version="1.0" encoding="UTF-8"?>
        <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
        <plist version="1.0">
        <dict>
            <key>CFBundleIdentifier</key><string>\(bundleID)</string>
            <key>CFBundleExecutable</key><string>\(name)</string>
            <key>CFBundleName</key><string>\(name)</string>
            <key>CFBundleDisplayName</key><string>Tether Fixture</string>
            <key>CFBundlePackageType</key><string>APPL</string>
            <key>CFBundleShortVersionString</key><string>1.0</string>
            <key>CFBundleVersion</key><string>1</string>
            <key>CFBundleSupportedPlatforms</key><array><string>iPhoneSimulator</string></array>
            <key>MinimumOSVersion</key><string>26.0</string>
            <key>UIDeviceFamily</key><array><integer>1</integer><integer>2</integer></array>
            <key>UILaunchScreen</key><dict/>
            <key>NSLocationWhenInUseUsageDescription</key><string>Shows the simulated location for Tether's tests.</string>
            <key>CFBundleIcons</key>
            <dict>
                <key>CFBundlePrimaryIcon</key>
                <dict><key>CFBundleIconFiles</key><array><string>\(iconName)</string></array></dict>
            </dict>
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
            <key>UISupportedInterfaceOrientations</key>
            <array>
                <string>UIInterfaceOrientationPortrait</string>
                <string>UIInterfaceOrientationLandscapeLeft</string>
                <string>UIInterfaceOrientationLandscapeRight</string>
            </array>
        </dict>
        </plist>
        """

    static let source = #"""
        import UIKit
        import WebKit
        import UserNotifications
        import CoreLocation
        import os

        let log = Logger(subsystem: "dev.tether.fixture", category: "fixture")

        @main
        final class AppDelegate: UIResponder, UIApplicationDelegate {
            func application(_ application: UIApplication, didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
                let documents = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
                try? Data("fixture data\n".utf8).write(to: documents.appendingPathComponent("fixture.txt"))
                UserDefaults.standard.set("fixture", forKey: "TetherFixtureKey")
                log.notice("fixture launched \(ProcessInfo.processInfo.arguments.dropFirst().joined(separator: " "), privacy: .public)")
                return true
            }
        }

        final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
            var window: UIWindow?
            func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options connectionOptions: UIScene.ConnectionOptions) {
                guard let scene = scene as? UIWindowScene else { return }
                let window = ShakeWindow(windowScene: scene)
                window.rootViewController = UINavigationController(rootViewController: RootController())
                window.makeKeyAndVisible()
                self.window = window
            }
        }

        /// Motion events go to the key window when nothing else claims them.
        final class ShakeWindow: UIWindow {
            static var shakes = 0
            override func motionEnded(_ motion: UIEvent.EventSubtype, with event: UIEvent?) {
                guard motion == .motionShake else { return super.motionEnded(motion, with: event) }
                ShakeWindow.shakes += 1
                log.notice("fixture shaken")
                NotificationCenter.default.post(name: .init("FixtureShake"), object: nil)
            }
        }

        final class RootController: UIViewController, UITextFieldDelegate, CLLocationManagerDelegate {
            let field = UITextField()
            let locationLabel = UILabel()
            let locationManager = CLLocationManager()
            let scaleLabel = UILabel()
            let tapLabel = UILabel()
            let settingsLabel = UILabel()
            let shakeLabel = UILabel()
            let pinchArea = UIView()
            var taps = 0
            var maxTouches = 0

            override func viewDidLoad() {
                super.viewDidLoad()
                title = "Fixture"
                view.backgroundColor = .systemBackground

                field.borderStyle = .roundedRect
                field.placeholder = "Type here"
                field.accessibilityIdentifier = "field"
                field.autocorrectionType = .no
                field.autocapitalizationType = .none
                field.spellCheckingType = .no
                field.smartQuotesType = .no
                field.smartDashesType = .no
                field.smartInsertDeleteType = .no
                field.inlinePredictionType = .no

                scaleLabel.accessibilityIdentifier = "pinch-scale"
                scaleLabel.text = "scale 1.00 touches 0"
                tapLabel.accessibilityIdentifier = "tap-count"
                tapLabel.text = "taps 0"
                shakeLabel.accessibilityIdentifier = "shake-count"
                shakeLabel.text = "shakes 0"
                settingsLabel.accessibilityIdentifier = "settings"
                settingsLabel.numberOfLines = 0
                settingsLabel.font = .preferredFont(forTextStyle: .footnote)
                settingsLabel.adjustsFontForContentSizeCategory = true

                let tapButton = UIButton(configuration: .filled())
                tapButton.configuration?.title = "Tap Target"
                tapButton.accessibilityIdentifier = "tap-target"
                tapButton.addAction(UIAction { [unowned self] _ in
                    self.taps += 1
                    self.tapLabel.text = "taps \(self.taps)"
                }, for: .primaryActionTriggered)

                let askButton = UIButton(configuration: .bordered())
                askButton.configuration?.title = "Ask Notifications"
                askButton.accessibilityIdentifier = "ask-notifications"
                askButton.addAction(UIAction { _ in
                    UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { granted, _ in
                        log.notice("notification permission \(granted ? "granted" : "denied", privacy: .public)")
                    }
                }, for: .primaryActionTriggered)

                let webButton = UIButton(configuration: .bordered())
                webButton.configuration?.title = "Open Web"
                webButton.accessibilityIdentifier = "open-web"
                webButton.addAction(UIAction { [unowned self] _ in
                    self.navigationController?.pushViewController(WebController(), animated: true)
                }, for: .primaryActionTriggered)

                let crashButton = UIButton(configuration: .bordered())
                crashButton.configuration?.title = "Crash"
                crashButton.accessibilityIdentifier = "crash"
                crashButton.addAction(UIAction { _ in
                    log.fault("fixture crashing on purpose")
                    let values: [Int] = []
                    _ = values[values.count + 1]
                }, for: .primaryActionTriggered)

                pinchArea.backgroundColor = .systemTeal.withAlphaComponent(0.3)
                pinchArea.isMultipleTouchEnabled = true
                pinchArea.isAccessibilityElement = true
                pinchArea.accessibilityLabel = "Pinch Area"
                pinchArea.accessibilityIdentifier = "pinch-area"
                pinchArea.addGestureRecognizer(UIPinchGestureRecognizer(target: self, action: #selector(pinched(_:))))
                pinchArea.heightAnchor.constraint(equalToConstant: 220).isActive = true

                let buttons = UIStackView(arrangedSubviews: [tapButton, askButton, webButton, crashButton])
                buttons.axis = .horizontal
                buttons.spacing = 8
                buttons.distribution = .fillProportionally

                let stack = UIStackView(arrangedSubviews: [field, buttons, tapLabel, shakeLabel, scaleLabel, pinchArea, settingsLabel, locationLabel])
                stack.axis = .vertical
                stack.spacing = 12
                stack.translatesAutoresizingMaskIntoConstraints = false
                view.addSubview(stack)
                NSLayoutConstraint.activate([
                    stack.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor, constant: 16),
                    stack.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor, constant: -16),
                    stack.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 8),
                ])

                NotificationCenter.default.addObserver(forName: .init("FixtureShake"), object: nil, queue: .main) { [weak self] _ in
                    self?.shakeLabel.text = "shakes \(ShakeWindow.shakes)"
                }
                for name in [UIAccessibility.reduceMotionStatusDidChangeNotification, UIAccessibility.darkerSystemColorsStatusDidChangeNotification, UIContentSizeCategory.didChangeNotification,
                             UIAccessibility.reduceTransparencyStatusDidChangeNotification, UIAccessibility.buttonShapesEnabledStatusDidChangeNotification,
                             UIAccessibility.voiceOverStatusDidChangeNotification, UIAccessibility.grayscaleStatusDidChangeNotification] {
                    NotificationCenter.default.addObserver(self, selector: #selector(updateSettings), name: name, object: nil)
                }
                updateSettings()
                // Slow animations arrive as a Darwin notification with no UIAccessibility
                // counterpart, so the label is refreshed on a timer to show UIKit's drag coefficient.
                Timer.scheduledTimer(withTimeInterval: 0.5, repeats: true) { [weak self] _ in self?.updateSettings() }

                // The live tests grant location access with `simctl privacy`, so no prompt shows.
                locationLabel.accessibilityIdentifier = "location"
                locationLabel.text = "location none"
                locationManager.delegate = self
                if locationManager.authorizationStatus == .authorizedWhenInUse || locationManager.authorizationStatus == .authorizedAlways {
                    locationManager.startUpdatingLocation()
                }
            }

            func locationManager(_ manager: CLLocationManager, didUpdateLocations locations: [CLLocation]) {
                guard let location = locations.last else { return }
                locationLabel.text = String(format: "location %.4f,%.4f", location.coordinate.latitude, location.coordinate.longitude)
            }

            func locationManager(_ manager: CLLocationManager, didFailWithError error: Error) {
                locationLabel.text = "location error"
            }

            override func traitCollectionDidChange(_ previous: UITraitCollection?) {
                super.traitCollectionDidChange(previous)
                updateSettings()
            }

            @objc func updateSettings() {
                let traits = traitCollection
                let style = traits.userInterfaceStyle == .dark ? "dark" : "light"
                let contrast = traits.accessibilityContrast == .high ? "high" : "normal"
                let motion = UIAccessibility.isReduceMotionEnabled ? "reduced" : "full"
                let transparency = UIAccessibility.isReduceTransparencyEnabled ? "reduced" : "full"
                let borders = UIAccessibility.buttonShapesEnabled ? "on" : "off"
                let voiceOver = UIAccessibility.isVoiceOverRunning ? "on" : "off"
                let grayscale = UIAccessibility.isGrayscaleEnabled ? "on" : "off"
                // UIKit's own animation speed factor: 1 normally, 10 while Slow Animations is on.
                typealias DragFunction = @convention(c) () -> Float
                var drag = 1.0
                if let symbol = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "UIAnimationDragCoefficient") {
                    drag = Double(unsafeBitCast(symbol, to: DragFunction.self)())
                }
                settingsLabel.text = "style=\(style) contrast=\(contrast) motion=\(motion) size=\(traits.preferredContentSizeCategory.rawValue) transparency=\(transparency) borders=\(borders) voiceover=\(voiceOver) grayscale=\(grayscale) drag=\(Int(drag))"
            }

            @objc func pinched(_ recognizer: UIPinchGestureRecognizer) {
                maxTouches = max(maxTouches, recognizer.numberOfTouches)
                scaleLabel.text = String(format: "scale %.2f touches %d", recognizer.scale, maxTouches)
                if recognizer.state == .ended { log.notice("pinch ended scale \(recognizer.scale, privacy: .public)") }
            }
        }

        final class WebController: UIViewController {
            override func viewDidLoad() {
                super.viewDidLoad()
                title = "Web"
                let web = WKWebView(frame: view.bounds)
                web.autoresizingMask = [.flexibleWidth, .flexibleHeight]
                view.addSubview(web)
                web.loadHTMLString("""
                    <html><head><meta name="viewport" content="width=device-width"></head>
                    <body style="font: -apple-system-body; padding: 24px">
                    <h1>Web Heading</h1><p>Paragraph from the web view.</p>
                    <button style="font-size: 24px" onclick="this.textContent='Clicked'">Web Button</button>
                    </body></html>
                    """, baseURL: nil)
            }
        }
        """#
}
