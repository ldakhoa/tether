import Foundation
import TetherCore

@testable import TetherSimulator

/// A tiny iOS app for the app actions tests. At launch it writes `Documents/state-<token>.json`
/// with what it sees: the preferred language, the current locale and time zone, and, when the
/// build embedded a certificate (`embeddedCertificate.der`), whether the system trusts it.
///
/// Launch arguments: `--token <string>`, put in the file name so a test can tell a fresh launch
/// from an older one, `--keychain-set <string>` to save a keychain item before reporting, and
/// `--defaults-set <string>` / `--group-defaults-set <string>` to store a string under the key
/// `tether.probe` in the app's own UserDefaults and in its app group's.
///
/// Every half second the app also writes `Documents/defaults-live.json` with what it reads from
/// both right then, to see whether a change made from outside reaches a running app.
enum AppActionsFixtureApp {
    static let bundleID = "dev.tether.actionsfixture"
    static let name = "TetherActionsFixture"
    static let certificateFileName = "embeddedCertificate.der"
    /// The app group the fixture belongs to.
    static let appGroup = "group.dev.tether.actionsfixture"
    static let probeKey = "tether.probe"
    static let liveDefaultsFileName = "defaults-live.json"

    /// What the app saw at launch.
    struct State: Decodable {
        var token: String
        var preferredLanguage: String
        var locale: String
        var timeZone: String
        /// Nil when no certificate is embedded.
        var certificateTrusted: Bool?
        var certificateError: String?
        /// The keychain item the app keeps, nil when there is none.
        var keychainValue: String?
        /// The `OSStatus` of the last keychain call, to say why an item is missing.
        var keychainStatus: Int?
        /// What the app reads under `probeKey` from its own UserDefaults and from its app group's.
        var standardProbe: String?
        var groupProbe: String?
    }

    static func stateFileName(token: String) -> String { "state-\(token).json" }

    /// Builds the app with the iOS Simulator SDK and returns the `.app`. `certificate` is a DER
    /// certificate to embed and check.
    static func build(in directory: URL, certificate: URL? = nil) async throws -> URL {
        let app = directory.appending(path: "\(name).app", directoryHint: .isDirectory)
        try? FileManager.default.removeItem(at: app)
        try FileManager.default.createDirectory(at: app, withIntermediateDirectories: true)
        let sourceURL = directory.appending(path: "actions-main.swift")
        try Data(source.utf8).write(to: sourceURL)
        try Data(infoPlist.utf8).write(to: app.appending(path: "Info.plist"))
        // The simulator gives an app the keychain only when the binary carries a keychain access
        // group; it reads it from this section, not from the signature.
        let entitlementsURL = directory.appending(path: "actions.entitlements")
        try Data(entitlements.utf8).write(to: entitlementsURL)
        if let certificate {
            try FileManager.default.copyItem(at: certificate, to: app.appending(path: certificateFileName))
        }
        let compile = try await Subprocess.run(
            URL(filePath: "/usr/bin/xcrun"),
            arguments: [
                "--sdk", "iphonesimulator", "swiftc", "-parse-as-library", "-module-name", name,
                "-target", "arm64-apple-ios26.0-simulator", "-Onone",
                sourceURL.path, "-o", app.appending(path: name).path,
                "-Xlinker", "-sectcreate", "-Xlinker", "__TEXT", "-Xlinker", "__entitlements", "-Xlinker", entitlementsURL.path,
            ],
            timeout: .seconds(300)
        )
        guard compile.succeeded else { throw DeviceError.operationFailed("App actions fixture build failed: \(compile.failureMessage)") }
        let sign = try await Subprocess.run(URL(filePath: "/usr/bin/codesign"), arguments: ["--force", "--sign", "-", app.path])
        guard sign.succeeded else { throw DeviceError.operationFailed("App actions fixture signing failed: \(sign.failureMessage)") }
        return app
    }

