let webTypingFixture = #"""
    import UIKit
    import WebKit

    @main
    final class AppDelegate: UIResponder, UIApplicationDelegate {}

    final class SceneDelegate: UIResponder, UIWindowSceneDelegate, WKScriptMessageHandler {
        var window: UIWindow?
        let status = UILabel(frame: CGRect(x: 24, y: 90, width: 240, height: 34))
        func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options connectionOptions: UIScene.ConnectionOptions) {
            guard let scene = scene as? UIWindowScene else { return }
            let window = UIWindow(windowScene: scene)
            let controller = UIViewController()
            window.rootViewController = controller
            controller.view.backgroundColor = .white
            controller.view.addSubview(status)
            let config = WKWebViewConfiguration()
            config.userContentController.add(self, name: "fixture")
            let web = WKWebView(frame: CGRect(x: 20, y: 140, width: 320, height: 240), configuration: config)
            web.scrollView.contentInsetAdjustmentBehavior = .never
            controller.view.addSubview(web)
            window.makeKeyAndVisible()
            self.window = window
            web.loadHTMLString("""
                <meta name="viewport" content="width=device-width,initial-scale=1">
                <style>input,textarea{display:block;width:270px;height:50px;font-size:18px;margin-bottom:30px}</style>
                <!-- Render the writing systems used by the form before the first edit. -->
                <input aria-label="Sample code" autocomplete="off" autocapitalize="none" spellcheck="false" autocorrect="off" maxlength="32"><textarea autocorrect="off" placeholder="Ghi chú · 東京 🙂"></textarea><input type="password" autocomplete="current-password">
                <script>
                const report = state => webkit.messageHandlers.fixture.postMessage(state);
                const field = document.querySelector('input'), notes = document.querySelector('textarea');
                document.addEventListener('touchstart', event => {
                  if (document.activeElement !== field && !field.value) report(event.target === field ? 'touchedCode' : 'touchedOther');
                }, {once:true, passive:true});
                field.onfocus = () => report('webFocus');
                field.onblur = () => { if (!field.value) report('webBlur'); };
                field.onbeforeinput = event => {
                  if (event.data === '5678' && field.value.length - (field.selectionEnd - field.selectionStart) + event.data.length > 4) {
                    event.preventDefault();
                  }
                  if (field.value === '5678' && event.inputType === 'deleteContentBackward' && event.data === null &&
                      field.selectionStart === 0 && field.selectionEnd === 4) {
                    event.preventDefault();
                    setTimeout(() => {
                      if (field.value === '5678' && field.selectionStart === 1 && field.selectionEnd === 3 &&
                          field.selectionDirection === 'backward') report('webDeleteRefused');
                    }, 0);
                  }
                  if (event.data === 'refuse') {
                    if (field.value === 'accepted') report('webKept');
                    event.preventDefault();
                  }
                  if (event.data === 'redirect') notes.focus();
                };
                field.oninput = () => {
                  if (field.value === 'accepted') report('webASCII');
                  if (field.value === '1234') report('webDigits');
                  if (field.value === '5678') setTimeout(() => {
                    field.setSelectionRange(1, 3, 'backward');
                    report('webSelected');
                  }, 0);
                  if (field.value === 'đổi') report('webReplaced');
                  if (field.value === '') report('webCleared');
                  if (field.value === 'acceptedĐặng 東京🙂') report('webUnicode');
                  if (field.value.endsWith('reset')) field.value = 'acceptedĐặng 東京🙂';
                };
                notes.onfocus = () => report('notesFocus');
                notes.oninput = () => { if (notes.value === 'á\\nβ') report('webNotes'); };
                const password = document.querySelector('input[type=password]');
                password.onfocus = () => report('passwordFocus');
                password.oninput = () => { if (password.value === '試験🙂') report('passwordAccepted'); };
                // After the first frame, check the tap point relative to the web view.
                requestAnimationFrame(() => requestAnimationFrame(() => {
                  if (document.elementFromPoint(92, 30) === field) report('webReady');
                }));
                </script>
                """, baseURL: nil)
        }
        func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
            status.text = "Fixture"
            status.accessibilityIdentifier = message.body as? String
        }
    }
    """#
