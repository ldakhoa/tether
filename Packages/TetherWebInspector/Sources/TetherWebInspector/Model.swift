import CoreGraphics
import Foundation

/// A device whose web content can be inspected. Only booted simulators for now: a real iPhone
/// needs its own web inspector service through a tunnel.
public struct WebInspectorDevice: Hashable, Sendable, CustomStringConvertible {
    /// The simulator's UDID.
    public var udid: String

    public init(simulator udid: String) {
        self.udid = udid
    }

    public var description: String { "simulator \(udid)" }
}

/// What a page is, from the listing's `WIRTypeKey`.
public enum WebPageKind: String, Hashable, Sendable, Codable {
    /// A Safari tab or an app's `WKWebView` (`WIRTypeWebPage`; its commands go through the
    /// `Target` domain).
    case page
    /// The older page type (`WIRTypeWeb`) that takes commands directly.
    case web
    /// A JSContext (`WIRTypeJavaScript`).
    case javaScript
    case serviceWorker
    case automation
    case itml
    case other

    init(wireType: String?) {
        switch wireType {
        case "WIRTypeWebPage": self = .page
        case "WIRTypeWeb": self = .web
        case "WIRTypeJavaScript": self = .javaScript
        case "WIRTypeServiceWorker": self = .serviceWorker
        case "WIRTypeAutomation": self = .automation
        case "WIRTypeITML": self = .itml
        default: self = .other
        }
    }
}

/// One inspectable page or web view.
public struct WebInspectorPage: Hashable, Sendable, Identifiable {
    /// `<application id>/<page id>`, stable while the page exists.
    public var id: String { "\(applicationIdentifier)/\(pageIdentifier)" }
    public var device: WebInspectorDevice
    /// The service's id for the process that serves the page (`PID:<pid>`).
    public var applicationIdentifier: String
    public var pageIdentifier: Int
    public var kind: WebPageKind
    public var title: String
    public var url: String
    /// The app that shows the page (the host app when the page is served by a helper process).
    public var bundleIdentifier: String?
    public var applicationName: String?
    /// Another inspector (Safari's Web Inspector, another session) is attached.
    public var isInUse: Bool

    public init(
        device: WebInspectorDevice, applicationIdentifier: String, pageIdentifier: Int, kind: WebPageKind,
        title: String, url: String, bundleIdentifier: String?, applicationName: String?, isInUse: Bool = false
    ) {
        self.device = device
        self.applicationIdentifier = applicationIdentifier
        self.pageIdentifier = pageIdentifier
        self.kind = kind
        self.title = title
        self.url = url
        self.bundleIdentifier = bundleIdentifier
        self.applicationName = applicationName
        self.isInUse = isInUse
    }

    /// Safari, or an app's web view.
    public var isSafari: Bool { bundleIdentifier == "com.apple.mobilesafari" }
}

/// An application connected to the web inspector service, with its pages.
public struct WebInspectorApplication: Hashable, Sendable, Identifiable {
    public var id: String { identifier }
    public var identifier: String
    public var bundleIdentifier: String?
    public var name: String?
    public var isProxy: Bool
    /// 0 in the background, 1 active, 2 active and frontmost.
    public var activeState: Int
    public var hostIdentifier: String?
    public var pages: [WebInspectorPage]
    /// The application did not answer the listing request in time.
    public var listingTimedOut: Bool

    public init(
        identifier: String, bundleIdentifier: String?, name: String?, isProxy: Bool = false, activeState: Int = 2,
        hostIdentifier: String? = nil, pages: [WebInspectorPage] = [], listingTimedOut: Bool = false
    ) {
        self.identifier = identifier
        self.bundleIdentifier = bundleIdentifier
        self.name = name
        self.isProxy = isProxy
        self.activeState = activeState
        self.hostIdentifier = hostIdentifier
        self.pages = pages
        self.listingTimedOut = listingTimedOut
    }

    public var isForeground: Bool { activeState >= 2 }

