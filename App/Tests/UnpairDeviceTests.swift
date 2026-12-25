import AppKit
import Foundation
import SwiftUI
import Testing
import TetherAgent
import TetherCore
import TetherCoreTesting
import TetherTheme
@testable import Tether

/// Unpair… in the sidebar and `unpair_device` through the window relay, on fake devices. No device
/// is touched: the fake backend only records what it was asked.
@MainActor
struct UnpairDeviceTests {
    private static func device(
        _ id: String, kind: DeviceKind = .physical, platform: DevicePlatform = .iOS,
        state: DeviceState = .booted, reason: String? = nil
    ) -> DeviceDescriptor {
        DeviceDescriptor(
            id: DeviceID(id), name: "Test \(id)", kind: kind, platform: platform, osVersion: "27.1",
            modelName: "Model", state: state, backendID: "fake", unavailabilityReason: reason
        )
    }

    private func model() async -> (AppModel, AgentWindowRelay, FakeBackend) {
        let backend = FakeBackend(devices: [
            Self.device("PHONE"),
            Self.device("PAD", platform: .iPadOS, state: .unavailable, reason: "Not connected: connect it with a cable."),
            Self.device("STRANGER", state: .unavailable, reason: DeviceDescriptor.notPairedReason),
            Self.device("WATCH", platform: .watchOS),
            Self.device("SIM", kind: .simulator),
            Self.device("EMU", kind: .emulator, platform: .android),
        ])
        let relay = AgentWindowRelay(mainWindowIsOpen: { true })
        let model = AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: [backend]),
            agentServer: FakeAgentServer(),
            approvals: ApprovalCenter(),
            windowControl: relay
        ))
        await model.devices.reload()
        return (model, relay, backend)
    }

    private func eventually(_ condition: () -> Bool) async throws {
        for _ in 0..<200 where !condition() {
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    // MARK: The menu item

    @Test func theMenuItemIsOnlyForAPairedRealIPhoneOrIPad() async throws {
        let (model, _, _) = await model()
        func offered(_ id: String) throws -> Bool {
            model.devices.canUnpair(try #require(model.devices.device(DeviceID(id))))
        }
        #expect(try offered("PHONE"))
        // Paired but not connected right now: still paired, so still offered.
        #expect(try offered("PAD"))
        #expect(try !offered("STRANGER"))
        #expect(try !offered("WATCH"))
        #expect(try !offered("SIM"))
        #expect(try !offered("EMU"))
    }

    // MARK: The confirmation

    @Test func theConfirmationNamesTheDeviceAndSaysWhatUnpairingMeans() {
        #expect(UnpairPrompt.title(for: "Test iPhone") == "Unpair “Test iPhone”?")
        let message = UnpairPrompt.message(for: "Test iPhone")
        #expect(message.contains("“Test iPhone”"))
        #expect(message.contains("stop trusting"))
        #expect(message.contains("cable"))
        #expect(message.contains("Trust"))
        #expect(UnpairPrompt.buttonTitle == "Unpair")
    }

    // MARK: Unpairing

    @Test func theMirrorAndSessionAreClosedBeforeTheDeviceIsUnpaired() async throws {
        let (model, _, backend) = await model()
        let device = try #require(model.devices.device("PHONE"))
        let mirror = model.mirror(for: device)
        mirror.connect()
        try await eventually { mirror.phase == .live }
        #expect(mirror.phase == .live)

        try await model.unpairDevice("PHONE")

        #expect(backend.unpairings == [FakeBackend.Unpairing(id: "PHONE", sessionWasClosed: true)])
        #expect(mirror.phase == .stopped)
        let after = try #require(model.devices.device("PHONE"))
        #expect(after.isNotPaired)
        #expect(!model.devices.canUnpair(after))
        #expect(!model.devices.isTransitioning("PHONE"))
        // Not running any more, so no mirror is kept for it.
        try await eventually { model.existingMirror(for: "PHONE") == nil }
        #expect(model.existingMirror(for: "PHONE") == nil)
    }

    @Test func theSidebarsUnpairLeavesNoErrorOnSuccess() async throws {
        let (model, _, backend) = await model()
        model.unpair("PAD")
        try await eventually { !backend.unpairings.isEmpty }
        try await eventually { model.devices.device("PAD")?.isNotPaired == true }
        #expect(model.devices.device("PAD")?.isNotPaired == true)
        #expect(model.devices.errorMessage == nil)
    }

    @Test func aFailureReachesThePersonInTheUsualAlert() async throws {
        let (model, _, backend) = await model()
        backend.failUnpairing(with: .operationFailed("Could not unpair Test PHONE: it is not reachable."))
        model.unpair("PHONE")
        try await eventually { model.devices.errorMessage != nil }
        #expect(model.devices.errorMessage == "Could not unpair Test PHONE: it is not reachable.")
        // Still paired, and not stuck busy.
        #expect(model.devices.device("PHONE")?.canBeUnpaired == true)
        try await eventually { !model.devices.isTransitioning("PHONE") }
        #expect(!model.devices.isTransitioning("PHONE"))
    }

    @Test(arguments: ["STRANGER", "WATCH", "SIM", "EMU"])
    func whatCannotBeUnpairedIsRefusedWithoutTouchingTheBackend(id: String) async throws {
        let (model, _, backend) = await model()
        await #expect(throws: DeviceError.self) { try await model.unpairDevice(DeviceID(id)) }
        #expect(backend.unpairings.isEmpty)
    }

    // MARK: Pairing

    @Test func pairMakesAnUntrustedDeviceUsable() async throws {
        let (model, _, backend) = await model()
        #expect(UnavailabilityAdvice.advice(for: try #require(model.devices.device("STRANGER"))).contains("Pair"))
        model.devices.pair("STRANGER")
        #expect(model.devices.isTransitioning("STRANGER"))
        try await eventually { model.devices.device("STRANGER")?.isBooted == true }
        #expect(model.devices.device("STRANGER")?.isBooted == true)
        #expect(backend.pairings == ["STRANGER"])
        #expect(model.devices.errorMessage == nil)
        // Paired, away from its cable, or no real iPhone or iPad: nothing to pair.
        for id in ["PHONE", "PAD", "WATCH", "SIM", "EMU"] { model.devices.pair(DeviceID(id)) }
        #expect(!model.devices.isTransitioning("PHONE"))
        #expect(backend.pairings == ["STRANGER"])
    }

    @Test func aFailedPairingSaysWhyAndCanBeTriedAgain() async throws {
        let (model, _, backend) = await model()
        backend.failPairing(with: .operationFailed("Could not pair Test STRANGER: it is locked."))
        model.devices.pair("STRANGER")
        try await eventually { model.devices.errorMessage != nil && !model.devices.isTransitioning("STRANGER") }
        #expect(model.devices.errorMessage == "Could not pair Test STRANGER: it is locked.")
        #expect(model.devices.device("STRANGER")?.canBePaired == true)
        #expect(!model.devices.isTransitioning("STRANGER"))
    }

    // MARK: unpair_device through the relay

    @Test func theRelayUnpairsAndSaysWhatHappened() async throws {
        let (model, relay, backend) = await model()
        let text = try await relay.perform(.unpairDevice, on: "PHONE")
        #expect(text.hasPrefix("Unpaired Test PHONE: this Mac no longer trusts it"))
        #expect(text.contains("cable") && text.contains("Trust"))
        #expect(backend.unpairings.map(\.id) == ["PHONE"])
        #expect(model.devices.device("PHONE")?.isNotPaired == true)
    }

    @Test func theRelayRefusesWhatCannotBeUnpairedInOneSentence() async throws {
        // The relay holds the model weakly, so keep it alive.
        let (model, relay, backend) = await model()
        defer { withExtendedLifetime(model) {} }
        await #expect(throws: AgentWindowRefusal.self) { try await relay.perform(.unpairDevice, on: "SIM") }
        await #expect(throws: AgentWindowRefusal.self) { try await relay.perform(.unpairDevice, on: "STRANGER") }
        do {
            _ = try await relay.perform(.unpairDevice, on: "EMU")
            Issue.record("expected a refusal")
        } catch let refusal as AgentWindowRefusal {
            #expect(refusal.message.contains("simulator or emulator"))
        }
        #expect(backend.unpairings.isEmpty)
    }

    @Test func aDevicectlFailureIsTheAgentsRefusal() async throws {
        let (model, relay, backend) = await model()
        defer { withExtendedLifetime(model) {} }
        backend.failUnpairing(with: .operationFailed("Could not unpair Test PHONE: it is not reachable."))
        await #expect(throws: AgentWindowRefusal("Could not unpair Test PHONE: it is not reachable.")) {
            try await relay.perform(.unpairDevice, on: "PHONE")
        }
    }

    // MARK: The dialog, drawn for review

    /// The system draws the real dialog, which a test cannot capture; this draws one with the same
    /// words, laid out as a Mac alert, for review. Written only when `TETHER_SNAPSHOT_DIR` names a
    /// folder (from `xcodebuild`, set `TEST_RUNNER_TETHER_SNAPSHOT_DIR`).
    @Test func theConfirmationDialogRenders() throws {
        let folder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"].map {
            URL(filePath: $0, directoryHint: .isDirectory)
        }
        for scheme in [ColorScheme.light, .dark] {
            let name = scheme == .dark ? "dark" : "light"
            let data = try render(UnpairDialogReplica(deviceName: "Test iPhone"), scheme: scheme, size: CGSize(width: 340, height: 220))
            if let folder {
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                try data.write(to: folder.appending(path: "unpair-confirmation-\(name).png"))
            }
        }
    }

    /// What the device's own pane shows before Pair and while it runs, written like the dialog above.
    @Test func thePairButtonRenders() async throws {
        let (model, _, _) = await model()
        let folder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"].map {
            URL(filePath: $0, directoryHint: .isDirectory)
        }
        var reasons = [("not-paired", DeviceDescriptor.notPairedReason)]
        reasons.append(("cabled", DeviceDescriptor.cabledButNotReadyReason))
        for (name, reason) in reasons {
            let device = Self.device("STRANGER", state: .unavailable, reason: reason)
            let view = UnavailableDeviceMessage(device: device).environment(model).padding(20)
            let data = try render(view, scheme: .dark, size: CGSize(width: 340, height: 240))
            if let folder {
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                try data.write(to: folder.appending(path: "pair-\(name).png"))
            }
        }
    }

    private func render(_ view: some View, scheme: ColorScheme, size: CGSize) throws -> Data {
        let themes = ThemeStore(storage: InMemoryThemeStorage())
        let hosting = NSHostingView(rootView: view
            .tetherTheme(themes, tintsControls: false)
            .environment(\.colorScheme, scheme)
            .frame(width: size.width, height: size.height)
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
        return data
    }
}

/// A Mac alert with the Unpair… words: the app's icon, a bold title, the message, and a Cancel
/// button beside the destructive Unpair button.
private struct UnpairDialogReplica: View {
    let deviceName: String

    var body: some View {
        VStack(spacing: 14) {
            Image(nsImage: NSApplication.shared.applicationIconImage)
                .resizable()
                .frame(width: 56, height: 56)
            Text(UnpairPrompt.title(for: deviceName))
                .font(.headline)
                .multilineTextAlignment(.center)
            Text(UnpairPrompt.message(for: deviceName))
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 10) {
                Button("Cancel") {}
                    .keyboardShortcut(.cancelAction)
                Button(UnpairPrompt.buttonTitle, role: .destructive) {}
                    .foregroundStyle(.red)
            }
            .controlSize(.large)
        }
        .padding(20)
    }
}
