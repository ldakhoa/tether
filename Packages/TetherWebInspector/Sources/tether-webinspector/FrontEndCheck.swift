import AppKit
import Foundation
import TetherWebInspector
import TetherWebInspectorWindows
import WebKit

/// Host actions for the check: nothing reaches the pasteboard, the browser, a panel or the screen.
@MainActor
final class SilentHostActions: WebInspectorHostActions {
    func copy(_ text: String) { print("front end asked to copy (ignored)") }
    func open(_ url: URL) { print("front end asked to open \(url) (ignored)") }
    func save(_ file: FrontEndSaveFile, in window: NSWindow?) { print("front end asked to save \(file.suggestedName) (ignored)") }
    func showMenu(_ menu: NSMenu, at point: NSPoint, in view: NSView) {}
    func beep() {}
}

/// `frontend`: opens the page's Web Inspector through the app's `WebInspectorWindows`, with no
/// window shown and no Dock icon (the front end runs in a web view off screen), and checks what it
/// shows: the document in Elements, the page's console message, and inspect mode on and off. With
/// `--pick x,y`, turns inspect mode on and clicks at that screen point as the mirror does: the
/// element there is highlighted on the device, then picked.
@MainActor
func frontEndCheck(_ service: WebInspectorClient, page: WebInspectorPage, parsed: Arguments) async throws {
    NSApplication.shared.setActivationPolicy(.prohibited)
    guard let files = FrontEndFiles.system() else { throw UsageError(description: FrontEndFiles.missingMessage) }
    let runtime = await SimulatorRuntimeInfo.runtime(of: page.device.udid)
    print("runtime iOS \(runtime.version ?? "?") (\(runtime.build ?? "?")); front end \(files.folder.path)")
    // The app's coordinator, with its windows never shown.
    let windows = WebInspectorWindows(
        service: service, files: files, actions: { SilentHostActions() },
        target: { _ in .iOSSimulator(version: runtime.version, build: runtime.build) }, showsWindows: false)
    windows.onInspectModeChange = { _, enabled in print("inspect mode \(enabled ? "on" : "off") (seen by the relay)") }
    let title = try await windows.inspect(page, deviceName: "TetherTest")
    print("window title: \(title)")
    guard let frontEnd = windows.inspector(for: page)?.frontEnd else { throw UsageError(description: "no inspector") }
    let timeout = Duration.seconds(try parsed.double("--timeout") ?? 20)

    func value(_ script: String) async -> Any? {
        try? await frontEnd.webView.callAsyncJavaScript(script, contentWorld: .page)
    }
    func check(_ what: String, within limit: Duration? = nil, _ condition: () async -> Bool) async -> Bool {
        let started = ContinuousClock.now
        let deadline = started + (limit ?? timeout)
        while ContinuousClock.now < deadline {
            if await condition() {
                print("ok   \(what) (\(ContinuousClock.now - started))")
                return true
            }
            try? await Task.sleep(for: .milliseconds(100))
        }
        print("FAIL \(what)")
        return false
    }

    var passed = await check("front end loaded with the page's target") { await value(FrontEndProbe.loaded) as? Bool == true }
    if parsed.flags.contains("--console-first") {
        // As an inspector that opens on Console (restored tab settings): Elements is not shown yet.
        print("showing Console first: \(await value("WI.showConsoleTab(); return WI.isShowingConsoleTab()") as? Bool == true)")
    }
    passed = await check("Elements has the document") {
        guard let url = await value(FrontEndProbe.documentURL) as? String else { return false }
        return url == page.url || url.hasPrefix(page.url)
    } && passed
    if let text = parsed.options["--element"] {
        passed = await check("Elements shows \(text)") { await value(FrontEndProbe.elementsShows(text)) as? Bool == true } && passed
    }
    if let text = parsed.options["--console"] {
        // The page logs through a session on the same service, which shares the channel's connection.
        if let trigger = parsed.options["--trigger"] {
            let session = try await service.attach(to: page)
            _ = try await session.evaluate(trigger)
            await session.close()
        }
        passed = await check("Console shows \(text)") { await value(FrontEndProbe.consoleShows(text)) as? Bool == true } && passed
    }

    if let script = parsed.options["--front-end-eval"] {
        print("front end eval: \(String(describing: await value(script)))")
        FileHandle.standardOutput.synchronizeFile()
        try? await Task.sleep(for: .seconds(3))
    }
    frontEnd.setInspectMode(true)
    passed = await check("inspect mode on in the front end") { await value(FrontEndProbe.inspectMode) as? Bool == true } && passed
    if let at = try parsed.numbers("--pick", count: 2, separator: ",") {
        // As a click in the mirror: a point on the screen, mapped into the page through the web
        // view's frame (here a full-width web view whose page starts --top points down).
        let top = try parsed.double("--top") ?? 62
        let point = CGPoint(x: at[0], y: at[1])
        let frame: WebInspectorWindows.ContentFrameLookup = { _, viewport in
            WebScreenMapping.fullWidthContentFrame(viewport: viewport, screenWidth: viewport.screenWidth, top: top)
        }
        _ = await value("WI.showElementsTab(); return true")
        let hovered = await windows.highlight(at: point, on: page.device, contentFrame: frame)
        print("hovered \(Int(at[0])),\(Int(at[1])): asked the page to highlight the element there: \(hovered?.result ?? "nothing")")
        if let box = hovered?.screenRect {
            print("highlighted element's box on screen (points): \(box.minX), \(box.minY), \(box.width) x \(box.height)")
        }
        if hovered?.isHighlighted != true || hovered?.screenRect == nil { passed = false }
        FileHandle.standardOutput.synchronizeFile()
        try? await Task.sleep(for: .seconds(3))
        let picked = await windows.pick(at: point, on: page.device, contentFrame: frame)
        passed = await check("a click at \(Int(at[0])),\(Int(at[1])) picked an element") {
            let selected = await value(FrontEndProbe.selectedNode) as? String
            return picked && !frontEnd.isInspectModeEnabled && selected != nil && selected != "body"
        } && passed
        print("selected \(await value(FrontEndProbe.selectedNode) as? String ?? "nothing")")
        passed = await check("inspect mode off on the page after the pick") {
            await value(FrontEndProbe.inspectMode) as? Bool == false
        } && passed
        if passed {
            let highlight = await value(FrontEndProbe.highlightSelectedNode) as? String ?? "?"
            print("asked the page to highlight the selected node: \(highlight)")
            FileHandle.standardOutput.synchronizeFile()
            if highlight != "highlighted" { passed = false }
            try? await Task.sleep(for: .seconds(3))
        }
    } else {
        frontEnd.setInspectMode(false)
        passed = await check("inspect mode off in the front end") { await value(FrontEndProbe.inspectMode) as? Bool == false } && passed
    }

    if parsed.flags.contains("--dump") {
        let console = "WI.showConsoleTab(); return WI.consoleContentView ? WI.consoleContentView.element.textContent.slice(0, 600) : 'no console view'"
        print("console text: \(await value(console) as? String ?? "?")")
        let elements = "WI.showElementsTab(); return WI.tabBrowser.selectedTabContentView.element.textContent.slice(0, 600)"
        print("elements text: \(await value(elements) as? String ?? "?")")
    }
    let errors = await value(FrontEndProbe.uncaughtErrors) as? Int ?? -1
    print("front end: \(frontEnd.sentCount) sent, \(frontEnd.receivedCount) received, \(errors) uncaught errors")
    windows.closeAll()
    try? await Task.sleep(for: .milliseconds(300))
    if !passed { throw UsageError(description: "the front end check failed") }
}
