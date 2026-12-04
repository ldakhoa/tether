import Foundation

/// Scripts that read the front end's state, for tests and the live check: they look, and change
/// nothing but which tab shows.
public enum FrontEndProbe {
    /// True once the front end has loaded and has the page's target.
    public static let loaded = "return window.__frontendCompletedLoad === true && WI.targetsAvailable()"
    /// Shows Elements and returns the URL once its tree has a document.
    public static let documentURL = """
        if (!WI.isShowingElementsTab()) WI.showElementsTab();
        const view = WI.tabBrowser.selectedTabContentView;
        return view?.contentBrowser?.currentContentView?.domTreeOutline?.rootDOMNode?.documentURL ?? null;
        """
    /// Uncaught errors in the front end.
    public static let uncaughtErrors = "return (window.__uncaughtExceptions || []).length"
    /// Whether the front end has the page in inspect mode.
    public static let inspectMode = "return WI.domManager.inspectModeEnabled"

    /// Shows the Console tab and says whether it shows `text`.
    public static func consoleShows(_ text: String) -> String {
        let quoted = String(decoding: (try? JSONEncoder().encode(text)) ?? Data("\"\"".utf8), as: UTF8.self)
        // The Console draws new messages on the next animation frame, which a web view outside a
        // window never gets: draw them first.
        return """
            WI.showConsoleTab();
            const log = WI.consoleContentView._logViewController;
            if (log && typeof log.renderPendingMessages === "function") log.renderPendingMessages();
            return WI.consoleContentView.element.textContent.includes(\(quoted));
            """
    }

    /// Shows the Elements tab and says whether its tree shows `text` (a tag or an attribute).
    public static func elementsShows(_ text: String) -> String {
        let quoted = String(decoding: (try? JSONEncoder().encode(text)) ?? Data("\"\"".utf8), as: UTF8.self)
        return "WI.showElementsTab(); return WI.tabBrowser.selectedTabContentView.element.textContent.includes(\(quoted))"
    }

    /// Highlights the node selected in Elements on the page, as hovering it in Elements does.
    public static let highlightSelectedNode = """
        const view = WI.tabBrowser.selectedTabContentView;
        const node = view && view.contentBrowser && view.contentBrowser.currentContentView
            && view.contentBrowser.currentContentView.domTreeOutline
            && view.contentBrowser.currentContentView.domTreeOutline.selectedDOMNode();
        if (!node) return "no node selected";
        node.highlight();
        return "highlighted";
        """

    /// The selected node in Elements, as `tag#id`, or null.
    public static let selectedNode = """
        const view = WI.tabBrowser.selectedTabContentView;
        const node = view && view.contentBrowser && view.contentBrowser.currentContentView
            && view.contentBrowser.currentContentView.domTreeOutline
            && view.contentBrowser.currentContentView.domTreeOutline.selectedDOMNode();
        if (!node) return null;
        const id = node.getAttribute ? node.getAttribute("id") : null;
        return node.nodeNameInCorrectCase() + (id ? "#" + id : "");
        """
}
