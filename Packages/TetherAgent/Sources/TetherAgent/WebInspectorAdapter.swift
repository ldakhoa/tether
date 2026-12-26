import CoreGraphics
import Foundation
import Synchronization
import TetherCore
internal import TetherCoreFFI
import TetherWebInspector

/// A `WebInspectorService` as the core's web view host, for `list_webviews` and the tools after
/// it. Every call lists the device's pages, picks the one the agent named (or the only one),
/// attaches, does its work and detaches, so a page shows as in use only while a call runs.
///
/// The web view's place on the screen comes from the device's accessibility tree, through the
/// device's shared session, the way `PromptsAdapter` reaches it.
final class WebInspectorAdapter: FfiWebInspectorHost {
    typealias Sessions = @Sendable (DeviceID) async throws -> any DeviceSession

    private let service: any WebInspectorService
    private let sessions: Sessions
    private let consoleSettle: Duration
    /// Where a page's web view was found for a point, kept while point lookups keep coming: they
    /// follow one another while a person points at the screen, and reading the tree is slow.
    private let pointFrames = Mutex<[String: PointFrame]>([:])
    private static let pointFrameLifetime: Duration = .seconds(5)

    private struct PointFrame {
        var frame: CGRect
        /// The visual viewport's size then; a page laid out anew is looked for again.
        var viewportSize: CGSize
        var used: ContinuousClock.Instant
    }

    /// - Parameter consoleSettle: How long a console read waits after attaching, so the page can
    ///   replay what it logged before.
    init(_ service: any WebInspectorService, consoleSettle: Duration = .milliseconds(300), sessions: @escaping Sessions) {
        self.service = service
        self.consoleSettle = consoleSettle
        self.sessions = sessions
    }

    /// Reads each device's session from the registry.
    convenience init(_ service: any WebInspectorService, consoleSettle: Duration, registry: DeviceRegistry) {
        self.init(service, consoleSettle: consoleSettle) { try await registry.session(for: $0) }
    }

    // MARK: FfiWebInspectorHost

    func listing(deviceId: String) async throws -> FfiWebListing {
        try await inspecting {
            FfiWebListing(try await service.listing(on: device(deviceId)))
        }
    }

    func element(deviceId: String, page: String?, selector: String) async throws -> FfiWebElement {
        try await inspecting {
            try await withPage(deviceId, page) { session, found in
                let ids = try await session.querySelectorAll(selector)
                guard let first = ids.first else { throw WebInspectorError.elementNotFound(selector) }
                let element = try await session.element(nodeID: first)
                let frame = await webViewFrame(
                    deviceId, session: session, viewport: element.rect.viewport,
                    samples: WebViewFrameFinder.samples(of: element))
                return Self.record(element, page: found, matches: ids.count, frame: frame)
            }
        }
    }

    func elementAt(deviceId: String, page: String?, x: Double, y: Double) async throws -> FfiWebElement {
        try await inspecting {
            try await withPage(deviceId, page) { session, found in
                let viewport = try await session.viewport()
                guard let frame = await pointFrame(deviceId, found, session: session, viewport: viewport) else {
                    throw FfiWebError.FrameNotFound
                }
                guard
                    let point = WebScreenMapping.viewportPoint(
                        of: CGPoint(x: x, y: y), viewport: viewport, contentFrame: frame)
                else { throw FfiWebError.NothingAtPoint }
                let result = try await session.evaluate(WebPointScript.selector(at: point))
                guard !result.wasThrown, let selector = result.value?.stringValue, !selector.isEmpty else {
                    throw FfiWebError.NothingAtPoint
                }
                let ids = try await session.querySelectorAll(selector)
                guard let first = ids.first else { throw FfiWebError.NothingAtPoint }
                let element = try await session.element(nodeID: first)
                return Self.record(element, page: found, matches: ids.count, frame: frame, selector: selector)
            }
        }
    }

