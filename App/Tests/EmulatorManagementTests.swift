import AppKit
import Foundation
import SwiftUI
import Testing
import TetherCore
import TetherCoreTesting
import TetherTheme
@testable import Tether

/// The sidebar's items for managing an Android emulator, on fake devices. Nothing is shown in
/// Finder and no emulator is touched: the fake backend only records what it was asked.
@MainActor
struct EmulatorManagementTests {
    private static func device(_ id: String, kind: DeviceKind, platform: DevicePlatform = .iOS, state: DeviceState = .shutdown) -> DeviceDescriptor {
        DeviceDescriptor(
            id: DeviceID(id), name: "Test \(id)", kind: kind, platform: platform, osVersion: "15",
            modelName: "Model", state: state, backendID: "fake"
        )
    }

    private func model() async -> (AppModel, FakeBackend) {
        let backend = FakeBackend(devices: [
            Self.device("EMU", kind: .emulator, platform: .android),
            Self.device("RUNNING", kind: .emulator, platform: .android, state: .booted),
            Self.device("SIM", kind: .simulator),
            Self.device("PHONE", kind: .physical, state: .booted),
        ])
        let model = AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: [backend]), agentServer: FakeAgentServer(), approvals: ApprovalCenter()
        ))
        await model.devices.reload()
        await model.devices.loadCatalogs()
        return (model, backend)
    }

    private func eventually(_ condition: () -> Bool) async throws {
        for _ in 0..<200 where !condition() {
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    @Test func showInFinderIsOfferedForEmulatorsAndRevealsTheirFolder() async throws {
        let (model, backend) = await model()
        let devices = model.devices
        func offered(_ id: String) throws -> Bool { devices.offersShowInFinder(try #require(devices.device(DeviceID(id)))) }
        #expect(try offered("EMU"))
        #expect(try offered("RUNNING"))
        #expect(try !offered("SIM"))
        #expect(try !offered("PHONE"))

        var revealed: [URL] = []
        devices.revealInFinder = { revealed.append($0) }
        let folder = URL(filePath: "/Users/someone/.android/avd/Test_EMU.avd", directoryHint: .isDirectory)
        backend.setFolder(folder, for: "EMU")
        devices.showInFinder("EMU")
        try await eventually { !revealed.isEmpty }
        #expect(revealed == [folder])
        #expect(devices.errorMessage == nil)

        // An emulator whose files Tether cannot find says so instead.
        devices.showInFinder("RUNNING")
        try await eventually { devices.errorMessage != nil }
        #expect(devices.errorMessage?.contains("Test RUNNING") == true)
        #expect(revealed.count == 1)
    }

    @Test func coldBootIsOfferedForAndroidEmulatorsAndBootsWithoutTheSavedState() async throws {
        let (model, backend) = await model()
        let devices = model.devices
        func offered(_ id: String) throws -> Bool { devices.isManagedEmulator(try #require(devices.device(DeviceID(id)))) }
        #expect(try offered("EMU"))
        #expect(try !offered("SIM"))
        #expect(try !offered("PHONE"))

        devices.coldBoot("EMU")
        try await eventually { backend.bootOptions["EMU"] != nil }
        #expect(backend.bootOptions["EMU"]?.coldBoot == true)
        devices.boot("SIM")
        try await eventually { backend.bootOptions["SIM"] != nil }
        #expect(backend.bootOptions["SIM"]?.coldBoot == false)
    }

    @Test func wipeDataIsOfferedForAStoppedEmulatorAndErasesIt() async throws {
        let (model, backend) = await model()
        let devices = model.devices
        devices.wipeData("EMU")
        try await eventually { !backend.wiped.isEmpty }
        #expect(backend.wiped == ["EMU"])
        #expect(devices.errorMessage == nil)
        // A running emulator is refused, and the sidebar says so.
        devices.wipeData("RUNNING")
        try await eventually { devices.errorMessage != nil }
        #expect(devices.errorMessage?.hasPrefix("Could not wipe the emulator") == true)
        #expect(backend.wiped == ["EMU"])
    }

    @Test func duplicateAndEraseUseTheSelectedSimulatorAndLeavePhysicalDevicesAlone() async throws {
        let (model, backend) = await model()
        let devices = model.devices
        #expect(await devices.duplicateDevice("SIM", name: "Test Copy") { _ in } == nil)
        let copy = try #require(devices.selection.flatMap { devices.device($0) })
        #expect(copy.kind == .simulator && copy.name == "Test Copy" && copy.state == .shutdown)
        #expect(copy.id != "SIM")
        #expect(await devices.duplicateDevice("PHONE", name: "Unsupported") { _ in } != nil)
        devices.wipeData("PHONE")
        devices.wipeData("SIM")
        try await eventually { !backend.wiped.isEmpty }
        #expect(backend.wiped == ["SIM"])
        #expect(devices.errorMessage == nil)
    }

    @Test func theWipeConfirmationNamesTheEmulatorAndSaysWhatIsLost() {
        #expect(WipeDataPrompt.title(for: "Test Pixel") == "Wipe the data of “Test Pixel”?")
        let message = WipeDataPrompt.message(for: "Test Pixel")
        #expect(message.contains("“Test Pixel”"))
        #expect(message.contains("Every app and all the data"))
        #expect(message.contains("can’t be undone"))
        #expect(WipeDataPrompt.buttonTitle == "Wipe Data")
    }

    /// The sidebar's context menu for a stopped and a running emulator, laid out as a column of
    /// buttons: a real menu cannot be drawn offscreen, so this shows which items appear and which
    /// are enabled, not the menu's own look. The images are written only when `TETHER_SNAPSHOT_DIR`
    /// names a folder (from `xcodebuild`, set `TEST_RUNNER_TETHER_SNAPSHOT_DIR`).
    @Test func theEmulatorMenuItemsRender() async throws {
        let (model, _) = await model()
        for id in ["EMU", "RUNNING"] {
            let device = try #require(model.devices.device(DeviceID(id)))
            let menu = VStack(alignment: .leading, spacing: 6) {
                DeviceContextMenu(
                    device: device, renaming: .constant(nil), newName: .constant(""), deleting: .constant(nil),
                    shuttingDown: .constant(nil), unpairing: .constant(nil), wiping: .constant(nil)
                )
            }
            .buttonStyle(.borderless)
            .padding(12)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(.background)
            .environment(model)
            for scheme in [ColorScheme.light, .dark] {
                try renderInWindow(menu, scheme: scheme, size: CGSize(width: 240, height: 420), name: "emulator-menu-\(id.lowercased())-\(scheme == .dark ? "dark" : "light")")
            }
        }
    }

    private static let folder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"].map {
        URL(filePath: $0, directoryHint: .isDirectory)
    }

    /// Renders a hosting view's layer in a window that is never ordered in.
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
        if let folder = Self.folder {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try data.write(to: folder.appending(path: "\(name).png"))
        }
    }
}
