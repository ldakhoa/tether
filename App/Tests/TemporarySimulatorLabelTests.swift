import AppKit
import Foundation
import SwiftUI
import Testing
import TetherCore
import TetherCoreTesting
import TetherTheme
@testable import Tether

/// The label a temporary simulator carries in the sidebar and the Info tab. The images are
/// written only when `TETHER_SNAPSHOT_DIR` names a folder (from `xcodebuild`, set
/// `TEST_RUNNER_TETHER_SNAPSHOT_DIR`); otherwise the tests only check that they render.
@MainActor
struct TemporarySimulatorLabelTests {
    private static let folder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"].map {
        URL(filePath: $0, directoryHint: .isDirectory)
    }

    private static func simulator(
        _ name: String, kind: DeviceKind = .simulator, temporary: Bool = false, state: DeviceState = .booted
    ) -> DeviceDescriptor {
        var device = DeviceDescriptor(
            id: DeviceID("id-\(name)"), name: name, kind: kind, platform: .iOS, osVersion: "26.3", modelName: "iPhone 17 Pro",
            state: state, backendID: "test")
        device.isTemporary = temporary
        return device
    }

    // MARK: Words

    @Test func aTemporarySimulatorSaysSoInTheSidebarAndTheInfoTab() {
        let temporary = Self.simulator("tether-run-123", temporary: true)
        #expect(temporary.sidebarSubtitle == "Temporary Simulator")
        #expect(temporary.connectionName == "Temporary Simulator")
    }

    @Test func otherDevicesKeepTheirKindAsTheLabel() {
        let plain = Self.simulator("iPhone 17")
        #expect(plain.sidebarSubtitle == "Simulator")
        #expect(plain.connectionName == "Simulator")

        let physical = DeviceDescriptor(
            id: "phone", name: "Person's iPhone", kind: .physical, platform: .iOS, osVersion: "26.3", modelName: "iPhone 17",
            state: .booted, backendID: "test", connection: .usb)
        #expect(physical.sidebarSubtitle == "iPhone 17")
        #expect(physical.connectionName == "USB")

        // Only a simulator can be temporary: the flag changes nothing on an emulator.
        let emulator = Self.simulator("Pixel 9", kind: .emulator, temporary: true)
        #expect(emulator.sidebarSubtitle == "Android Emulator")
        #expect(emulator.connectionName == "Emulator")
    }

    // MARK: Pictures

    private func model() -> AppModel {
        AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: []), agentServer: FakeAgentServer(), approvals: ApprovalCenter()))
    }

    @Test func theSidebarRowRenders() throws {
        let model = model()
        let rows = VStack(alignment: .leading, spacing: 4) {
            DeviceRow(device: Self.simulator("iPhone 17 Pro"))
            DeviceRow(device: Self.simulator("tether-run-4821", temporary: true))
            DeviceRow(device: Self.simulator("tether-run-4822", temporary: true, state: .shutdown))
        }
        .padding(8)
        .environment(model)
        for scheme in [ColorScheme.light, .dark] {
            try render(rows, scheme: scheme, size: CGSize(width: 300, height: 190), name: "temporary-simulator-sidebar-\(scheme.name)")
        }
    }

    /// The device list's rows in each state, and a selected one, as Device Hub draws them.
    @Test func theDeviceRowsRender() throws {
        let model = model()
        let tablet = DeviceDescriptor(
            id: "id-ipad", name: "iPad Pro 13-inch (M5)", kind: .simulator, platform: .iPadOS, osVersion: "26.3",
            modelName: "iPad Pro 13-inch (M5)", state: .shutdown, backendID: "test")
        let phone = DeviceDescriptor(
            id: "id-phone", name: "Test iPhone", kind: .physical, platform: .iOS, osVersion: "27.2", modelName: "iPhone 18 Pro",
            state: .booted, backendID: "test", connection: .usb)
        let emulator = DeviceDescriptor(
            id: "id-pixel", name: "Pixel 9", kind: .emulator, platform: .android, osVersion: "15", modelName: "Pixel 9",
            state: .shutdown, backendID: "test")
        let duo = DeviceDescriptor(
            id: "id-duo", name: "iPhone Duo", kind: .simulator, platform: .iOS, osVersion: "27.1",
            modelName: "iPhone Duo", state: .booted, backendID: "test")
        let closedDuo = DeviceDescriptor(
            id: "id-duo-off", name: "iPhone Duo", kind: .simulator, platform: .iOS, osVersion: "27.1",
            modelName: "iPhone Duo", state: .shutdown, backendID: "test")
        let homeButton = DeviceDescriptor(
            id: "id-se", name: "iPhone SE (3rd generation)", kind: .simulator, platform: .iOS, osVersion: "17.2",
            modelName: "iPhone SE (3rd generation)", state: .shutdown, backendID: "test")
        let rows = VStack(alignment: .leading, spacing: 4) {
            DeviceRow(device: Self.simulator("iPhone 17 Pro"))
                .padding(.horizontal, 8)
                .background(Color.accentColor, in: .rect(cornerRadius: 8))
                .environment(\.backgroundProminence, .increased)
            DeviceRow(device: Self.simulator("iPhone 17", state: .shutdown)).padding(.horizontal, 8)
            // Selected while shut down: the dim outline must still show on the light tile.
            DeviceRow(device: Self.simulator("iPhone 16e", state: .shutdown))
                .padding(.horizontal, 8)
                .background(Color.accentColor, in: .rect(cornerRadius: 8))
                .environment(\.backgroundProminence, .increased)
            DeviceRow(device: tablet).padding(.horizontal, 8)
            DeviceRow(device: phone).padding(.horizontal, 8)
            DeviceRow(device: duo).padding(.horizontal, 8)
            DeviceRow(device: closedDuo).padding(.horizontal, 8)
            DeviceRow(device: homeButton).padding(.horizontal, 8)
            DeviceRow(device: emulator).padding(.horizontal, 8)
        }
        .padding(8)
        .environment(model)
        for scheme in [ColorScheme.light, .dark] {
            try render(rows, scheme: scheme, size: CGSize(width: 260, height: 460), name: "sidebar-rows-\(scheme.name)")
        }
    }

    @Test func theInfoTabRenders() throws {
        let model = model()
        let pane = DeviceInfoPane(device: Self.simulator("tether-run-4821", temporary: true)).environment(model)
        for scheme in [ColorScheme.light, .dark] {
            try render(pane, scheme: scheme, size: CGSize(width: 340, height: 460), name: "temporary-simulator-info-\(scheme.name)")
        }
    }

    /// A real iPhone with a serial number gets the "Serial Number" row beside the UDID; a device
    /// without one gets none. The demo's physical phone carries an obviously fake serial.
    @Test func theInfoTabShowsTheSerialNumberOfARealDevice() throws {
        let demoPhone = try #require(FakeBackend.sampleDevices().first { $0.kind == .physical })
        #expect(demoPhone.serialNumber == "FAKESERIAL0")
        #expect(FakeBackend.sampleDevices().filter { $0.kind != .physical }.allSatisfy { $0.serialNumber == nil })

        let model = model()
        for (name, device) in [("serial", demoPhone), ("no-serial", Self.simulator("iPhone 17 Pro"))] {
            let pane = DeviceInfoPane(device: device).environment(model)
            for scheme in [ColorScheme.light, .dark] {
                try render(pane, scheme: scheme, size: CGSize(width: 340, height: 460), name: "info-\(name)-\(scheme.name)")
            }
        }
    }

    /// Renders a hosting view's layer, in a window that is never ordered in.
    private func render(_ view: some View, scheme: ColorScheme, size: CGSize, name: String) throws {
        let themes = ThemeStore(storage: InMemoryThemeStorage())
        let hosting = NSHostingView(rootView: view
            .tetherTheme(themes, tintsControls: false)
            .environment(\.colorScheme, scheme)
            .background(scheme == .dark ? Color(white: 0.16) : Color(white: 0.96))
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