    /// A helper or system process rather than an app: web content processes
    /// (`process-com.apple.WebKit.WebContent`), daemons with JavaScript contexts.
    public var isHelperProcess: Bool {
        isProxy || (bundleIdentifier?.hasPrefix("process-") ?? true)
    }
}

/// Every inspectable page on a device.
public struct WebInspectorListing: Hashable, Sendable {
    public var device: WebInspectorDevice
    public var applications: [WebInspectorApplication]

    public init(device: WebInspectorDevice, applications: [WebInspectorApplication]) {
        self.device = device
        self.applications = applications
    }

    /// Every page, apps in the order listed.
    public var pages: [WebInspectorPage] { applications.flatMap(\.pages) }

    /// Pages that are Safari tabs or app web views (not JSContexts, service workers…).
    public var webViews: [WebInspectorPage] { pages.filter { $0.kind == .page || $0.kind == .web } }

    /// Why there are no web views to inspect, or nil when there are. The service also lists
    /// system daemons and web content processes that have nothing to show; only apps in the
    /// foreground or active count as the ones whose web views are not inspectable.
    public var emptyReason: WebInspectorEmptyReason? {
        guard webViews.isEmpty else { return nil }
        let apps = applications.filter { !$0.isHelperProcess && $0.activeState > 0 }
        if apps.isEmpty { return .noApplications }
        return .noInspectablePages(applications: apps.map { $0.name ?? $0.bundleIdentifier ?? $0.identifier })
    }

    /// Finds a page by its `id`, by page number alone when unique, or by a bundle id (its first page).
    public func page(_ query: String) -> WebInspectorPage? {
        let pages = self.pages
        if let page = pages.first(where: { $0.id == query }) { return page }
        if let number = Int(query) {
            let matches = pages.filter { $0.pageIdentifier == number }
            if matches.count == 1 { return matches[0] }
        }
        return pages.first { $0.bundleIdentifier?.caseInsensitiveCompare(query) == .orderedSame }
    }

    /// Builds the listing from the service's records: helper processes' pages are credited to
    /// their host app, and apps without pages are kept so an empty listing can say who is there.
    static func make(
        device: WebInspectorDevice, applications records: [WebInspectorApplicationRecord],
        listings: [String: [WebInspectorPageRecord]], timedOut: Set<String>
    ) -> WebInspectorListing {
        let byIdentifier = Dictionary(records.map { ($0.identifier, $0) }, uniquingKeysWith: { first, _ in first })
        let applications = records.map { record -> WebInspectorApplication in
            let host = record.hostIdentifier.flatMap { byIdentifier[$0] }
            let bundle = record.bundleIdentifier ?? host?.bundleIdentifier
            let name = (record.isProxy ? host?.name : nil) ?? record.name ?? host?.name
            let pages = (listings[record.identifier] ?? []).map { page in
                WebInspectorPage(
                    device: device, applicationIdentifier: record.identifier, pageIdentifier: page.identifier,
                    kind: WebPageKind(wireType: page.type), title: page.title ?? "", url: page.url ?? "",
                    bundleIdentifier: record.isProxy ? (host?.bundleIdentifier ?? bundle) : bundle,
                    applicationName: name, isInUse: page.connectionIdentifier != nil)
            }
            return WebInspectorApplication(
                identifier: record.identifier, bundleIdentifier: bundle, name: name, isProxy: record.isProxy,
                activeState: record.activeState, hostIdentifier: record.hostIdentifier, pages: pages,
                listingTimedOut: timedOut.contains(record.identifier))
        }
        return WebInspectorListing(device: device, applications: applications)
    }
}

/// Why a listing has no pages.
public enum WebInspectorEmptyReason: Hashable, Sendable, CustomStringConvertible {
    /// No app is active: neither Safari nor an app with a web view is running in the foreground.
    case noApplications
    /// These apps are connected but list no pages: their web views are not inspectable (since iOS
    /// 16.4 an app must set `isInspectable = true` on each `WKWebView`), or nothing is loaded yet.
    case noInspectablePages(applications: [String])

