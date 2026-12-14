import Foundation
import TetherCore

@testable import TetherSimulator

/// A tiny iOS app for the network routing tests. At launch it requests `http://example.com/…`
/// and `https://example.org/…` from the shared, a default and an ephemeral session, once with a
/// completion handler and once with async/await, plus `http://localhost:<port>/local` from a
/// server on the Mac, then writes what each request got to `Documents/results-<token>.json`.
/// Each launch gets its own token, put in every URL, so the HTTP cache cannot hide a request.
///
/// Launch arguments: `--token <string> --local-port <number>` and, to keep the app running and
/// asking again, `--repeat <seconds>`: a new round of the same requests that many seconds after
/// the previous one finished, from the same sessions and so the same process, each round
/// overwriting the results file with a higher `round`.
enum NetworkFixtureApp {
    static let bundleID = "dev.tether.nettest"
    static let name = "TetherNetFixture"

    /// What the app wrote after a round: whether a default configuration came with an explicit proxy, the
    /// round's number (1 for the first), and one entry per request, "200 ok" for a response or
    /// "error <code>" for a failure.
    struct Results: Decodable {
        var proxied: Bool
        var round: Int
        var results: [String: String]
    }

    static func resultsFileName(token: String) -> String { "results-\(token).json" }

    /// Builds the app with the iOS Simulator SDK and returns the `.app`.
    static func build(in directory: URL) async throws -> URL {
        let app = directory.appending(path: "\(name).app", directoryHint: .isDirectory)
        try? FileManager.default.removeItem(at: app)
        try FileManager.default.createDirectory(at: app, withIntermediateDirectories: true)
        let sourceURL = directory.appending(path: "main.swift")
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
        guard compile.succeeded else { throw DeviceError.operationFailed("Network fixture build failed: \(compile.failureMessage)") }
        let sign = try await Subprocess.run(URL(filePath: "/usr/bin/codesign"), arguments: ["--force", "--sign", "-", app.path])
        guard sign.succeeded else { throw DeviceError.operationFailed("Network fixture signing failed: \(sign.failureMessage)") }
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
            <key>NSAppTransportSecurity</key><dict><key>NSAllowsArbitraryLoads</key><true/></dict>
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
        import WebKit

        @main
        final class AppDelegate: UIResponder, UIApplicationDelegate {
            func application(_ application: UIApplication, didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
                let arguments = ProcessInfo.processInfo.arguments
                func value(after flag: String) -> String? {
                    arguments.firstIndex(of: flag).flatMap { $0 + 1 < arguments.count ? arguments[$0 + 1] : nil }
                }
                let token = value(after: "--token") ?? "none"
                let localPort = value(after: "--local-port") ?? "1"
                let repeatSeconds = value(after: "--repeat").flatMap { Double($0) }
                Task { await run(token: token, localPort: localPort, repeatSeconds: repeatSeconds) }
                return true
            }

            func run(token: String, localPort: String, repeatSeconds: Double?) async {
                let proxied = URLSessionConfiguration.default.connectionProxyDictionary?.isEmpty == false
                let sessions: [(String, URLSession)] = [
                    ("shared", .shared),
                    ("default", URLSession(configuration: .default)),
                    ("ephemeral", URLSession(configuration: .ephemeral)),
                ]
                var round = 0
                while true {
                    round += 1
                    let tag = "\(token)-\(round)"
                    var jobs: [(String, URLSession, String, Bool)] = []
                    for (name, session) in sessions {
                        jobs.append(("\(name)-http", session, "http://example.com/\(name)?t=\(tag)", false))
                        jobs.append(("\(name)-https", session, "https://example.org/\(name)?t=\(tag)", false))
                    }
                    jobs.append(("shared-http-callback", .shared, "http://example.com/callback?t=\(tag)", true))
                    jobs.append(("shared-https-callback", .shared, "https://example.org/callback?t=\(tag)", true))
                    jobs.append(("local", .shared, "http://localhost:\(localPort)/local?t=\(tag)", false))

                    var results: [String: String] = [:]
                    await withTaskGroup(of: (String, String).self) { group in
                        for (label, session, url, callback) in jobs {
                            group.addTask { (label, await fetch(session, url, callback: callback)) }
                        }
                        for await (label, outcome) in group { results[label] = outcome }
                    }

                    let documents = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
                    let body: [String: Any] = ["proxied": proxied, "round": round, "results": results]
                    if let data = try? JSONSerialization.data(withJSONObject: body) {
                        try? data.write(to: documents.appendingPathComponent("results-\(token).json"), options: .atomic)
                    }
                    guard let repeatSeconds else { return }
                    try? await Task.sleep(nanoseconds: UInt64(repeatSeconds * 1_000_000_000))
                }
            }
        }

        final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
            var window: UIWindow?
            func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options connectionOptions: UIScene.ConnectionOptions) {
                guard let scene = scene as? UIWindowScene else { return }
                let window = UIWindow(windowScene: scene)
                let controller = UIViewController()
                let webView = WKWebView()
                controller.view = webView
                window.rootViewController = controller
                window.makeKeyAndVisible()
                self.window = window
                let arguments = ProcessInfo.processInfo.arguments
                if let index = arguments.firstIndex(of: "--token"), index + 1 < arguments.count {
                    let url = URL(string: "http://example.com/webview?t=\(arguments[index + 1])")!
                    webView.load(URLRequest(url: url))
                }
            }
        }

        func fetch(_ session: URLSession, _ urlString: String, callback: Bool) async -> String {
            var request = URLRequest(url: URL(string: urlString)!)
            request.timeoutInterval = 15
            request.cachePolicy = .reloadIgnoringLocalCacheData
            func describe(_ data: Data?, _ response: URLResponse?, _ error: Error?) -> String {
                if let error { return "error \((error as NSError).code)" }
                let status = (response as? HTTPURLResponse)?.statusCode ?? 0
                return "\(status) \(String(decoding: (data ?? Data()).prefix(32), as: UTF8.self))"
            }
            if callback {
                return await withCheckedContinuation { continuation in
                    session.dataTask(with: request) { data, response, error in
                        continuation.resume(returning: describe(data, response, error))
                    }.resume()
                }
            }
            do {
                let (data, response) = try await session.data(for: request)
                return describe(data, response, nil)
            } catch {
                return describe(nil, nil, error)
            }
        }
        """#
}
