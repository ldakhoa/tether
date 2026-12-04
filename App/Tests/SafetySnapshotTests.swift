import AppKit
import Foundation
import SwiftUI
import Testing
import TetherCore
import TetherTheme
@testable import Tether

/// Renders the approval panel and the Safety section of Settings for review. The images are
/// written only when `TETHER_SNAPSHOT_DIR` names a folder (from `xcodebuild`, set
/// `TEST_RUNNER_TETHER_SNAPSHOT_DIR`); otherwise the tests only check that they render.
@MainActor
struct SafetySnapshotTests {
    private static let folder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"].map {
        URL(filePath: $0, directoryHint: .isDirectory)
    }

    // MARK: The approval panel

    @Test func approvalPanelRenders() async throws {
        let install = ApprovalRequest(
            client: AgentClient(name: "Codex"), tool: "install_app",
            title: "Install Notes.app on iPhone 17?", detail: "/Users/me/Builds/Notes.app"
        )
        let uninstall = ApprovalRequest(
            client: AgentClient(name: "Codex"), tool: "uninstall_app",
            title: "Uninstall Notes from iPhone 17?", detail: "Its data on the device is erased.",
            erasesData: true
        )
        for (request, label) in [(install, "approval"), (uninstall, "approval-erases-data")] {
            let center = ApprovalCenter(policy: ApprovalPolicy())
            let waiting = Task { await center.decide(request) }
            while center.pendingCount < 1 { await Task.yield() }
            let view = ApprovalView(center: center, deviceName: { _ in "iPhone 17" })
            for scheme in [ColorScheme.light, .dark] {
                let name = scheme == .dark ? "dark" : "light"
                try renderInWindow(view, scheme: scheme, size: CGSize(width: 460, height: 190), name: "\(label)-\(name)")
            }
            center.resolveCurrent(with: .deny)
            #expect(await waiting.value == .deny)
        }
    }

    // MARK: The Safety section

    @Test func safetySectionRenders() throws {
        let pairs = [
            ("Codex", "install_app"), ("Codex", "open_url"), ("Claude Code", "network_start"),
        ]
        let cases: [(label: String, asks: Bool, entries: Bool)] = [
            ("safety-on", true, false),
            ("safety-on-with-entries", true, true),
            ("safety-off", false, true),
        ]
        for item in cases {
            let policy = ApprovalPolicy()
            if item.entries {
                for (client, tool) in pairs {
                    policy.alwaysAllow(ApprovalRequest(client: AgentClient(name: client), tool: tool, title: "?"))
                }
            }
            policy.setAsksBeforeRiskyActions(item.asks)
            let form = Form { SafetySettingsSection(policy: policy) }.formStyle(.grouped)
            for scheme in [ColorScheme.light, .dark] {
                let name = scheme == .dark ? "dark" : "light"
                try renderInWindow(form, scheme: scheme, size: CGSize(width: 560, height: 420), name: "\(item.label)-\(name)")
            }
        }
    }

    // MARK: Rendering

    /// A form is drawn by AppKit, which `ImageRenderer` leaves out: render a hosting view's layer
    /// instead, in a window that is never ordered in.
    private func renderInWindow(_ view: some View, scheme: ColorScheme, size: CGSize, name: String?) throws {
        let themes = ThemeStore(storage: InMemoryThemeStorage())
        let hosting = NSHostingView(rootView: view
            .tetherTheme(themes, tintsControls: false)
            .environment(\.colorScheme, scheme)
            .frame(width: size.width, height: size.height)
            // Explicit, because a system colour would follow the Mac's own appearance, not `scheme`.
            .background(scheme == .dark ? Color(white: 0.12) : Color(white: 0.94)))
        hosting.frame = CGRect(origin: .zero, size: size)
        hosting.wantsLayer = true
        let appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        let window = NSWindow(contentRect: hosting.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = appearance
        window.contentView = hosting
        defer { window.contentView = nil }
        hosting.layoutSubtreeIfNeeded()
        RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.3))
        hosting.layoutSubtreeIfNeeded()
        hosting.displayIfNeeded()
        let layer = try #require(hosting.layer)
        let bitmap = try #require(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(size.width * 2), pixelsHigh: Int(size.height * 2),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
        ))
        let context = try #require(NSGraphicsContext(bitmapImageRep: bitmap)).cgContext
        context.scaleBy(x: 2, y: 2)
        if hosting.isFlipped {
            context.translateBy(x: 0, y: size.height)
            context.scaleBy(x: 1, y: -1)
        }
        appearance?.performAsCurrentDrawingAppearance { layer.render(in: context) }
        let data = try #require(bitmap.representation(using: .png, properties: [:]))
        #expect(data.count > 1000)
        if let name { try save(data, as: name) }
    }

    private func save(_ data: Data, as name: String) throws {
        guard let folder = Self.folder else { return }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try data.write(to: folder.appending(path: "\(name).png"))
    }
}