    public var description: String {
        switch self {
        case .noApplications:
            "Nothing on this device has inspectable web content: open a page in Safari, or launch an app that shows a web view."
        case .noInspectablePages(let applications):
            "\(applications.joined(separator: ", ")) \(applications.count == 1 ? "is" : "are") connected to the web inspector but list no pages. An app's web views are inspectable only when it sets isInspectable = true on them (required since iOS 16.4); otherwise no page has loaded yet."
        }
    }
}

/// The result of evaluating JavaScript in a page.
public struct JSEvaluation: Hashable, Sendable {
    /// `undefined`, `object`, `string`, `number`, `boolean`, `symbol`, `function`, `bigint`.
    public var type: String
    /// `null`, `array`, `node`, `error`… for objects.
    public var subtype: String?
    /// The value as JSON when it could be returned by value.
    public var value: JSONValue?
    /// A text rendering (`Error: …` for exceptions, a class name for objects).
    public var description: String?
    /// The expression threw; `description` holds the exception.
    public var wasThrown: Bool

    public init(type: String, subtype: String? = nil, value: JSONValue? = nil, description: String? = nil, wasThrown: Bool = false) {
        self.type = type
        self.subtype = subtype
        self.value = value
        self.description = description
        self.wasThrown = wasThrown
    }

    init(result: JSONValue) {
        let remote = result["result"] ?? .object([:])
        type = remote["type"]?.stringValue ?? "undefined"
        subtype = remote["subtype"]?.stringValue
        value = remote["value"]
        description = remote["description"]?.stringValue
        wasThrown = result["wasThrown"]?.boolValue ?? false
    }

    /// The value for printing: JSON when there is one, else the description, else the type.
    public var text: String {
        if let value {
            if case .string(let string) = value { return string }
            return value.description
        }
        return description ?? type
    }
}

/// A console message the page logged.
public struct WebConsoleMessage: Hashable, Sendable {
    /// `javascript`, `network`, `console-api`, `storage`, `rendering`, `css`, `security`…
    public var source: String
    /// `log`, `info`, `warning`, `error`, `debug`.
    public var level: String
    public var text: String
    public var url: String?
    public var line: Int?
    public var column: Int?
    public var repeatCount: Int
    /// When this client received it.
    public var receivedAt: Date

    public init(
        source: String, level: String, text: String, url: String? = nil, line: Int? = nil, column: Int? = nil,
        repeatCount: Int = 1, receivedAt: Date = Date()
    ) {
        self.source = source
        self.level = level
        self.text = text
        self.url = url
        self.line = line
        self.column = column
        self.repeatCount = repeatCount
        self.receivedAt = receivedAt
    }

    init?(params: JSONValue, receivedAt: Date = Date()) {
        guard let message = params["message"] else { return nil }
        source = message["source"]?.stringValue ?? "other"
        level = message["level"]?.stringValue ?? "log"
        text = message["text"]?.stringValue ?? ""
        let url = message["url"]?.stringValue
        self.url = url?.isEmpty == true ? nil : url
        line = message["line"]?.intValue
        column = message["column"]?.intValue
        repeatCount = message["repeatCount"]?.intValue ?? 1
        self.receivedAt = receivedAt
    }
}

/// A DOM node as `DOM.getDocument` and friends return it.
public struct WebDOMNode: Hashable, Sendable {
    /// Valid until the document changes (a navigation or reload invalidates every id).
    public var nodeID: Int
    /// 1 element, 3 text, 8 comment, 9 document, 10 doctype, 11 fragment.
    public var nodeType: Int
    public var nodeName: String
    public var localName: String
    public var nodeValue: String
    /// Name and value pairs, in document order.
    public var attributes: [WebAttribute]
    public var childCount: Int
    /// The children returned so far (as deep as was asked).
    public var children: [WebDOMNode]
    public var documentURL: String?