    static let entitlements = """
        <?xml version="1.0" encoding="UTF-8"?>
        <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
        <plist version="1.0">
        <dict>
            <key>keychain-access-groups</key><array><string>\(bundleID)</string></array>
            <key>com.apple.security.application-groups</key><array><string>\(appGroup)</string></array>
        </dict>
        </plist>
        """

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
            <key>NSLocationWhenInUseUsageDescription</key><string>Lets Tether's tests change this permission.</string>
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
        import Security

        @main
        final class AppDelegate: UIResponder, UIApplicationDelegate {
            func application(_ application: UIApplication, didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
                let arguments = ProcessInfo.processInfo.arguments
                let token = arguments.firstIndex(of: "--token").flatMap { $0 + 1 < arguments.count ? arguments[$0 + 1] : nil } ?? "none"
                var state: [String: Any] = [
                    "token": token,
                    "preferredLanguage": Locale.preferredLanguages.first ?? "",
                    "locale": Locale.current.identifier,
                    "timeZone": TimeZone.current.identifier,
                ]
                if let url = Bundle.main.url(forResource: "embeddedCertificate", withExtension: "der"),
                    let data = try? Data(contentsOf: url),
                    let certificate = SecCertificateCreateWithData(nil, data as CFData)
                {
                    var trust: SecTrust?
                    SecTrustCreateWithCertificates(certificate, SecPolicyCreateBasicX509(), &trust)
                    var error: CFError?
                    if let trust {
                        state["certificateTrusted"] = SecTrustEvaluateWithError(trust, &error)
                        if let error { state["certificateError"] = (error as Error).localizedDescription }
                    }
                }
                let account = "tether-actions-fixture"
                let query: [String: Any] = [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: "dev.tether.actionsfixture", kSecAttrAccount as String: account]
                if let index = arguments.firstIndex(of: "--keychain-set"), index + 1 < arguments.count {
                    SecItemDelete(query as CFDictionary)
                    var item = query
                    item[kSecValueData as String] = Data(arguments[index + 1].utf8)
                    state["keychainStatus"] = Int(SecItemAdd(item as CFDictionary, nil))
                }
                var read = query
                read[kSecReturnData as String] = true
                var found: CFTypeRef?
                let status = SecItemCopyMatching(read as CFDictionary, &found)
                if status == errSecSuccess, let data = found as? Data {
                    state["keychainValue"] = String(decoding: data, as: UTF8.self)
                } else if state["keychainStatus"] == nil {
                    state["keychainStatus"] = Int(status)
                }
                let probeKey = "tether.probe"
                let group = UserDefaults(suiteName: "group.dev.tether.actionsfixture")
                if let index = arguments.firstIndex(of: "--defaults-set"), index + 1 < arguments.count {
                    UserDefaults.standard.set(arguments[index + 1], forKey: probeKey)
                }
                if let index = arguments.firstIndex(of: "--group-defaults-set"), index + 1 < arguments.count {
                    group?.set(arguments[index + 1], forKey: probeKey)
                }
                state["standardProbe"] = UserDefaults.standard.string(forKey: probeKey)
                state["groupProbe"] = group?.string(forKey: probeKey)
                let documents = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
                Timer.scheduledTimer(withTimeInterval: 0.5, repeats: true) { _ in
                    let live: [String: Any] = [
                        "standardProbe": UserDefaults.standard.string(forKey: probeKey) ?? NSNull(),
                        "groupProbe": group?.string(forKey: probeKey) ?? NSNull(),
                        "at": Date().timeIntervalSince1970,
                    ]
                    if let data = try? JSONSerialization.data(withJSONObject: live) {
                        try? data.write(to: documents.appendingPathComponent("defaults-live.json"), options: .atomic)
                    }
                }
                if let data = try? JSONSerialization.data(withJSONObject: state) {
                    try? data.write(to: documents.appendingPathComponent("state-\(token).json"), options: .atomic)
                }
                return true
            }
        }

        final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
            var window: UIWindow?
            func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options connectionOptions: UIScene.ConnectionOptions) {
                guard let scene = scene as? UIWindowScene else { return }
                let window = UIWindow(windowScene: scene)
                window.rootViewController = UIViewController()
                window.rootViewController?.view.backgroundColor = .systemBackground
                window.makeKeyAndVisible()
                self.window = window
            }
        }
        """#
}
