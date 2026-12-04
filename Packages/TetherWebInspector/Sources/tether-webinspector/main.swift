import CoreGraphics
import Foundation
import TetherWebInspector

let usage = """
    usage: tether-webinspector <command> [options]

    Inspects web content in a booted simulator: Safari tabs and the web views of apps that allow it.

    Commands:
      list                          List inspectable apps and pages.
      eval <expression>             Evaluate JavaScript in the page and print the result.
      dom [--depth N]               Print the document tree (default depth 4; -1 for all).
      query <selector> [--html]     Print each matching element: node id, name, attributes, text,
                                    rectangle (CSS px, viewport coordinates). --html adds outer HTML.
      rect <selector> [--frame x,y,w,h | --full-width --top N]
                                    Print the first match's rectangle and, given where the page sits
                                    on screen, its screen rectangle and tap point in points.
                                    --frame is the web view's frame on screen; --full-width means a
                                    web view spanning the screen's width whose page starts N points
                                    from the top (Safari on iPhone 17: 62).
      console [--seconds N] [--trigger <expression>]
                                    Print console messages while attached for N seconds (default 3),
                                    after evaluating the trigger expression, if given.
      reload [--ignore-cache]       Reload the page and wait for it to load.
      navigate <url>                Navigate the page to url and wait for it to load.
      viewport                      Print the page's viewport.
      frontend [--element <text>] [--console <text> [--trigger <expression>]] [--pick x,y [--top N]]
               [--console-first]
                                    Load the system's Web Inspector front end off screen on the
                                    page and check it: the document in Elements, the console
                                    message, inspect mode on and off, or a click at screen point
                                    x,y picking an element (a full-width web view N points down).
                                    --console-first shows Console before Elements is checked.
      two-sessions                  Attach a second session to the page while one is attached, from
                                    this client and from another, and report what the page answers.

    Options:
      --udid <udid>                 The simulator (default: the first of $TETHER_SIM_UDIDS).
      --page <query>                The page: an id from `list` (PID:…/N), a page number, a bundle id
                                    (its first page) or `safari`. Default: the first web view.
      --record <dir>                Write every raw message (binary property list) to dir, numbered.
      --timeout <seconds>           Per-command timeout (default 10).
    """

struct UsageError: Error, CustomStringConvertible {
    var description: String
}

struct Arguments {
    var positional: [String] = []
    var options: [String: String] = [:]
    var flags: Set<String> = []

    static let valued: Set<String> = [
        "--udid", "--page", "--record", "--timeout", "--depth", "--frame", "--top", "--seconds", "--trigger",
        "--element", "--console", "--pick", "--front-end-eval",
    ]

    init(_ arguments: [String]) throws {
        var iterator = arguments.makeIterator()
        while let argument = iterator.next() {
            if Self.valued.contains(argument) {
                guard let value = iterator.next() else { throw UsageError(description: "\(argument) needs a value") }
                options[argument] = value
            } else if argument.hasPrefix("--") {
                flags.insert(argument)
            } else {
                positional.append(argument)
            }
        }
    }

    func double(_ name: String) throws -> Double? {
        guard let text = options[name] else { return nil }
        guard let value = Double(text) else { throw UsageError(description: "\(name) takes a number") }
        return value
    }

    func numbers(_ name: String, count: Int, separator: Character) throws -> [Double]? {
        guard let text = options[name] else { return nil }
        let values = text.split(separator: separator).compactMap { Double($0.trimmingCharacters(in: .whitespaces)) }
        guard values.count == count else { throw UsageError(description: "\(name) takes \(count) numbers") }
        return values
    }
}

/// Writes raw messages to a directory as `0001-out.plist`, `0002-in.plist`…
final class Recorder: Sendable {
    let directory: URL
    private let counter = Counter()

    final class Counter: @unchecked Sendable {
        private let lock = NSLock()
        private var value = 0
        func next() -> Int {
            lock.lock()
            defer { lock.unlock() }
            value += 1
            return value
        }
    }

    init(directory: URL) throws {
        self.directory = directory
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    }

    func record(_ direction: String, _ data: Data) {
        let name = String(format: "%04d-%@.plist", counter.next(), direction)
        try? data.write(to: directory.appendingPathComponent(name))
    }
}

func format(_ rect: CGRect) -> String {
    func number(_ value: CGFloat) -> String {
        value.rounded() == value ? String(Int(value)) : String(format: "%.1f", Double(value))
    }
    return "\(number(rect.minX)),\(number(rect.minY)) \(number(rect.width))×\(number(rect.height))"
}

func describe(_ viewport: WebViewport) -> String {
    "inner \(viewport.innerWidth)×\(viewport.innerHeight), scroll \(viewport.scrollX),\(viewport.scrollY), "
        + "visual \(viewport.visualOffsetX),\(viewport.visualOffsetY) \(viewport.visualWidth)×\(viewport.visualHeight) "
        + "scale \(viewport.visualScale), dpr \(viewport.devicePixelRatio), screen \(viewport.screenWidth)×\(viewport.screenHeight)"
}

