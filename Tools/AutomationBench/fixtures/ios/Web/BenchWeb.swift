import UIKit
import WebKit

/// The benchmark fixture with web content among native controls: native buttons and a status line
/// above a WKWebView with its own buttons, a checkbox, a text field and duplicate "Edit" buttons,
/// and a native button that covers the whole screen, native controls included, with a second web
/// page. The page reports what happens to the same event log as the native code. See
/// `Tools/AutomationBench/README.md` for the contract every fixture shares.
@main
final class AppDelegate: UIResponder, UIApplicationDelegate {
    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        BenchLog.launch()
        return true
    }
}

final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?
    func scene(
        _ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions
    ) {
        guard let windowScene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: windowScene)
        window.rootViewController = HomeController()
        window.makeKeyAndVisible()
        self.window = window
    }
}

/// Receives `{event, control, ...}` messages from the pages and writes them to the event log.
final class PageMessages: NSObject, WKScriptMessageHandler {
    var onClose: (() -> Void)?
    func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard let body = message.body as? [String: Any], let event = body["event"] as? String else { return }
        let control = body["control"] as? String ?? ""
        switch event {
        case "tap": BenchLog.tap(control)
        case "state": BenchLog.state(control, body.filter { $0.key != "event" && $0.key != "control" })
        case "close": onClose?()
        default: break
        }
    }
}

let page = """
<meta name="viewport" content="width=device-width,initial-scale=1">
<style>
  body { font: 18px -apple-system; margin: 14px; }
  button, input[type=text] { font-size: 18px; margin: 4px 0; }
  .row { display: flex; gap: 12px; align-items: center; }
</style>
<h2>Web section</h2>
<p id="web_status">Web ready</p>
<div class="row">
  <button id="web_btn_now" onclick="tap('web_btn_now', function(n){ show('web_btn_now', 'Web now ' + n) })">Web apply now</button>
  <button id="web_btn_later" onclick="tap('web_btn_later', function(n){ setTimeout(function(){ show('web_btn_later', 'Web later ' + n) }, 450) })">Web apply later</button>
</div>
<p><label><input type="checkbox" id="web_flag" onchange="tap('web_flag', function(){ show('web_flag', 'Web flag ' + (document.getElementById('web_flag').checked ? 'on' : 'off'), {value: document.getElementById('web_flag').checked}) })"> Web notifications</label></p>
<p><input type="text" id="web_field" placeholder="Web note" oninput="post({event: 'state', control: 'web_field', text: this.value})"></p>
<div class="row"><span>Web item A</span><button id="web_dup_0" onclick="tap('web_dup_0', function(){ show('web_dup_0', 'Web edited 0') })">Edit</button></div>
<div class="row"><span>Web item B</span><button id="web_dup_1" onclick="tap('web_dup_1', function(){ show('web_dup_1', 'Web edited 1') })">Edit</button></div>
<script>
  var counts = {};
  function post(m) { window.webkit.messageHandlers.bench.postMessage(m); }
  function tap(control, then) { counts[control] = (counts[control] || 0) + 1; post({event: 'tap', control: control, n: counts[control]}); then(counts[control]); }
  function show(control, text, extra) {
    document.getElementById('web_status').innerText = text;
    var m = {event: 'state', control: control, status: text};
    for (var k in (extra || {})) m[k] = extra[k];
    post(m);
  }
</script>
"""

let exportPage = """
<meta name="viewport" content="width=device-width,initial-scale=1">
<style>
  body { font: 21px -apple-system; margin: 24px; }
  p, button { display: block; width: 100%; height: 52px; margin: 0; font-size: 20px; }
  @media (max-height: 450px) {
    body { margin-block: 12px; }
    h1 { margin: 0 0 8px; font-size: 30px; }
    p { height: 26px; font-size: 18px; }
    button { height: 44px; }
  }
</style>
<h1>Export options</h1>
<p>Document title</p><p>Include footnotes</p><p>Use portrait layout</p><p>Include page numbers</p>
<p>Page order</p><p>Use color</p><p>Paper size</p>
<p id="ready">Awaiting confirmation</p>
<button id="web_confirm" onclick="confirmExport(this)">Confirm export</button>
<button id="web_close" onclick="window.webkit.messageHandlers.bench.postMessage({event: 'close'})">Close export</button>
<script>
  var n = 0;
  function confirmExport(b) {
    n += 1;
    window.webkit.messageHandlers.bench.postMessage({event: 'tap', control: 'web_confirm', n: n});
    document.getElementById('ready').innerText = 'Export complete';
    b.innerText = 'Exported';
    b.disabled = true;
    window.webkit.messageHandlers.bench.postMessage({event: 'state', control: 'web_confirm', status: 'Export complete'});
  }
</script>
"""

final class HomeController: UIViewController {
    private let status: UILabel = {
        let label = UILabel()
        label.text = "Ready"
        label.accessibilityIdentifier = "status"
        return label
    }()
    private let messages = PageMessages()
    private let overlayMessages = PageMessages()
    private var overlay: WKWebView?

    private func button(_ title: String, id: String, _ action: @escaping () -> Void) -> UIButton {
        let button = UIButton(type: .system)
        button.setTitle(title, for: .normal)
        button.accessibilityIdentifier = id
        button.addAction(UIAction { _ in action() }, for: .touchUpInside)
        return button
    }

    private func makeWeb(_ html: String, handler: PageMessages) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.userContentController.add(handler, name: "bench")
        let web = WKWebView(frame: .zero, configuration: configuration)
        web.isInspectable = true
        web.loadHTMLString(html, baseURL: nil)
        return web
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        let now = button("Apply now", id: "btn_now") { [unowned self] in
            let n = BenchLog.tap("btn_now")
            status.text = Bench.now(n)
            BenchLog.state("btn_now", ["status": Bench.now(n)])
        }
        let later = button("Apply later", id: "btn_later") { [unowned self] in
            let n = BenchLog.tap("btn_later")
            DispatchQueue.main.asyncAfter(deadline: .now() + Bench.delayedUpdate) { [self] in
                status.text = Bench.later(n)
                BenchLog.state("btn_later", ["status": Bench.later(n)])
            }
        }
        let cover = button("Show export page", id: "btn_overlay") { [unowned self] in showOverlay() }
        let row = UIStackView(arrangedSubviews: [now, later, cover])
        row.spacing = 16
        let web = makeWeb(page, handler: messages)
        let stack = UIStackView(arrangedSubviews: [status, row, web])
        stack.axis = .vertical
        stack.spacing = 10
        stack.alignment = .fill
        stack.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(stack)
        NSLayoutConstraint.activate([
            stack.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor, constant: 12),
            stack.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            stack.leadingAnchor.constraint(equalTo: view.leadingAnchor, constant: 16),
            stack.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -16),
        ])
        overlayMessages.onClose = { [unowned self] in
            overlay?.removeFromSuperview()
            overlay = nil
            BenchLog.screen("home")
        }
    }

    private func showOverlay() {
        BenchLog.tap("btn_overlay")
        let web = makeWeb(exportPage, handler: overlayMessages)
        web.frame = view.bounds
        web.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        view.addSubview(web)
        overlay = web
        BenchLog.screen("export")
    }
}
