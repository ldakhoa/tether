import SwiftUI
import WebKit

/// House rules: the bundled page `house-rules.html` in a web view under the heading. The web view
/// runs JavaScript (I agree) and is inspectable, for Tether's web view tools and Web Inspector.
struct HouseRulesScreen: View {
    @Bindable var model: DemoModel
    /// The page's own height, so the sheet fits it; it scrolls only when taller than this cap.
    @State private var pageHeight: CGFloat = 400
    private let maxPageHeight: CGFloat = 460
    @Environment(\.language) private var language

    var body: some View {
        PhotoScreen(photo: $model.photo, showsActions: true, showsFavorite: false, onBack: model.goBack) {
            VStack(alignment: .leading, spacing: 0) {
                SheetTitle(text: language("House rules"), identifier: "house_rules_title")
                HouseRulesWebView(model: model, pageHeight: $pageHeight, scrolls: pageHeight > maxPageHeight)
                    .frame(height: min(pageHeight, maxPageHeight))
                    .padding(.top, 6)
            }
        }
    }
}

struct HouseRulesWebView: UIViewRepresentable {
    let model: DemoModel
    @Binding var pageHeight: CGFloat
    var scrolls: Bool
    @Environment(\.colorScheme) private var scheme
    @Environment(\.language) private var language

    func makeCoordinator() -> Coordinator {
        Coordinator(model: model, pageHeight: $pageHeight)
    }

    func makeUIView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.defaultWebpagePreferences.allowsContentJavaScript = true
        let scripts = configuration.userContentController
        scripts.add(context.coordinator, name: Coordinator.heightMessage)
        scripts.add(context.coordinator, name: Coordinator.agreedMessage)
        // The app's look and language, before the page first draws: the page honours data-theme
        // and data-lang on <html>.
        scripts.addUserScript(
            WKUserScript(
                source: Self.attributesScript(scheme, language), injectionTime: .atDocumentStart, forMainFrameOnly: true))
        // Reports the page's height whenever it changes, so the sheet can fit it.
        scripts.addUserScript(
            WKUserScript(
                source: """
                new ResizeObserver(() => {
                  window.webkit.messageHandlers.\(Coordinator.heightMessage).postMessage(document.body.offsetHeight);
                }).observe(document.body);
                """,
                injectionTime: .atDocumentEnd, forMainFrameOnly: true))
        // Tells the app when "I agree" is pressed, so a page made again in the same visit (after a
        // rotation) can be agreed to again.
        scripts.addUserScript(
            WKUserScript(
                source: """
                document.getElementById('agree')?.addEventListener('click', () => {
                  window.webkit.messageHandlers.\(Coordinator.agreedMessage).postMessage(true);
                });
                """,
                injectionTime: .atDocumentEnd, forMainFrameOnly: true))

        let webView = WKWebView(frame: .zero, configuration: configuration)
        webView.accessibilityIdentifier = "house_rules_web"
        webView.isInspectable = true
        webView.isOpaque = false
        webView.backgroundColor = .clear
        webView.scrollView.backgroundColor = .clear
        webView.scrollView.bounces = false
        webView.scrollView.isScrollEnabled = scrolls
        webView.navigationDelegate = context.coordinator
        context.coordinator.scheme = scheme
        context.coordinator.language = language
        if let page = Bundle.main.url(forResource: "house-rules", withExtension: "html") {
            webView.loadFileURL(page, allowingReadAccessTo: page.deletingLastPathComponent())
        }
        return webView
    }

    func updateUIView(_ webView: WKWebView, context: Context) {
        webView.scrollView.isScrollEnabled = scrolls
        if context.coordinator.scheme != scheme || context.coordinator.language != language {
            context.coordinator.scheme = scheme
            context.coordinator.language = language
            webView.evaluateJavaScript(Self.attributesScript(scheme, language))
        }
    }

    /// Sets the app's look (`data-theme`) and language (`data-lang`) on `<html>`; the page itself
    /// holds both languages' texts.
    static func attributesScript(_ scheme: ColorScheme, _ language: AppLanguage) -> String {
        let theme = scheme == .dark ? "dark" : "light"
        return """
        (() => {
          const apply = () => {
            if (!document.documentElement) return;
            document.documentElement.setAttribute('data-theme', '\(theme)');
            document.documentElement.setAttribute('data-lang', '\(language.rawValue)');
          };
          apply();
          document.addEventListener('DOMContentLoaded', apply);
        })();
        """
    }

    @MainActor
    final class Coordinator: NSObject, WKNavigationDelegate, WKScriptMessageHandler {
        static let heightMessage = "lakesideHeight"
        static let agreedMessage = "lakesideAgreed"
        var scheme: ColorScheme?
        var language: AppLanguage?
        private let model: DemoModel
        private let pageHeight: Binding<CGFloat>

        init(model: DemoModel, pageHeight: Binding<CGFloat>) {
            self.model = model
            self.pageHeight = pageHeight
        }

        /// The look and language the page should show now. The script added at document start
        /// holds those of the moment the web view was made; when they change before the page has
        /// loaded (a forced appearance takes effect after the first layout), a script run then
        /// lands on the empty document, so each navigation applies the current ones again.
        var currentScript: String? {
            guard let scheme, let language else { return nil }
            return HouseRulesWebView.attributesScript(scheme, language)
        }

        func webView(_ webView: WKWebView, didCommit navigation: WKNavigation!) {
            if let currentScript { webView.evaluateJavaScript(currentScript) }
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            if let currentScript { webView.evaluateJavaScript(currentScript) }
            // A page made again in a visit where the rules were agreed to shows them agreed.
            if model.rulesAgreed {
                webView.evaluateJavaScript("document.getElementById('agree')?.click();")
            }
            if !model.rulesLoadLogged {
                model.rulesLoadLogged = true
                AppLog.info("rules loaded")
            }
        }

        func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
            if message.name == Self.agreedMessage {
                model.rulesAgreed = true
                return
            }
            guard let height = message.body as? Double, height > 0 else { return }
            let rounded = CGFloat(height.rounded(.up))
            if abs(pageHeight.wrappedValue - rounded) > 0.5 {
                pageHeight.wrappedValue = rounded
            }
        }
    }
}
