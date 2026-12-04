import AppKit
import Foundation
import SwiftUI
import Testing
import TetherCore
import TetherTheme
@testable import Tether

/// Renders the handoff banner and the Settings section with `ImageRenderer`, for review. The
/// images are written only when `TETHER_SNAPSHOT_DIR` names a folder (from `xcodebuild`, set
/// `TEST_RUNNER_TETHER_SNAPSHOT_DIR`); otherwise the test only checks that they render.
@MainActor
struct HandoffSnapshotTests {
    private static let folder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"].map {
        URL(filePath: $0, directoryHint: .isDirectory)
    }

    private static let shortItem = HandoffCenter.Item(
        request: HandoffRequest(
            client: AgentClient(name: "Claude Code"), deviceID: "A", reason: .authentication,
            message: "Approve the purchase of “Pro Monthly” with Face ID."
        ),
        title: "Face ID needed", origin: .agent
    )

    private static let longItem = HandoffCenter.Item(
        request: HandoffRequest(
            client: AgentClient(name: "Codex"), deviceID: "A", reason: .agentRequest,
            message: "Sign in to the staging account with the one-time code that was just sent to your phone, "
                + "accept the updated terms on the next screen, and stop at the home feed so I can check that "
                + "the onboarding banner no longer covers the first post. Leave the app open when you’re done."
        ),
        title: "Your turn", origin: .agent
    )

    @Test func bannerRendersLightAndDark() throws {
        // `ImageRenderer` leaves the glass out until a hosting view has drawn it once.
        try renderInWindow(banner(Self.shortItem, more: 0, height: 190), scheme: .light, size: CGSize(width: 560, height: 190), name: nil)
        for scheme in [ColorScheme.light, .dark] {
            let name = scheme == .dark ? "dark" : "light"
            try render(banner(Self.shortItem, more: 0, height: 190), scheme: scheme, size: CGSize(width: 560, height: 190), name: "banner-\(name)")
            try render(banner(Self.longItem, more: 1, height: 260), scheme: scheme, size: CGSize(width: 560, height: 260), name: "banner-long-\(name)")
        }
    }

    @Test func settingsSectionRenders() async throws {
        let monitor = DevicePromptMonitor(center: HandoffCenter(), store: nil) { _ in AsyncStream { $0.finish() } }
        for permission in [NotificationPermission.allowed, .denied] {
            let notifier = HandoffNotifier(center: FakeHandoffNotificationCenter(permission: permission))
            await notifier.refreshPermission()
            let form = Form {
                NeedsYouSettingsSection(monitor: monitor, notifier: notifier)
            }
            .formStyle(.grouped)
            let suffix = permission == .denied ? "-notifications-off" : ""
            for scheme in [ColorScheme.light, .dark] {
                let name = scheme == .dark ? "dark" : "light"
                try renderInWindow(form, scheme: scheme, size: CGSize(width: 520, height: 200), name: "settings\(suffix)-\(name)")
            }
        }
    }

    private func banner(_ item: HandoffCenter.Item, more: Int, height: CGFloat) -> some View {
        ZStack(alignment: .top) {
            // The mirror's canvas behind it, with the top of a device, no taller than the image.
            // (`clipped()` would hide the glass from `ImageRenderer`.)
            Color(nsColor: .windowBackgroundColor)
            RoundedRectangle(cornerRadius: 48, style: .continuous)
                .fill(Color.black)
                .frame(width: 300, height: height)
                .offset(y: 60)
            HandoffBanner(item: item, more: more) { _ in }
                .padding(.top, 12)
                .padding(.horizontal, 16)
        }
    }

    private func render(_ view: some View, scheme: ColorScheme, size: CGSize, name: String) throws {
        let themes = ThemeStore(storage: InMemoryThemeStorage())
        let root = view
            .tetherTheme(themes, tintsControls: false)
            .environment(\.colorScheme, scheme)
            .frame(width: size.width, height: size.height)
        // SwiftUI's own renderer, for shapes, text and materials.
        let renderer = ImageRenderer(content: root)
        renderer.scale = 2
        let image = try #require(renderer.nsImage)
        let rendered = try #require(png(image))
        #expect(rendered.count > 1000)
        try save(rendered, as: name)
    }

    /// A form is drawn by AppKit, which `ImageRenderer` leaves out: render a hosting view's layer
    /// instead, in a window that is never ordered in.
    private func renderInWindow(_ view: some View, scheme: ColorScheme, size: CGSize, name: String?) throws {
        let themes = ThemeStore(storage: InMemoryThemeStorage())
        let hosting = NSHostingView(rootView: view
            .tetherTheme(themes, tintsControls: false)
            .environment(\.colorScheme, scheme)
            .frame(width: size.width, height: size.height))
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

    private func png(_ image: NSImage) -> Data? {
        guard let tiff = image.tiffRepresentation, let rep = NSBitmapImageRep(data: tiff) else { return nil }
        return rep.representation(using: .png, properties: [:])
    }

    private func save(_ data: Data, as name: String) throws {
        guard let folder = Self.folder else { return }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try data.write(to: folder.appending(path: "\(name).png"))
    }
}