    /// An element as the core reads it, placed on the screen when the web view's frame is known.
    private static func record(
        _ element: WebElement, page: WebInspectorPage, matches: Int, frame: CGRect?, selector: String? = nil
    ) -> FfiWebElement {
        let screenRect = frame.map { WebScreenMapping.screenRect(of: element.rect, contentFrame: $0) }
        let tap = frame.flatMap { WebScreenMapping.tapPoint(of: element.rect, contentFrame: $0) }
        let viewport = element.rect.viewport
        return FfiWebElement(
            page: FfiWebPage(page), tag: element.nodeName,
            attributes: element.attributes.map { FfiWebAttribute(name: $0.name, value: $0.value) },
            text: element.text, rect: FfiWebRect(element.rect.rect),
            viewport: FfiWebViewport(
                width: viewport.innerWidth, height: viewport.innerHeight, scrollX: viewport.scrollX,
                scrollY: viewport.scrollY),
            matches: UInt32(clamping: matches), inView: element.rect.visibleRect != nil,
            webViewFrame: frame.map(FfiWebRect.init), screenRect: screenRect.map(FfiWebRect.init),
            tapPoint: tap.map { FfiWebPoint(x: $0.x, y: $0.y) }, selector: selector)
    }

    func html(deviceId: String, page: String?, selector: String?) async throws -> FfiWebHtml {
        try await inspecting {
            try await withPage(deviceId, page) { session, found in
                guard let selector else {
                    let result = try await session.evaluate("document.documentElement.outerHTML")
                    guard !result.wasThrown else { throw WebInspectorError.javaScript(result.text) }
                    return FfiWebHtml(page: FfiWebPage(found), html: result.text, matches: 0)
                }
                let ids = try await session.querySelectorAll(selector)
                guard let first = ids.first else { throw WebInspectorError.elementNotFound(selector) }
                return FfiWebHtml(
                    page: FfiWebPage(found), html: try await session.outerHTML(nodeID: first),
                    matches: UInt32(clamping: ids.count))
            }
        }
    }

    func console(deviceId: String, page: String?) async throws -> FfiWebConsole {
        try await inspecting {
            try await withPage(deviceId, page) { session, found in
                try await Task.sleep(for: consoleSettle)
                return FfiWebConsole(
                    page: FfiWebPage(found),
                    messages: session.consoleMessages().map { message in
                        FfiWebConsoleMessage(
                            level: message.level, source: message.source, text: message.text, url: message.url,
                            line: message.line.map { UInt32(clamping: $0) },
                            repeatCount: UInt32(clamping: message.repeatCount))
                    })
            }
        }
    }

    func evaluate(deviceId: String, page: String?, expression: String) async throws -> FfiWebEvaluation {
        try await inspecting {
            try await withPage(deviceId, page) { session, found in
                let result = try await session.evaluate(expression)
                return FfiWebEvaluation(
                    page: FfiWebPage(found), jsType: result.type, subtype: result.subtype,
                    valueJson: result.value?.description, description: result.description, thrown: result.wasThrown)
            }
        }
    }

    // MARK: Pages

    private func device(_ deviceId: String) -> WebInspectorDevice {
        WebInspectorDevice(simulator: deviceId)
    }

    /// Lists, picks, attaches, runs `body` and detaches, whatever `body` does.
    private func withPage<T>(
        _ deviceId: String, _ query: String?,
        _ body: (any WebPageSession, WebInspectorPage) async throws -> T
    ) async throws -> T {
        let listing = try await service.listing(on: device(deviceId))
        let page = try Self.pick(query, from: listing)
        let session = try await service.attach(to: page)
        do {
            let result = try await body(session, page)
            await session.close()
            return result
        } catch {
            await session.close()
            throw error
        }
    }

    /// The web view an agent named, or the only one. Matching is by id, then page number, then
    /// bundle id, then text in the URL or title.
    static func pick(_ query: String?, from listing: WebInspectorListing) throws -> WebInspectorPage {
        let views = listing.webViews
        if views.isEmpty, let empty = listing.emptyReason { throw FfiWebError.NoWebViews(empty: FfiWebEmpty(empty)) }
        guard let query = query?.trimmingCharacters(in: .whitespacesAndNewlines), !query.isEmpty else {
            if views.count == 1 { return views[0] }
            throw FfiWebError.PageNeeded(pages: views.map(FfiWebPage.init))
        }
        if let page = views.first(where: { $0.id == query }) { return page }
        if let number = Int(query) {
            let matches = views.filter { $0.pageIdentifier == number }
            if matches.count == 1 { return matches[0] }
        }
        let byApp = views.filter { $0.bundleIdentifier?.caseInsensitiveCompare(query) == .orderedSame }
        if byApp.count == 1 { return byApp[0] }
        if byApp.count > 1 { throw FfiWebError.PageNeeded(pages: byApp.map(FfiWebPage.init)) }
        let byText = views.filter {
            $0.url.localizedCaseInsensitiveContains(query) || $0.title.localizedCaseInsensitiveContains(query)
        }
        if byText.count == 1 { return byText[0] }
        if byText.count > 1 { throw FfiWebError.PageNeeded(pages: byText.map(FfiWebPage.init)) }
        throw FfiWebError.PageNotFound(query: query, pages: views.map(FfiWebPage.init))
    }