    public init(
        nodeID: Int, nodeType: Int, nodeName: String, localName: String = "", nodeValue: String = "",
        attributes: [WebAttribute] = [], childCount: Int = 0, children: [WebDOMNode] = [], documentURL: String? = nil
    ) {
        self.nodeID = nodeID
        self.nodeType = nodeType
        self.nodeName = nodeName
        self.localName = localName
        self.nodeValue = nodeValue
        self.attributes = attributes
        self.childCount = childCount
        self.children = children
        self.documentURL = documentURL
    }

    init?(_ json: JSONValue?) {
        guard let json, let nodeID = json["nodeId"]?.intValue else { return nil }
        self.nodeID = nodeID
        nodeType = json["nodeType"]?.intValue ?? 0
        nodeName = json["nodeName"]?.stringValue ?? ""
        localName = json["localName"]?.stringValue ?? ""
        nodeValue = json["nodeValue"]?.stringValue ?? ""
        attributes = WebAttribute.pairs(json["attributes"])
        children = (json["children"]?.arrayValue ?? []).compactMap(WebDOMNode.init)
        childCount = json["childNodeCount"]?.intValue ?? children.count
        documentURL = json["documentURL"]?.stringValue
    }

    public func attribute(_ name: String) -> String? {
        attributes.first { $0.name == name }?.value
    }
}

public struct WebAttribute: Hashable, Sendable {
    public var name: String
    public var value: String

    public init(name: String, value: String) {
        self.name = name
        self.value = value
    }

    /// `["id", "main", "class", "a b"]` → pairs.
    static func pairs(_ json: JSONValue?) -> [WebAttribute] {
        let flat = (json?.arrayValue ?? []).compactMap(\.stringValue)
        return stride(from: 0, to: flat.count - 1, by: 2).map { WebAttribute(name: flat[$0], value: flat[$0 + 1]) }
    }
}

/// The page's viewport, in CSS pixels, as the page sees it.
public struct WebViewport: Hashable, Sendable, Codable {
    /// The layout viewport (`window.innerWidth` × `innerHeight`).
    public var innerWidth: Double
    public var innerHeight: Double
    /// The document's scroll offset.
    public var scrollX: Double
    public var scrollY: Double
    /// The visual viewport (what is on screen after pinch zoom), relative to the layout viewport.
    public var visualOffsetX: Double
    public var visualOffsetY: Double
    public var visualWidth: Double
    public var visualHeight: Double
    public var visualScale: Double
    public var devicePixelRatio: Double
    public var screenWidth: Double
    public var screenHeight: Double

    public init(
        innerWidth: Double, innerHeight: Double, scrollX: Double = 0, scrollY: Double = 0, visualOffsetX: Double = 0,
        visualOffsetY: Double = 0, visualWidth: Double? = nil, visualHeight: Double? = nil, visualScale: Double = 1,
        devicePixelRatio: Double = 3, screenWidth: Double = 0, screenHeight: Double = 0
    ) {
        self.innerWidth = innerWidth
        self.innerHeight = innerHeight
        self.scrollX = scrollX
        self.scrollY = scrollY
        self.visualOffsetX = visualOffsetX
        self.visualOffsetY = visualOffsetY
        self.visualWidth = visualWidth ?? innerWidth
        self.visualHeight = visualHeight ?? innerHeight
        self.visualScale = visualScale
        self.devicePixelRatio = devicePixelRatio
        self.screenWidth = screenWidth
        self.screenHeight = screenHeight
    }

    /// The script that returns this as JSON.
    static let script = """
        (() => { const v = window.visualViewport; return {
          innerWidth: innerWidth, innerHeight: innerHeight, scrollX: scrollX, scrollY: scrollY,
          visualOffsetX: v ? v.offsetLeft : 0, visualOffsetY: v ? v.offsetTop : 0,
          visualWidth: v ? v.width : innerWidth, visualHeight: v ? v.height : innerHeight,
          visualScale: v ? v.scale : 1, devicePixelRatio: devicePixelRatio,
          screenWidth: screen.width, screenHeight: screen.height }; })()
        """

