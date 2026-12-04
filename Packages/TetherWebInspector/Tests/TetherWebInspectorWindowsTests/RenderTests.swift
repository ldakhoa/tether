import AppKit
import Foundation
import SwiftUI
import Testing
import TetherWebInspector
import TetherWebInspectorTesting
import WebKit

@testable import TetherWebInspectorWindows

/// Renders the windows to PNG files in light and dark, off screen, into the folder named by
/// TETHER_RENDER_DIR. Without it, nothing is rendered.
@MainActor @Suite(.serialized) struct RenderTests {
    var folder: URL? {
        ProcessInfo.processInfo.environment["TETHER_RENDER_DIR"].map { URL(fileURLWithPath: $0, isDirectory: true) }
    }

    /// A titled window that is never ordered in, with `view` as its content.
    func window(_ title: String, size: NSSize, content: NSView, dark: Bool) -> NSWindow {
        let window = NSWindow(
            contentRect: NSRect(origin: .zero, size: size), styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered, defer: false)
        window.title = title
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        window.contentView = content
        content.frame = NSRect(origin: .zero, size: size)
        window.layoutIfNeeded()
        content.layoutSubtreeIfNeeded()
        return window
    }

    /// The whole window, title bar included, with `overlay` drawn over the content area.
    func png(of window: NSWindow, overlay: NSImage? = nil) -> Data? {
        guard let frameView = window.contentView?.superview else { return nil }
        frameView.layoutSubtreeIfNeeded()
        guard let rep = frameView.bitmapImageRepForCachingDisplay(in: frameView.bounds) else { return nil }
        frameView.cacheDisplay(in: frameView.bounds, to: rep)
        if let overlay, let content = window.contentView {
            NSGraphicsContext.saveGraphicsState()
            NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
            let rect = content.convert(content.bounds, to: frameView)
            overlay.draw(in: rect)
            NSGraphicsContext.restoreGraphicsState()
        }
        return rep.representation(using: .png, properties: [:])
    }

    func listService() -> FakeWebInspectorService {
        let service = FakeWebInspectorService()
        service.add(
            WebInspectorApplication(
                identifier: "PID:20", bundleIdentifier: "com.apple.mobilesafari", name: "Safari",
                pages: [
                    WebInspectorPage(
                        device: simulator, applicationIdentifier: "", pageIdentifier: 1, kind: .page,
                        title: "Checkout", url: "https://shop.example/checkout", bundleIdentifier: nil, applicationName: nil),
                    WebInspectorPage(
                        device: simulator, applicationIdentifier: "", pageIdentifier: 2, kind: .page,
                        title: "WebKit Features in Safari", url: "https://webkit.org/blog/", bundleIdentifier: nil,
                        applicationName: nil),
                ]),
            on: simulator)
        service.addPage(
            on: simulator, bundleIdentifier: "dev.example.Journal", name: "Journal", title: "Today",
            url: "https://journal.example/app/today", processID: 30)
        return service
    }

    @Test func webViewsWindow() async throws {
        guard let folder else { return }
        for dark in [false, true] {
            for (name, service) in [("web-views", listService()), ("web-views-empty", FakeWebInspectorService())] {
                let model = WebViewsModel(
                    service: service, device: simulator, deviceName: "iPhone 17 Pro", isDeviceRunning: true)
                await model.refresh()
                if name == "web-views", case .list(let groups) = model.content {
                    model.openPageIDs = [groups[0].pages[0].id]
                }
                let host = NSHostingView(rootView: WebViewsView(model: model))
                let window = window("Web Views — iPhone 17 Pro", size: NSSize(width: 520, height: 380), content: host, dark: dark)
                try await Task.sleep(for: .milliseconds(300))
                let data = try #require(png(of: window))
                try data.write(to: folder.appending(path: "\(name)-\(dark ? "dark" : "light").png"))
            }
        }
    }

    @Test func inspectorWindow() async throws {
        guard let folder else { return }
        guard let files = FrontEndFiles.system() else { return }
        for dark in [false, true] {
            let page = fixturePage()
            let channel = ScriptedBackend.channel(for: page)
            let frontEnd = WebInspectorFrontEnd(
                files: files, channel: channel, target: .iOSSimulator(version: "27.0", build: "24A100"),
                actions: RecordingHostActions(), preferredLanguages: ["en"], keepsSettings: false)
            let size = NSSize(width: 1100, height: 640)
            let window = window("Checkout — iPhone 17 Pro", size: size, content: frontEnd.webView, dark: dark)
            frontEnd.start()
            try await waitUntil("the front end") { await evaluate(frontEnd.webView, FrontEndProbe.loaded) as? Bool == true }
            try await waitUntil("the document") {
                await evaluate(frontEnd.webView, FrontEndProbe.elementsShows("target")) as? Bool == true
            }
            try await Task.sleep(for: .milliseconds(800))
            let configuration = WKSnapshotConfiguration()
            configuration.afterScreenUpdates = true
            let snapshot = try await frontEnd.webView.takeSnapshot(configuration: configuration)
            let data = try #require(png(of: window, overlay: snapshot))
            try data.write(to: folder.appending(path: "web-inspector-\(dark ? "dark" : "light").png"))
            await frontEnd.close()
        }
    }
}