    // MARK: Screen

    /// The web view's frame in the device's points. Taken from a web view element in the device's
    /// accessibility tree when it has one; the tree of a simulator usually shows the page's content
    /// without the web view around it, and then the frame is worked out from where the page's text
    /// and controls appear in the tree. Nil when the device cannot show a tree or neither works.
    private func webViewFrame(
        _ deviceId: String, session page: any WebPageSession, viewport: WebViewport,
        samples own: [WebViewFrameFinder.Sample] = []
    ) async -> CGRect? {
        guard let device = try? await sessions(DeviceID(deviceId)), device.capabilities.contains(.uiTree) else { return nil }
        // The first read on a simulator that has just started can fail while it turns accessibility on.
        var tree = try? await device.uiTree()
        if tree == nil {
            try? await Task.sleep(for: .seconds(1))
            tree = try? await device.uiTree()
        }
        guard let tree else { return nil }
        if let frame = WebViewFrameFinder.frame(in: tree, viewport: viewport) { return frame }
        guard let result = try? await page.evaluate(WebViewFrameFinder.sampleScript), !result.wasThrown,
            let text = result.value?.stringValue,
            let samples = WebViewFrameFinder.samples(fromJSON: text)
        else { return nil }
        return WebViewFrameFinder.calibratedFrame(
            in: tree, samples: samples + own, viewport: viewport)
    }

    /// `webViewFrame` for a point lookup, from the lookup before when that was just now.
    private func pointFrame(
        _ deviceId: String, _ page: WebInspectorPage, session: any WebPageSession, viewport: WebViewport
    ) async -> CGRect? {
        let key = deviceId + "|" + page.id
        let size = CGSize(width: viewport.visualWidth, height: viewport.visualHeight)
        let now = ContinuousClock.now
        let known = pointFrames.withLock { $0[key] }
        if let known, known.viewportSize == size, now - known.used < Self.pointFrameLifetime {
            pointFrames.withLock { $0[key]?.used = now }
            return known.frame
        }
        guard let frame = await webViewFrame(deviceId, session: session, viewport: viewport) else { return nil }
        pointFrames.withLock { $0[key] = PointFrame(frame: frame, viewportSize: size, used: .now) }
        return frame
    }

    // MARK: Errors

    /// Runs a call, turning what it throws into the error the core understands.
    private func inspecting<T>(_ body: () async throws -> T) async throws -> T {
        do {
            return try await body()
        } catch let error as FfiWebError {
            throw error
        } catch let error as WebInspectorError {
            throw FfiWebError(error)
        } catch is CancellationError {
            throw FfiWebError.Cancelled
        } catch {
            throw FfiWebError.Failed(message: error.localizedDescription)
        }
    }
}

/// What a point lookup runs in the page. Only numbers are put into it, so a caller cannot choose
/// what runs.
enum WebPointScript {
    /// A CSS selector that finds the element drawn at `point` of the layout viewport, as short as
    /// stays unique.
    static func selector(at point: CGPoint) -> String {
        """
        (function (x, y) {
          var node = document.elementFromPoint(x, y);
          var parts = [];
          while (node && node.nodeType === 1) {
            if (node.id) {
              var byID = '#' + CSS.escape(node.id);
              if (document.querySelectorAll(byID).length === 1) { parts.unshift(byID); break; }
            }
            var part = CSS.escape(node.localName);
            var parent = node.parentElement;
            if (parent) {
              var same = Array.prototype.filter.call(parent.children, function (child) {
                return child.localName === node.localName;
              });
              if (same.length > 1) part += ':nth-of-type(' + (same.indexOf(node) + 1) + ')';
            }
            parts.unshift(part);
            if (parts.length > 1 && document.querySelectorAll(parts.join(' > ')).length === 1) break;
            node = parent;
          }
          return parts.join(' > ');
        })(\(Double(point.x)), \(Double(point.y)))
        """
    }
}