func printTree(_ node: WebDOMNode, indent: Int = 0) {
    let pad = String(repeating: "  ", count: indent)
    switch node.nodeType {
    case 3:
        let text = node.nodeValue.trimmingCharacters(in: .whitespacesAndNewlines)
        if !text.isEmpty { print("\(pad)\"\(text.prefix(80))\"") }
    case 1:
        let attributes = node.attributes.map { " \($0.name)=\"\($0.value)\"" }.joined()
        let more = node.children.isEmpty && node.childCount > 0 ? " …\(node.childCount)" : ""
        print("\(pad)<\(node.localName)\(attributes)> [\(node.nodeID)]\(more)")
    default:
        print("\(pad)\(node.nodeName) [\(node.nodeID)]")
    }
    for child in node.children { printTree(child, indent: indent + 1) }
}

func run() async throws {
    var arguments = Array(CommandLine.arguments.dropFirst())
    guard let command = arguments.first, !["-h", "--help", "help"].contains(command) else {
        print(usage)
        return
    }
    arguments.removeFirst()
    let parsed = try Arguments(arguments)
    guard
        let udid = parsed.options["--udid"]
            ?? ProcessInfo.processInfo.environment["TETHER_SIM_UDIDS"]?.split(separator: ",").first.map(String.init)
    else { throw UsageError(description: "name a simulator with --udid") }
    let device = WebInspectorDevice(simulator: udid)

    var options = WebInspectorClient.Options()
    if let seconds = try parsed.double("--timeout") { options.commandTimeout = .milliseconds(Int(seconds * 1000)) }
    if let directory = parsed.options["--record"] {
        let recorder = try Recorder(directory: URL(fileURLWithPath: directory))
        options.recorder = { direction, data in recorder.record(direction, data) }
    }
    let service = WebInspectorClient(options: options)

    let listing = try await service.listing(on: device)
    if command == "list" {
        printListing(listing)
        return
    }

    let page: WebInspectorPage
    switch parsed.options["--page"] {
    case nil:
        guard let first = listing.webViews.first else {
            throw UsageError(description: listing.emptyReason?.description ?? "No web view to inspect.")
        }
        page = first
    case "safari"?:
        guard let first = listing.webViews.first(where: \.isSafari) else {
            throw UsageError(description: "Safari shows no inspectable page.")
        }
        page = first
    case let query?:
        guard let found = listing.page(query) else { throw WebInspectorError.pageNotFound(query) }
        page = found
    }

    if command == "frontend" {
        try await frontEndCheck(service, page: page, parsed: parsed)
        return
    }

    if command == "two-sessions" {
        try await twoSessions(service, page: page, device: device)
        return
    }

    let session = try await service.attach(to: page)
    print("page \(page.id) \(page.bundleIdentifier ?? "?") \"\(page.title)\" \(page.url)")
    do {
        try await perform(command, parsed, on: session)
    } catch {
        await session.close()
        throw error
    }
    await session.close()
}

func printListing(_ listing: WebInspectorListing) {
    for application in listing.applications {
        var traits: [String] = []
        if application.isProxy { traits.append("proxy of \(application.hostIdentifier ?? "?")") }
        traits.append(["background", "active", "foreground"][max(0, min(2, application.activeState))])
        if application.listingTimedOut { traits.append("did not list its pages") }
        let suffix = traits.isEmpty ? "" : " (\(traits.joined(separator: ", ")))"
        print("app \(application.identifier) \(application.bundleIdentifier ?? "?") \"\(application.name ?? "")\"\(suffix)")
        for page in application.pages {
            print("  page \(page.id) \(page.kind.rawValue)\(page.isInUse ? " in-use" : "") \"\(page.title)\" \(page.url)")
        }
    }
    if let reason = listing.emptyReason { print("empty: \(reason)") }
}

