import AppKit
import Foundation
import SwiftUI
import Testing
import TetherCore
import TetherTheme
@testable import Tether

/// Renders Settings ▸ Automation and the handoff banner's passcode entry, for review. The images
/// are written only when `TETHER_SNAPSHOT_DIR` names a folder (from `xcodebuild`, set
/// `TEST_RUNNER_TETHER_SNAPSHOT_DIR`); otherwise the tests only check that they render.
@MainActor
struct AutomationSnapshotTests {
    private static let folder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"].map {
        URL(filePath: $0, directoryHint: .isDirectory)
    }

    private func settings(saved: [(String, String)]) -> AutomationSettings {
        let store = InMemoryPasscodeStore()
        for (id, name) in saved {
            store.save(Passcode("2468")!, for: DeviceID(id), deviceName: name)
        }
        let center = HandoffCenter()
        let automation = DeviceAutomation(store: store, person: center, unlockers: { _ in nil })
        return AutomationSettings(automation: automation, handoffs: center, store: nil)
    }

    @Test func paneRendersLightAndDark() throws {
        let empty = settings(saved: [])
        let some = settings(saved: [("PIXEL", "Pixel 9 · Android 16"), ("PHONE", "Test iPhone")])
        some.setMode(.untilQuit)
        for (model, suffix, schemes) in [(empty, "empty", [ColorScheme.dark]), (some, "saved", [ColorScheme.light, .dark])] {
            for scheme in schemes {
                let name = scheme == .dark ? "dark" : "light"
                try renderInWindow(
                    AutomationSettingsForm(settings: model, devices: []),
                    scheme: scheme, size: CGSize(width: 620, height: 460), name: "automation-pane-\(suffix)-\(name)"
                )
            }
        }
    }

    @Test func bannerRendersTheChoice() throws {
        let item = HandoffCenter.Item(
            request: HandoffRequest(
                client: AgentClient(name: "Claude Code"), deviceID: "PIXEL", reason: .deviceLocked,
                message: "Pixel 9 is locked. Unlock it so the agent can go on."
            ),
            title: "Unlock needed", origin: .agent
        )
        let offers: [(HandoffAutomationOffer, String)] = [
            (HandoffAutomationOffer(hasSavedPasscode: true), "saved"),
            (HandoffAutomationOffer(hasSavedPasscode: false), "no-passcode"),
            (
                HandoffAutomationOffer(
                    hasSavedPasscode: false,
                    failure: "That passcode didn’t work. Check it, then enter it again."
                ),
                "wrong-passcode"
            ),
        ]
        for (offer, suffix) in offers {
            // The layout with the most in it, the failed one, is drawn in both schemes.
            for scheme in offer.failure == nil ? [ColorScheme.dark] : [.light, .dark] {
                let name = scheme == .dark ? "dark" : "light"
                let height: CGFloat = offer.hasSavedPasscode ? 200 : offer.failure == nil ? 240 : 270
                try renderBanner(
                    banner(item, offer: offer, height: height), scheme: scheme, size: CGSize(width: 560, height: height),
                    name: "automation-banner-\(suffix)-\(name)"
                )
            }
        }
    }

    private func banner(_ item: HandoffCenter.Item, offer: HandoffAutomationOffer, height: CGFloat) -> some View {
        ZStack(alignment: .top) {
            Color(nsColor: .windowBackgroundColor)
            RoundedRectangle(cornerRadius: 48, style: .continuous)
                .fill(Color.black)
                .frame(width: 300, height: height)
                .offset(y: 60)
            HandoffBanner(item: item, automation: offer) { _ in }
                .padding(.top, 12)
                .padding(.horizontal, 16)
        }
    }

    /// The banner: SwiftUI's renderer draws its glass but leaves a placeholder where an AppKit
    /// field is (the passcode field); AppKit's display cache draws the field but not the glass.
    /// The image is SwiftUI's, with the placeholder's rectangle taken from AppKit's.
    private func renderBanner(_ view: some View, scheme: ColorScheme, size: CGSize, name: String) throws {
        let themes = ThemeStore(storage: InMemoryThemeStorage())
        let root = view
            .tetherTheme(themes, tintsControls: false)
            .environment(\.colorScheme, scheme)
            .frame(width: size.width, height: size.height)
        let hosting = NSHostingView(rootView: root)
        hosting.frame = CGRect(origin: .zero, size: size)
        let appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        let window = NSWindow(contentRect: hosting.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = appearance
        window.contentView = hosting
        defer { window.contentView = nil }
        hosting.layoutSubtreeIfNeeded()
        RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.3))
        let cached = try #require(hosting.bitmapImageRepForCachingDisplay(in: hosting.bounds))
        appearance?.performAsCurrentDrawingAppearance { hosting.cacheDisplay(in: hosting.bounds, to: cached) }

        let renderer = ImageRenderer(content: root)
        renderer.scale = 2
        let image = NSBitmapImageRep(cgImage: try #require(renderer.cgImage))
        let ratio = Double(cached.pixelsWide) / Double(image.pixelsWide)
        // The placeholder is solid yellow.
        func isPlaceholder(_ x: Int, _ y: Int) -> Bool {
            guard let color = image.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) else { return false }
            return color.redComponent > 0.9 && (0.7...0.9).contains(color.greenComponent) && color.blueComponent < 0.15
        }
        var box: (minX: Int, minY: Int, maxX: Int, maxY: Int)?
        for y in stride(from: 0, to: image.pixelsHigh, by: 2) {
            for x in stride(from: 0, to: image.pixelsWide, by: 2) where isPlaceholder(x, y) {
                box = (min(box?.minX ?? x, x), min(box?.minY ?? y, y), max(box?.maxX ?? x, x), max(box?.maxY ?? y, y))
            }
        }
        if let box {
            for y in max(0, box.minY - 2)...min(image.pixelsHigh - 1, box.maxY + 2) {
                for x in max(0, box.minX - 2)...min(image.pixelsWide - 1, box.maxX + 2) {
                    if let color = cached.colorAt(x: Int(Double(x) * ratio), y: Int(Double(y) * ratio)) {
                        image.setColor(color, atX: x, y: y)
                    }
                }
            }
        }
        let data = try #require(image.representation(using: .png, properties: [:]))
        #expect(data.count > 1000)
        try save(data, as: name)
    }

    /// AppKit draws the form's controls, which `ImageRenderer` leaves out: render a hosting
    /// view's layer, in a window that is never ordered in.
    private func renderInWindow(_ view: some View, scheme: ColorScheme, size: CGSize, name: String) throws {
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
        try save(data, as: name)
    }

    private func save(_ data: Data, as name: String) throws {
        guard let folder = Self.folder else { return }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try data.write(to: folder.appending(path: "\(name).png"))
    }
}
