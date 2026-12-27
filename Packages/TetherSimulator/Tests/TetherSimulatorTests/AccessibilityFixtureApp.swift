import Foundation
import TetherCore

@testable import TetherSimulator

/// A tiny iOS app with known accessibility problems, for checking the accessibility audit and
/// the VoiceOver navigator on a real simulator. One profile screen, laid out with fixed frames
/// so the problems do not depend on the device:
///
/// - an icon-only close button with no accessibility label (identifier `closeButton`);
/// - a "Help" button whose tappable area is 30×30 pt;
/// - a footnote in light grey on white, far below WCAG AA contrast;
/// - two buttons both labelled "Edit", one for the name and one for the email;
///
/// and, to show the audit stays quiet about them, a heading, two plain text rows and a full
/// width "Save" button that are fine.
enum AccessibilityFixtureApp {
    static let bundleID = "dev.tether.a11yfixture"
    static let name = "TetherA11yFixture"

    /// The texts and identifiers a test looks for.
    static let heading = "Profile"
    static let closeIdentifier = "closeButton"
    static let footnote = "Prices may change without notice."

    /// Builds the app with the iOS Simulator SDK and returns the `.app`.
    static func build(in directory: URL, identifier: String = bundleID, fixture: String = source) async throws -> URL {
        let app = directory.appending(path: "\(name).app", directoryHint: .isDirectory)
        try? FileManager.default.removeItem(at: app)
        try FileManager.default.createDirectory(at: app, withIntermediateDirectories: true)
        let sourceURL = directory.appending(path: "a11y-main.swift")
        try Data(fixture.utf8).write(to: sourceURL)
        let plist = infoPlist.replacingOccurrences(of: bundleID, with: identifier)
        try Data(plist.utf8).write(to: app.appending(path: "Info.plist"))
        let compile = try await Subprocess.run(
            URL(filePath: "/usr/bin/xcrun"),
            arguments: [
                "--sdk", "iphonesimulator", "swiftc", "-parse-as-library", "-module-name", name,
                "-target", "arm64-apple-ios26.0-simulator", "-Onone",
                sourceURL.path, "-o", app.appending(path: name).path,
            ],
            timeout: .seconds(300)
        )
        guard compile.succeeded else { throw DeviceError.operationFailed("Accessibility fixture build failed: \(compile.failureMessage)") }
        let sign = try await Subprocess.run(URL(filePath: "/usr/bin/codesign"), arguments: ["--force", "--sign", "-", app.path])
        guard sign.succeeded else { throw DeviceError.operationFailed("Accessibility fixture signing failed: \(sign.failureMessage)") }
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
            <key>UIUserInterfaceStyle</key><string>Light</string>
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
        import UIKit
        import SwiftUI

        struct BoundField: View {
            @State private var value = ""

            var body: some View {
                TextField("Type here", text: $value)
                    .textFieldStyle(.roundedBorder)
                    .autocorrectionDisabled()
                    .accessibilityIdentifier(value == "東京🙂" ? "bindingAccepted" : "boundField")
            }
        }

        @main
        final class AppDelegate: UIResponder, UIApplicationDelegate {}

        final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
            var window: UIWindow?
            func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options connectionOptions: UIScene.ConnectionOptions) {
                guard let scene = scene as? UIWindowScene else { return }
                let window = UIWindow(windowScene: scene)
                window.rootViewController = CommandLine.arguments.contains("--check-typing") ? CodeViewController() : ProfileViewController()
                window.makeKeyAndVisible()
                self.window = window
            }
        }

        final class TypingField: UITextField {
            override func paste(_ sender: Any?) { accessibilityIdentifier = "unexpectedPaste" }
        }

        final class TypingNotes: UITextView {
            override func paste(_ sender: Any?) { accessibilityIdentifier = "unexpectedPaste" }
        }

        final class CodeViewController: UIViewController, UITextFieldDelegate {
            private let field = TypingField(frame: CGRect(x: 30, y: 120, width: 260, height: 48))
            private let status = UILabel(frame: CGRect(x: 30, y: 80, width: 260, height: 32))
            private var rejectedZeros = 0

            override func viewDidAppear(_ animated: Bool) {
                super.viewDidAppear(animated)
                field.accessibilityIdentifier = "codeField"
                if CommandLine.arguments.contains("--open-keyboard") {
                    field.becomeFirstResponder()
                }
            }

            override func viewDidLoad() {
                super.viewDidLoad()
                view.backgroundColor = .white
                status.text = "Code"
                view.addSubview(status)
                field.autocorrectionType = .no
                field.borderStyle = .roundedRect
                field.delegate = self
                view.addSubview(field)
                let secure = UITextField(frame: CGRect(x: 30, y: 180, width: 260, height: 48))
                secure.isSecureTextEntry = true
                secure.borderStyle = .roundedRect
                secure.accessibilityIdentifier = "secureField"
                secure.addTarget(self, action: #selector(validateFixtureText), for: .editingChanged)
                view.addSubview(secure)
                let notes = TypingNotes(frame: CGRect(x: 30, y: 240, width: 260, height: 96))
                notes.accessibilityIdentifier = "notesField"
                notes.autocorrectionType = .no
                view.addSubview(notes)
                let hosted = UIHostingController(rootView: BoundField())
                addChild(hosted)
                hosted.view.frame = CGRect(x: 30, y: 342, width: 260, height: 48)
                view.addSubview(hosted.view)
                hosted.didMove(toParent: self)
            }

            @objc func validateFixtureText(_ sender: UITextField) {
                sender.accessibilityIdentifier = sender.text == "東京🙂" ? "secureAccepted" : "secureField"
            }

            func textField(_ textField: UITextField, shouldChangeCharactersIn range: NSRange, replacementString string: String) -> Bool {
                if string == "é!" {
                    textField.text = "handled"
                    return false
                }
                if string == "é0" {
                    let original = textField.text == "1234"
                    switch (status.accessibilityIdentifier, range.location, range.length) {
                    case ("rejectedZeros4", 0, 4) where original:
                        status.accessibilityIdentifier = "refusedReplacement"
                    case ("refusedReplacement", 4, 0) where original:
                        status.accessibilityIdentifier = "refusedInsertion"
                    default:
                        status.accessibilityIdentifier = "otherRefusal"
                    }
                }
                if !string.isEmpty && string.allSatisfy({ $0 == "0" }) {
                    rejectedZeros += string.count
                    status.accessibilityIdentifier = "rejectedZeros" + String(rejectedZeros)
                }
                return !string.contains("0")
            }
        }

        final class ProfileViewController: UIViewController {
            override func viewDidLoad() {
                super.viewDidLoad()
                view.backgroundColor = .white

                let heading = label("Profile", font: .boldSystemFont(ofSize: 28), frame: CGRect(x: 24, y: 120, width: 240, height: 34))
                heading.accessibilityTraits.insert(.header)

                // Problem: an icon-only button with no accessibility label. The cross is drawn
                // here rather than taken from SF Symbols, which UIKit can label on its own.
                let close = UIButton(type: .custom)
                close.setImage(Self.cross(), for: .normal)
                close.accessibilityIdentifier = "closeButton"
                close.frame = CGRect(x: 334, y: 64, width: 44, height: 44)
                view.addSubview(close)

                label("Name", font: .systemFont(ofSize: 17), frame: CGRect(x: 24, y: 200, width: 220, height: 44))
                label("Email", font: .systemFont(ofSize: 17), frame: CGRect(x: 24, y: 260, width: 220, height: 44))
                // Problem: two buttons that VoiceOver reads the same.
                for y in [200.0, 260.0] {
                    let edit = UIButton(type: .system)
                    edit.setTitle("Edit", for: .normal)
                    edit.titleLabel?.font = .systemFont(ofSize: 17)
                    edit.frame = CGRect(x: 298, y: y, width: 80, height: 44)
                    view.addSubview(edit)
                }

                // Problem: a 30×30 pt target with nothing larger around it.
                let help = UIButton(type: .system)
                help.setImage(UIImage(systemName: "questionmark.circle"), for: .normal)
                help.accessibilityLabel = "Help"
                help.frame = CGRect(x: 24, y: 340, width: 30, height: 30)
                view.addSubview(help)

                let save = UIButton(type: .system)
                save.setTitle("Save", for: .normal)
                save.titleLabel?.font = .boldSystemFont(ofSize: 17)
                save.setTitleColor(.white, for: .normal)
                save.backgroundColor = UIColor(red: 0, green: 0.35, blue: 0.8, alpha: 1)
                save.layer.cornerRadius = 12
                save.frame = CGRect(x: 24, y: 420, width: 354, height: 50)
                view.addSubview(save)

                // Problem: light grey on white, about 2:1.
                let footnote = label("Prices may change without notice.", font: .systemFont(ofSize: 15), frame: CGRect(x: 24, y: 500, width: 354, height: 22))
                footnote.textColor = UIColor(white: 0.73, alpha: 1)
            }

            private static func cross() -> UIImage {
                UIGraphicsImageRenderer(size: CGSize(width: 18, height: 18)).image { context in
                    let path = UIBezierPath()
                    path.move(to: CGPoint(x: 2, y: 2))
                    path.addLine(to: CGPoint(x: 16, y: 16))
                    path.move(to: CGPoint(x: 16, y: 2))
                    path.addLine(to: CGPoint(x: 2, y: 16))
                    path.lineWidth = 2.5
                    UIColor.darkGray.setStroke()
                    path.stroke()
                }
            }

            @discardableResult
            private func label(_ text: String, font: UIFont, frame: CGRect) -> UILabel {
                let label = UILabel(frame: frame)
                label.text = text
                label.font = font
                label.textColor = .black
                view.addSubview(label)
                return label
            }
        }
        """#
}
