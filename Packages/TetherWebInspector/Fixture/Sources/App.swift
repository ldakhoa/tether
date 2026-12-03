import UIKit
import WebKit

@main
final class AppDelegate: UIResponder, UIApplicationDelegate {
    func application(
        _ application: UIApplication, configurationForConnecting session: UISceneSession,
        options: UIScene.ConnectionOptions
    ) -> UISceneConfiguration {
        UISceneConfiguration(name: "Default", sessionRole: session.role)
    }
}

final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions) {
        guard let scene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: scene)
        window.rootViewController = WebViewController()
        window.makeKeyAndVisible()
        self.window = window
    }
}

/// A native header above a web view showing the bundled `index.html` (or the page `-url` names). The web view's frame in
/// screen points is published to the page as `window.tetherWebViewFrame` ([x, y, width, height]),
/// so the live check can map element rectangles to the screen and compare with a screenshot.
final class WebViewController: UIViewController, WKNavigationDelegate {
    private let header = UILabel()
    private var webView: WKWebView!

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground

        header.text = "Native header"
        header.textAlignment = .center
        header.font = .preferredFont(forTextStyle: .headline)
        header.backgroundColor = .secondarySystemBackground
        header.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(header)

        webView = WKWebView(frame: .zero, configuration: WKWebViewConfiguration())
        webView.isInspectable = !ProcessInfo.processInfo.arguments.contains("-notInspectable")
        webView.scrollView.contentInsetAdjustmentBehavior = .never
        webView.navigationDelegate = self
        webView.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(webView)

        NSLayoutConstraint.activate([
            header.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            header.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            header.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            header.heightAnchor.constraint(equalToConstant: 60),
            webView.topAnchor.constraint(equalTo: header.bottomAnchor),
            webView.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            webView.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            webView.bottomAnchor.constraint(equalTo: view.safeAreaLayoutGuide.bottomAnchor),
        ])

        // `-url <address>` loads that page instead of the bundled one.
        let arguments = ProcessInfo.processInfo.arguments
        if let index = arguments.firstIndex(of: "-url"), index + 1 < arguments.count,
            let address = URL(string: arguments[index + 1])
        {
            webView.load(URLRequest(url: address))
        } else if let page = Bundle.main.url(forResource: "index", withExtension: "html") {
            webView.loadFileURL(page, allowingReadAccessTo: page.deletingLastPathComponent())
        }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        publishFrame()
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        publishFrame()
    }

    private func publishFrame() {
        guard let webView, webView.window != nil else { return }
        let frame = webView.convert(webView.bounds, to: nil)
        webView.evaluateJavaScript(
            "window.tetherWebViewFrame = [\(frame.minX), \(frame.minY), \(frame.width), \(frame.height)]")
    }
}