func perform(_ command: String, _ parsed: Arguments, on session: any WebPageSession) async throws {
    switch command {
    case "eval":
        guard let expression = parsed.positional.first else { throw UsageError(description: "eval needs an expression") }
        let result = try await session.evaluate(expression)
        print("\(result.wasThrown ? "threw" : "result") \(result.type)\(result.subtype.map { "/\($0)" } ?? ""): \(result.text)")
    case "dom":
        let depth = Int(try parsed.double("--depth") ?? 4)
        printTree(try await session.document(depth: depth))
    case "query":
        guard let selector = parsed.positional.first else { throw UsageError(description: "query needs a selector") }
        let ids = try await session.querySelectorAll(selector)
        print("matches \(ids.count) for \(selector)")
        for id in ids {
            let element = try await session.element(nodeID: id)
            let attributes = element.attributes.map { "\($0.name)=\"\($0.value)\"" }.joined(separator: " ")
            print("element [\(id)] \(element.nodeName) \(attributes) rect \(format(element.rect.rect)) text \"\(element.text)\"")
            if parsed.flags.contains("--html") { print(try await session.outerHTML(nodeID: id)) }
        }
    case "rect":
        guard let selector = parsed.positional.first else { throw UsageError(description: "rect needs a selector") }
        let element = try await session.element(matching: selector)
        let rect = element.rect
        print("rect \(selector) viewport \(format(rect.rect)) document \(format(rect.documentRect))")
        print("viewport \(describe(rect.viewport))")
        var frame: CGRect?
        if let values = try parsed.numbers("--frame", count: 4, separator: ",") {
            frame = CGRect(x: values[0], y: values[1], width: values[2], height: values[3])
        } else if parsed.flags.contains("--full-width") {
            guard let top = try parsed.double("--top") else { throw UsageError(description: "--full-width needs --top") }
            frame = WebScreenMapping.fullWidthContentFrame(
                viewport: rect.viewport, screenWidth: rect.viewport.screenWidth, top: top)
        }
        if let frame {
            let screenRect = WebScreenMapping.screenRect(of: rect, contentFrame: frame)
            let tap = WebScreenMapping.tapPoint(of: rect, contentFrame: frame)
            print("screen \(format(screenRect)) in content frame \(format(frame))")
            print("tap \(tap.map { "\(Int($0.x.rounded())),\(Int($0.y.rounded()))" } ?? "none (scrolled out of view)")")
        }
    case "console":
        let seconds = try parsed.double("--seconds") ?? 3
        let stream = session.consoleStream()
        for message in session.consoleMessages() { printConsole(message, replayed: true) }
        if let trigger = parsed.options["--trigger"] { _ = try await session.evaluate(trigger) }
        let collector = Task {
            for await message in stream { printConsole(message, replayed: false) }
        }
        try await Task.sleep(for: .milliseconds(Int(seconds * 1000)))
        collector.cancel()
    case "reload":
        try await session.reload(ignoringCache: parsed.flags.contains("--ignore-cache"))
        try await Task.sleep(for: .milliseconds(300))
        let loaded = try await session.waitUntilLoaded()
        print("loaded \(loaded.url) \"\(loaded.title)\"")
    case "navigate":
        guard let url = parsed.positional.first else { throw UsageError(description: "navigate needs a url") }
        try await session.navigate(to: url)
        let loaded = try await session.waitUntilLoaded(urlPrefix: url)
        print("loaded \(loaded.url) \"\(loaded.title)\"")
    case "viewport":
        print("viewport \(describe(try await session.viewport()))")
    default:
        throw UsageError(description: "unknown command \(command)\n\n\(usage)")
    }
}

/// Attaches two sessions to one page, as a second inspector would, and reports which of them the
/// page answers before, during and after the overlap.
func twoSessions(_ service: WebInspectorClient, page: WebInspectorPage, device: WebInspectorDevice) async throws {
    func probe(_ label: String, _ session: any WebPageSession) async {
        let started = ContinuousClock.now
        do {
            let result = try await session.evaluate("6 * 7")
            print("\(label): answered \(result.text) in \(ContinuousClock.now - started)")
        } catch {
            print("\(label): \((error as? LocalizedError)?.errorDescription ?? "\(error)")")
        }
    }
    func inUse() async {
        let listing = try? await service.listing(on: device)
        let found = listing?.pages.first { $0.id == page.id }
        print("listing: \(found.map { $0.isInUse ? "in use" : "not in use" } ?? "page gone")")
    }
    let first = try await service.attach(to: page)
    await probe("first alone", first)
    await inUse()
    do {
        let second = try await service.attach(to: page)
        print("second attached (same service: shares the first one's connection)")
        await probe("second", second)
        await probe("first while second attached", first)
        await second.close()
        print("second closed")
    } catch {
        print("second: \((error as? LocalizedError)?.errorDescription ?? "\(error)")")
    }
    // Another client is what Safari's Web Inspector, or another app, is to this one.
    do {
        let other = try await WebInspectorClient().attach(to: page)
        print("another client attached")
        await probe("another client", other)
        await other.close()
    } catch {
        print("another client: \((error as? LocalizedError)?.errorDescription ?? "\(error)")")
    }
    await probe("first after the second", first)
    await inUse()
    await first.close()
    await inUse()
    let third = try await service.attach(to: page)
    await probe("a new session after both", third)
    await third.close()
}

func printConsole(_ message: WebConsoleMessage, replayed: Bool) {
    let location = message.url.map { " (\(($0 as NSString).lastPathComponent):\(message.line ?? 0))" } ?? ""
    print("console\(replayed ? " (earlier)" : "") \(message.level) \(message.source): \(message.text)\(location)")
}

do {
    try await run()
} catch {
    let text = (error as? LocalizedError)?.errorDescription ?? String(describing: error)
    FileHandle.standardError.write(Data("tether-webinspector: \(text)\n".utf8))
    exit(1)
}