/// Finds the web view on the screen from a device's accessibility tree.
enum WebViewFrameFinder {
    /// The frame of the element that shows web content: the one whose role names a web view or web
    /// area. With several, the one whose shape fits the page's viewport best, the larger first.
    static func frame(in tree: UIElement, viewport: WebViewport) -> CGRect? {
        let candidates = tree.flattened().filter { isWebView($0) && $0.frame.width > 0 && $0.frame.height > 0 }
        guard candidates.count > 1 else { return candidates.first?.frame }
        let wanted = viewport.visualHeight > 0 ? viewport.visualWidth / viewport.visualHeight : 1
        return candidates.min { first, second in
            let a = abs(first.frame.width / first.frame.height - wanted)
            let b = abs(second.frame.width / second.frame.height - wanted)
            if abs(a - b) > 0.05 { return a < b }
            return first.frame.width * first.frame.height > second.frame.width * second.frame.height
        }?.frame
    }

    static func isWebView(_ element: UIElement) -> Bool {
        element.role.localizedCaseInsensitiveContains("web")
    }

    // MARK: Calibration

    /// Something in the page that has a label the accessibility tree may show too: its text and
    /// where the text and the element around it are, in CSS pixels relative to the viewport.
    struct Sample: Equatable {
        var text: String
        var textRect: CGRect?
        var boxRect: CGRect?
    }

    /// Run in the page: the visible text nodes (up to 80) with their own rectangle and their
    /// parent's, as JSON text.
    static let sampleScript = """
        JSON.stringify((function () {
          var out = [];
          var walker = document.createTreeWalker(document.body || document.documentElement, NodeFilter.SHOW_TEXT);
          var node;
          while ((node = walker.nextNode()) && out.length < 80) {
            var text = node.nodeValue.replace(/\\s+/g, ' ').trim();
            var parent = node.parentElement;
            if (!text || !parent) continue;
            var range = document.createRange();
            range.selectNodeContents(node);
            var t = range.getBoundingClientRect();
            if (t.width < 1 || t.height < 1) continue;
            if (t.bottom < 0 || t.top > window.innerHeight || t.right < 0 || t.left > window.innerWidth) continue;
            var b = parent.getBoundingClientRect();
            out.push([text.slice(0, 80), t.x, t.y, t.width, t.height, b.x, b.y, b.width, b.height]);
          }
          return out;
        })())
        """

    static func samples(fromJSON text: String) -> [Sample]? {
        guard let json = try? JSONValue.parse(Data(text.utf8)), let rows = json.arrayValue else { return nil }
        return rows.compactMap { row in
            guard let items = row.arrayValue, items.count == 9, let label = items[0].stringValue else { return nil }
            let n = items.map { $0.doubleValue ?? 0 }
            return Sample(
                text: label, textRect: CGRect(x: n[1], y: n[2], width: n[3], height: n[4]),
                boxRect: CGRect(x: n[5], y: n[6], width: n[7], height: n[8]))
        }
    }

    /// The inspected element as a sample: a button or link is in the tree under its own label and
    /// with its own rectangle.
    static func samples(of element: WebElement) -> [Sample] {
        let named = ["aria-label", "alt", "title", "value"].compactMap { name in
            element.attributes.first { $0.name == name }?.value
        }
        return (named + [element.text]).filter { !$0.isEmpty }.map {
            Sample(text: $0, textRect: nil, boxRect: element.rect.rect)
        }
    }

