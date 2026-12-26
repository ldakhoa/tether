import AppKit
import Foundation
import SwiftUI
import Testing
import TetherCore
import TetherCoreTesting
import TetherTheme
@testable import Tether

/// Renders the Advanced pane, login rows, Jev settings and removed devices for review.
/// The images are written only when `TETHER_SNAPSHOT_DIR` names a folder
/// (from `xcodebuild`, set `TEST_RUNNER_TETHER_SNAPSHOT_DIR`); otherwise the test only checks that
/// they render.
@MainActor
struct AppShellSnapshotTests {
    private static let folder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"].map {
        URL(filePath: $0, directoryHint: .isDirectory)
    }

    /// Light alone checks that a view renders; an export of review pictures has dark as well.
    private static var schemes: [ColorScheme] { folder == nil ? [.light] : [.light, .dark] }

    @Test func advancedPaneRenders() async throws {
        // A cache of its own, with something in it, and a warning the person turned off.
        let cache = FileManager.default.temporaryDirectory.appending(path: "AppShellSnapshot-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: cache.appending(path: "Sample-abc"), withIntermediateDirectories: true)
        try Data(repeating: 3, count: 2_400_000).write(to: cache.appending(path: "Sample-abc/product.o"))
        defer { try? FileManager.default.removeItem(at: cache) }
        let suite = "AppShellSnapshot-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.set(true, forKey: Preferences.suppressMoveToApplications)

        let model = AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: []), agentServer: FakeAgentServer(), approvals: ApprovalCenter(),
            buildCacheFolder: cache
        ))
        await model.buildCache.refresh()
        #expect(model.buildCache.size ?? 0 > 2_000_000)
        let pane = AdvancedSettingsPane(defaults: defaults).environment(model)
        for scheme in Self.schemes {
            try renderInWindow(pane, scheme: scheme, size: CGSize(width: 520, height: 470), name: "advanced-\(scheme.name)")
        }
    }

    @Test func jevSettingsRender() throws {
        let suite = "JevSettingsSnapshot-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        for enabled in Self.folder == nil ? [true] : [false, true] {
            defaults.set(enabled, forKey: Preferences.jevEnabled)
            let form = Form { JevSettingsSection() }.formStyle(.grouped).defaultAppStorage(defaults)
            for scheme in Self.schemes {
                try renderInWindow(form, scheme: scheme, size: CGSize(width: 520, height: 330),
                                   name: "jev-\(enabled ? "on" : "off")-\(scheme.name)")
            }
        }
    }

    @Test func loginRowsRender() throws {
        let cases: [(String, LoginItemStatus)] = [("off", .disabled), ("on", .enabled), ("needs-approval", .requiresApproval)]
        for (name, status) in cases where Self.folder != nil || status == .requiresApproval {
            let loginItem = LoginItemModel(service: FakeLoginItemService(status: status))
            let form = Form { LoginItemSection(loginItem: loginItem, refreshesOnAppear: false) }.formStyle(.grouped)
            for scheme in Self.schemes {
                try renderInWindow(form, scheme: scheme, size: CGSize(width: 520, height: status == .requiresApproval ? 190 : 120),
                                   name: "general-login-\(name)-\(scheme.name)")
            }
        }
    }

    @Test func removedDevicesRender() throws {
        let devices = DeviceListModel(registry: DeviceRegistry(backends: []), store: nil)
        devices.apply([
            DeviceDescriptor(id: "a", name: "iPhone 17 Pro", kind: .simulator, platform: .iOS, osVersion: "26.0",
                             modelName: "iPhone 17 Pro", state: .shutdown, backendID: "test"),
            DeviceDescriptor(id: "b", name: "Pixel 9", kind: .emulator, platform: .android, osVersion: "15",
                             modelName: "Pixel 9", state: .shutdown, backendID: "test"),
            DeviceDescriptor(id: "c", name: "iPad Air 13-inch (M3)", kind: .simulator, platform: .iPadOS, osVersion: "26.0",
                             modelName: "iPad Air", state: .shutdown, backendID: "test"),
        ])
        devices.hide("a")
        devices.hide("b")
        let form = Form { RemovedDevicesSection(devices: devices) }.formStyle(.grouped)
        let empty = Form { RemovedDevicesSection(devices: DeviceListModel(registry: DeviceRegistry(backends: []), store: nil)) }
            .formStyle(.grouped)
        for scheme in Self.schemes {
            try renderInWindow(form, scheme: scheme, size: CGSize(width: 520, height: 230), name: "removed-devices-\(scheme.name)")
            try renderInWindow(empty, scheme: scheme, size: CGSize(width: 520, height: 150), name: "removed-devices-empty-\(scheme.name)")
        }
    }

    /// A form is drawn by AppKit, which `ImageRenderer` leaves out: render a hosting view's layer
    /// instead, in a window that is never ordered in.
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
        guard let folder = Self.folder else { return }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try data.write(to: folder.appending(path: "\(name).png"))
    }
}

private extension ColorScheme {
    var name: String { self == .dark ? "dark" : "light" }
}