    init?(_ json: JSONValue?) {
        guard let json, let width = json["innerWidth"]?.doubleValue, let height = json["innerHeight"]?.doubleValue
        else { return nil }
        self.init(
            innerWidth: width, innerHeight: height, scrollX: json["scrollX"]?.doubleValue ?? 0,
            scrollY: json["scrollY"]?.doubleValue ?? 0, visualOffsetX: json["visualOffsetX"]?.doubleValue ?? 0,
            visualOffsetY: json["visualOffsetY"]?.doubleValue ?? 0, visualWidth: json["visualWidth"]?.doubleValue,
            visualHeight: json["visualHeight"]?.doubleValue, visualScale: json["visualScale"]?.doubleValue ?? 1,
            devicePixelRatio: json["devicePixelRatio"]?.doubleValue ?? 1,
            screenWidth: json["screenWidth"]?.doubleValue ?? 0, screenHeight: json["screenHeight"]?.doubleValue ?? 0)
    }
}

/// An element's border box, in CSS pixels relative to the layout viewport
/// (`getBoundingClientRect()`), with the viewport it was measured in.
public struct WebElementRect: Hashable, Sendable {
    public var rect: CGRect
    public var viewport: WebViewport

    public init(rect: CGRect, viewport: WebViewport) {
        self.rect = rect
        self.viewport = viewport
    }

    /// The rectangle in document coordinates (scroll offset added).
    public var documentRect: CGRect { rect.offsetBy(dx: viewport.scrollX, dy: viewport.scrollY) }

    /// The part of the element inside the visual viewport, or nil when it is scrolled out of view.
    public var visibleRect: CGRect? {
        let visible = CGRect(
            x: viewport.visualOffsetX, y: viewport.visualOffsetY, width: viewport.visualWidth,
            height: viewport.visualHeight)
        let clipped = rect.intersection(visible)
        return clipped.isNull || clipped.isEmpty ? nil : clipped
    }
}

public enum WebInspectorError: Error, Equatable, Sendable, LocalizedError {
    public struct ProtocolError: Hashable, Sendable {
        public var code: Int
        public var message: String

        public init(code: Int, message: String) {
            self.code = code
            self.message = message
        }
    }

    /// The simulator is not booted, or has no web inspector socket.
    case serviceUnavailable(String)
    case pageNotFound(String)
    /// No element matches the selector.
    case elementNotFound(String)
    case timedOut(String)
    /// The page took the command but never answered: its web content process crashed, hung or
    /// is suspended (a backgrounded app).
    case pageNotAnswering(method: String)
    case disconnected
    /// The page went away (closed tab, app quit) while attached.
    case pageClosed
    /// Another inspector is attached to the page, such as Safari's Web Inspector on this Mac or
    /// another app; the page takes one at a time.
    case pageInUse
    /// The page answered a command with an error.
    case inspector(method: String, ProtocolError)
    /// The evaluated script threw.
    case javaScript(String)
    case malformedResponse(String)
    case unsupportedDevice(String)

    public var errorDescription: String? {
        switch self {
        case .serviceUnavailable(let reason): "The web inspector service is not available: \(reason)"
        case .pageNotFound(let query): "No inspectable page matches \(query). List the pages first."
        case .elementNotFound(let selector): "No element matches \(selector)."
        case .timedOut(let operation): "Timed out waiting for \(operation)."
        case .pageNotAnswering(let method):
            "The page did not answer \(method). Its web content process may have crashed (a crash report names com.apple.WebKit.WebContent), hung, or been suspended with its app in the background."
        case .disconnected: "The connection to the web inspector service closed."
        case .pageClosed: "The page closed while attached."
        case .pageInUse:
            "Another inspector is attached to this page, such as Safari's Web Inspector on this Mac. A page takes one inspector at a time: close the other one, then try again."
        case .inspector(let method, let error): "\(method) failed: \(error.message) (\(error.code))."
        case .javaScript(let message): "The script threw: \(message)"
        case .malformedResponse(let detail): "Unexpected reply from the web inspector: \(detail)"
        case .unsupportedDevice(let detail): detail
        }
    }
}