    /// The web view's frame, worked out from labels the page and the tree share. Each label that
    /// appears in both, whose rectangle in the page has the size of the element in the tree (at
    /// one point per CSS pixel, or at the scale that makes the page's width fill the screen),
    /// votes for where the viewport's top left is on the screen. The frame is the winner when
    /// nothing else got as many votes.
    static func calibratedFrame(in tree: UIElement, samples: [Sample], viewport: WebViewport) -> CGRect? {
        guard viewport.visualWidth > 0, viewport.visualHeight > 0 else { return nil }
        let elements = tree.flattened().compactMap { element -> (labels: Set<String>, frame: CGRect)? in
            guard element.frame.width > 0, element.frame.height > 0 else { return nil }
            let labels = Set([element.label, element.value].compactMap { $0.map(normalized) }.filter { !$0.isEmpty })
            return labels.isEmpty ? nil : (labels, element.frame)
        }
        var scales: [CGFloat] = [1]
        if tree.frame.width > 0 {
            let fill = tree.frame.width / viewport.visualWidth
            if abs(fill - 1) > 0.01 { scales.append(fill) }
        }
        struct Origin: Hashable {
            var scale: Int
            var x: Int
            var y: Int
        }
        var votes: [Origin: Int] = [:]
        var origins: [Origin: CGPoint] = [:]
        for sample in samples {
            let label = normalized(sample.text)
            for (labels, frame) in elements where labels.contains(label) {
                for scale in scales {
                    for rect in [sample.textRect, sample.boxRect].compactMap({ $0 })
                    where abs(frame.width - rect.width * scale) <= 3 && abs(frame.height - rect.height * scale) <= 3 {
                        let x = frame.minX - (rect.minX - viewport.visualOffsetX) * scale
                        let y = frame.minY - (rect.minY - viewport.visualOffsetY) * scale
                        let key = Origin(scale: Int((scale * 100).rounded()), x: Int((x / 2).rounded()), y: Int((y / 2).rounded()))
                        votes[key, default: 0] += 1
                        origins[key] = CGPoint(x: x, y: y)
                    }
                }
            }
        }
        let ranked = votes.sorted { $0.value > $1.value }
        guard let best = ranked.first, let origin = origins[best.key] else { return nil }
        // A second place with the same number of votes, somewhere else, means no clear answer.
        if ranked.count > 1, ranked[1].value == best.value { return nil }
        let scale = CGFloat(best.key.scale) / 100
        return CGRect(
            x: origin.x, y: origin.y, width: viewport.visualWidth * scale, height: viewport.visualHeight * scale)
    }

    private static func normalized(_ text: String) -> String {
        text.split(whereSeparator: \.isWhitespace).joined(separator: " ").lowercased()
    }
}

// MARK: Records

extension FfiWebRect {
    init(_ rect: CGRect) {
        self.init(x: rect.origin.x, y: rect.origin.y, width: rect.width, height: rect.height)
    }
}

extension FfiWebPage {
    init(_ page: WebInspectorPage) {
        self.init(
            id: page.id, kind: page.kind.rawValue, title: page.title, url: page.url, appName: page.applicationName,
            bundleId: page.bundleIdentifier, inUse: page.isInUse)
    }
}

extension FfiWebEmpty {
    init(_ reason: WebInspectorEmptyReason) {
        switch reason {
        case .noApplications: self = .noApplications
        case .noInspectablePages(let applications): self = .noInspectablePages(apps: applications)
        }
    }
}

extension FfiWebListing {
    /// Apps with web views, and those that did not answer in time; helper processes and apps
    /// without pages are left out (an empty listing names the apps that are active instead).
    init(_ listing: WebInspectorListing) {
        let apps = listing.applications.compactMap { application -> FfiWebApp? in
            let pages = application.pages.filter { $0.kind == .page || $0.kind == .web }
            guard !pages.isEmpty || (application.listingTimedOut && !application.isHelperProcess) else { return nil }
            return FfiWebApp(
                name: application.name, bundleId: application.bundleIdentifier, foreground: application.isForeground,
                pages: pages.map(FfiWebPage.init), listingTimedOut: application.listingTimedOut)
        }
        self.init(apps: apps, empty: listing.emptyReason.map(FfiWebEmpty.init))
    }
}

extension FfiWebError {
    /// What the core says to an agent for each thing the inspector can throw.
    init(_ error: WebInspectorError) {
        switch error {
        case .serviceUnavailable(let reason):
            self = .ServiceUnavailable(message: reason.hasSuffix(".") ? reason : reason + ".")
        case .pageNotFound(let query): self = .PageNotFound(query: query, pages: [])
        case .elementNotFound(let selector): self = .ElementNotFound(selector: selector)
        case .timedOut(let what): self = .TimedOut(what: what)
        case .pageNotAnswering: self = .PageNotAnswering
        case .disconnected: self = .Disconnected
        case .pageClosed: self = .PageClosed
        case .unsupportedDevice(let message): self = .Unsupported(message: message)
        case .pageInUse: self = .Failed(message: error.localizedDescription)
        case .inspector, .javaScript, .malformedResponse:
            self = .Inspector(message: error.localizedDescription)
        }
    }
}
