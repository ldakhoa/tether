import AppKit
import Foundation
import SwiftUI
import Testing
import TetherCore
import TetherCoreTesting
import TetherTheme
@testable import Tether

private let duo = DeviceDescriptor(
    id: "DUO", name: "TetherTest-Duo", kind: .simulator, platform: .iOS, osVersion: "27.1",
    modelName: "iPhone Duo", modelIdentifier: "iPhone19,4", state: .booted, backendID: "test")
private let coverSize = CGSize(width: 466, height: 678)
private let innerSize = CGSize(width: 669, height: 951)

/// iPhone Duo's frame: the cover display's when closed, the inner display's when open.
struct DuoFrameTests {
    @Test func theDisplayShownPicksTheFrame() {
        #expect(DeviceShapeCatalog.family(for: duo, screenSize: coverSize) == .foldableCover)
        #expect(DeviceShapeCatalog.family(for: duo, screenSize: innerSize) == .foldableInner)
        // Landscape sizes of the same displays pick the same frames.
        #expect(DeviceShapeCatalog.family(for: duo, screenSize: CGSize(width: 678, height: 466)) == .foldableCover)
        #expect(DeviceShapeCatalog.family(for: duo, screenSize: CGSize(width: 951, height: 669)) == .foldableInner)
    }

    @Test func aDuoIsKnownByItsIdentifierOrItsName() {
        var byName = duo
        byName.modelIdentifier = nil
        byName.modelName = "iPhone Duo"
        #expect(DeviceShapeCatalog.isFoldable(byName))
        var other = duo
        other.modelIdentifier = "iPhone18,1"
        other.modelName = "iPhone 17 Pro"
        other.name = "iPhone 17 Pro"
        #expect(!DeviceShapeCatalog.isFoldable(other))
        var tablet = duo
        tablet.platform = .iPadOS
        #expect(!DeviceShapeCatalog.isFoldable(tablet))
    }

    @Test func otherDevicesKeepTheirFrames() {
        let phone = DeviceDescriptor(id: "P", name: "iPhone 17 Pro", kind: .simulator, platform: .iOS, osVersion: "26.0",
                                     modelName: "iPhone 17 Pro", modelIdentifier: "iPhone18,1", state: .booted, backendID: "test")
        let se = DeviceDescriptor(id: "S", name: "iPhone SE (3rd generation)", kind: .simulator, platform: .iOS, osVersion: "26.0",
                                  modelName: "iPhone SE", modelIdentifier: "iPhone14,6", state: .booted, backendID: "test")
        #expect(DeviceShapeCatalog.family(for: phone, screenSize: CGSize(width: 402, height: 874)) == .phoneWithIsland)
        #expect(DeviceShapeCatalog.family(for: se, screenSize: CGSize(width: 375, height: 667)) == .phoneWithHomeButton)
        // The shapes other devices get have no uneven corners and no hinge.
        for family in [DeviceShape.Family.phoneWithIsland, .phoneWithNotch, .phoneWithHomeButton, .tablet, .watch] {
            let shape = DeviceShape.make(family, screenSize: CGSize(width: 400, height: 860))
            #expect(shape.screenCorners == nil && shape.bodyCorners == nil && shape.hinge == nil)
        }
    }

    @Test func theCoverHasTheSpineOnTheLeftAndVolumeOnTop() {
        let shape = DeviceShape.make(.foldableCover, screenSize: coverSize)
        #expect(shape.cutout == .none && !shape.hasHomeButton)
        #expect(shape.hinge == .spine(width: 9))
        #expect(shape.insets.left > shape.insets.right)
        let corners = shape.screenCorners
        #expect(corners?.topLeft == 8 && corners?.bottomLeft == 8)
        #expect(corners?.topRight == 59 && corners?.bottomRight == 59)
        #expect(shape.buttons.filter { $0.edge == .top }.map(\.control) == [.button(.volumeDown), .button(.volumeUp)])
        #expect(shape.buttons.contains { $0.edge == .right && $0.control == .button(.lock) && $0.holds })
        // Buttons sit within the body's edge.
        let bodyWidth = coverSize.width + shape.insets.left + shape.insets.right
        for button in shape.buttons where button.edge == .top {
            #expect(button.center - button.length / 2 > 0 && button.center + button.length / 2 < bodyWidth)
        }
    }

    @Test func theInnerHasEvenBezelsAndTheFold() {
        let shape = DeviceShape.make(.foldableInner, screenSize: innerSize)
        #expect(shape.hinge == .crease)
        #expect(shape.screenCorners == nil)
        #expect(shape.insets.left == shape.insets.right && shape.insets.top == shape.insets.bottom)
        #expect(shape.buttons.filter { $0.edge == .left }.map(\.control) == [.button(.volumeUp), .button(.volumeDown)])
        #expect(shape.buttons.contains { $0.edge == .top && $0.control == .button(.lock) })
    }

    @Test func theFrameScalesWithTheDisplay() {
        let half = DeviceShape.make(.foldableCover, screenSize: CGSize(width: coverSize.width / 2, height: coverSize.height / 2))
        #expect(half.hinge == .spine(width: 4.5))
        #expect(half.screenCorners?.topRight == 29.5)
    }

    @Test func eachDuoFrameDraws() throws {
        for size in [coverSize, innerSize] {
            let shape = DeviceShapeCatalog.shape(for: duo, screenSize: size)
            for dark in [false, true] {
                let art = try #require(DeviceFrameRenderer.artwork(
                    shape: shape, displaySize: size, screenPixelSize: CGSize(width: size.width * 3, height: size.height * 3),
                    dark: dark, colorSpace: CGColorSpace(name: CGColorSpace.sRGB)!
                ))
                #expect(art.image.width > Int(size.width * 3) && art.image.height > Int(size.height * 3))
                #expect(art.screenSize.width == Int(size.width * 3))
                #expect(DeviceFrameLayers.hingePath(MirrorGeometry(
                    displaySize: size, shape: shape, bounds: CGRect(x: 0, y: 0, width: 900, height: 1200), zoom: .fit
                )) != nil)
            }
        }
    }
}

/// The posture control's states, without drawing it.
struct PostureBarStateTests {
    private let settable = PostureState(
        posture: .closed, settable: Set(DevicePosture.presets), hingeAngle: 0, angleSettable: true)

    @Test func itShowsThePostureAndTheAngle() {
        let bar = PostureBarState(state: settable, display: "Cover")
        #expect(bar.isEnabled)
        #expect(bar.title == "Closed")
        #expect(bar.angleText == "0°")
        #expect(bar.selectedPreset == .closed)
        #expect(bar.presets == DevicePosture.presets)
        #expect(bar.help == "Closed, 0°, showing the Cover display. Click to fold or unfold.")
    }

    @Test func aFoldUnderWayShowsWhereItIsGoing() {
        let toHalf = PostureBarState(state: settable, display: "Cover", pending: .posture(.halfOpen))
        #expect(toHalf.posture == .halfOpen)
        #expect(toHalf.angleText == "130°")
        #expect(toHalf.selectedPreset == .halfOpen)
        let toAngle = PostureBarState(state: settable, display: "Cover", pending: .hingeAngle(90))
        #expect(toAngle.posture == .halfOpen)
        #expect(toAngle.angleText == "90°")
        // Between presets no preset is checked.
        #expect(toAngle.selectedPreset == nil)
        let flat = PostureBarState(state: settable, display: "Inner", pending: .hingeAngle(178))
        #expect(flat.posture == .open)
    }

    @Test func aReadOnlyDeviceIsDisabledWithItsReason() {
        let reason = "This Xcode’s simulator input has no hinge control."
        let bar = PostureBarState(state: PostureState(posture: .closed, unsupportedReason: reason), display: "Cover")
        #expect(!bar.isEnabled)
        #expect(bar.disabledReason == reason)
        #expect(bar.presets.isEmpty)
        #expect(bar.angleText == nil)
        // Without a reason from the device there is still one.
        let silent = PostureBarState(state: PostureState(posture: .unknown), display: nil)
        #expect(silent.disabledReason == PostureBarState.defaultReason)
        #expect(silent.title == "Posture Unknown")
    }

    @Test func onlyThePresetsTheDeviceTakesAreOffered() {
        let some = PostureBarState(state: PostureState(posture: .open, settable: [.open, .closed]), display: "Inner")
        #expect(some.presets == [.closed, .open])
        #expect(!some.angleSettable)
        #expect(some.isEnabled)
        let angleOnly = PostureBarState(state: PostureState(posture: .open, angleSettable: true), display: "Inner")
        #expect(angleOnly.isEnabled)
    }

    @Test func anglesRoundForShowing() {
        #expect(PostureBarState.angleText(129.6) == "130°")
        #expect(PostureBarState.angleText(0.2) == "0°")
    }
}

/// A connected mirror on a fake iPhone Duo: the control's state and what reaches the session.
@MainActor
struct DuoMirrorTests {
    private static let folder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"].map {
        URL(filePath: $0, directoryHint: .isDirectory)
    }

    private static let coverDisplay = ActiveDisplay(
        id: 1, name: "Cover", info: DisplayInfo(pixelSize: CGSize(width: 1398, height: 2034), scale: 3))

    @Test func theMirrorFoldsTheDeviceAndShowsTheNewPosture() async throws {
        let (mirror, session) = try await connectedDuo(PostureState(
            posture: .closed, settable: Set(DevicePosture.presets), hingeAngle: 0, angleSettable: true))
        #expect(mirror.posture?.posture == .closed)
        #expect(mirror.activeDisplayName == "Cover")
        #expect(mirror.canFold(.posture(.open)))
        #expect(mirror.canFold(.hingeAngle(90)))

        mirror.fold(.posture(.open))
        #expect(mirror.pendingFold == .posture(.open))
        try await waitUntil { mirror.pendingFold == nil }
        #expect(session.events.contains(.fold(.posture(.open))))
        #expect(mirror.posture?.posture == .open)
        #expect(mirror.posture?.hingeAngle == 180)

        mirror.fold(.hingeAngle(90))
        try await waitUntil { mirror.pendingFold == nil }
        #expect(session.events.contains(.fold(.hingeAngle(90))))
        #expect(mirror.posture?.posture == .halfOpen)
        #expect(mirror.notice == nil)
    }

    @Test func aReadOnlyFoldableSendsNothing() async throws {
        let (mirror, session) = try await connectedDuo(PostureState(posture: .closed, unsupportedReason: "No hinge control."))
        #expect(!mirror.canFold(.posture(.open)))
        #expect(!mirror.canFold(.hingeAngle(90)))
        mirror.fold(.posture(.open))
        mirror.playTimeline(HingeTimeline())
        #expect(!mirror.isPlayingTimeline)
        #expect(mirror.pendingFold == nil)
        #expect(!session.events.contains { if case .fold = $0 { true } else { false } })
    }

    @Test func hingeTimelineRequiresIncreasingOffsetsAndValidAnglesBeforePlaying() {
        var timeline = HingeTimeline()
        #expect(timeline.frames?.count == 3)
        timeline.steps[1].milliseconds = "0"
        #expect(timeline.frames == nil)
        timeline.steps[1].milliseconds = "500"
        timeline.steps[2].milliseconds = "60001"
        #expect(timeline.frames == nil)
        timeline.steps[2].milliseconds = "60000"
        for invalid in ["-1", "180.1", "nan", "inf", ""] {
            timeline.steps[2].degrees = invalid
            #expect(timeline.frames == nil)
        }
        timeline.steps[2].degrees = "112,5"
        #expect(timeline.frames?.last?.request == .hingeAngle(112.5))
    }

    @Test func hingeTimelineFollowsTheClockAndManualFoldingCancelsLaterAngles() async throws {
        let (mirror, session) = try await connectedDuo(PostureState(
            posture: .closed, settable: Set(DevicePosture.presets), hingeAngle: 0, angleSettable: true))
        var timeline = HingeTimeline()
        timeline.steps[1].milliseconds = "10"
        timeline.steps[2].milliseconds = "20"
        mirror.playTimeline(timeline)
        try await waitUntil { !mirror.isPlayingTimeline }
        #expect(mirror.hingeAngle == 180)
        let angles = session.events.compactMap { event -> Double? in
            if case .fold(let request) = event { return request.angle }
            return nil
        }
        #expect(angles == [0, 90, 180])

        timeline.steps[1].milliseconds = "10000"
        timeline.steps[2].milliseconds = "20000"
        mirror.playTimeline(timeline)
        try await waitUntil { mirror.hingeAngle == 0 && mirror.pendingFold == nil }
        #expect(mirror.isPlayingTimeline)
        mirror.fold(.hingeAngle(45))
        try await waitUntil { mirror.pendingFold == nil }
        #expect(!mirror.isPlayingTimeline)
        #expect(mirror.hingeAngle == 45)
    }

    /// The bottom bar with the posture control, the hinge slider and the Duo's frames, for
    /// review. Written only when `TETHER_SNAPSHOT_DIR` names a folder.
    @Test func theBarTheHingeSliderAndTheFramesRender() async throws {
        let (settable, _) = try await connectedDuo(PostureState(
            posture: .halfOpen, settable: Set(DevicePosture.presets), hingeAngle: 130, angleSettable: true), id: "DUO-A")
        let (readOnly, _) = try await connectedDuo(PostureState(
            posture: .closed, unsupportedReason: "This Xcode’s simulator input has no hinge control."), id: "DUO-B")
        let model = AppModel(environment: AppEnvironment(
            registry: DeviceRegistry(backends: []), agentServer: FakeAgentServer(), approvals: ApprovalCenter()))
        let window = WindowState(isDeviceWindow: true, showsInspector: false)
        for scheme in [ColorScheme.light, .dark] {
            let suffix = scheme == .dark ? "dark" : "light"
            try renderInWindow(MirrorBottomBar(mirror: settable, window: window).environment(model).padding(10), scheme: scheme,
                               size: CGSize(width: 520, height: 64), name: "duo-bottom-bar-\(suffix)")
            try renderInWindow(MirrorBottomBar(mirror: readOnly, window: window).environment(model).padding(10), scheme: scheme,
                               size: CGSize(width: 520, height: 64), name: "duo-bottom-bar-read-only-\(suffix)")
            try renderInWindow(PostureButtons(mirror: settable, state: try #require(settable.posture), alwaysShowsHinge: true).padding(10),
                               scheme: scheme, size: CGSize(width: 160, height: 50), name: "duo-hinge-slider-\(suffix)")
        }
        for (name, size) in [("closed", coverSize), ("open", innerSize)] {
            for dark in [false, true] {
                try writeFrame(size: size, dark: dark, name: "duo-frame-\(name)-\(dark ? "dark" : "light")")
            }
        }
    }

    // MARK: Helpers

    private func connectedDuo(_ posture: PostureState, id: DeviceID = "DUO") async throws -> (MirrorModel, FakeSession) {
        let device = DeviceDescriptor(id: id, name: duo.name, kind: duo.kind, platform: duo.platform, osVersion: duo.osVersion,
                                      modelName: duo.modelName, modelIdentifier: duo.modelIdentifier, state: .booted, backendID: duo.backendID)
        let registry = DeviceRegistry(backends: [FakeBackend(id: "test", devices: [device])])
        _ = await registry.refresh()
        let session = try #require(try await registry.session(for: id) as? FakeSession)
        session.makeFoldable(posture, display: Self.coverDisplay)
        let mirror = MirrorModel(device: device, registry: registry)
        mirror.connect()
        try await waitUntil { mirror.phase == .live && mirror.posture != nil }
        return (mirror, session)
    }

    private func waitUntil(_ condition: () -> Bool) async throws {
        for _ in 0..<300 where !condition() {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(condition())
    }

    /// The frame with a plain screen in its hole, on a backdrop like the mirror window's.
    private func writeFrame(size: CGSize, dark: Bool, name: String) throws {
        let shape = DeviceShapeCatalog.shape(for: duo, screenSize: size)
        let space = try #require(CGColorSpace(name: CGColorSpace.sRGB))
        let art = try #require(DeviceFrameRenderer.artwork(
            shape: shape, displaySize: size, screenPixelSize: CGSize(width: size.width * 3, height: size.height * 3),
            dark: dark, colorSpace: space))
        let width = art.image.width, height = art.image.height
        let context = try #require(CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: space,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        let bounds = CGRect(x: 0, y: 0, width: width, height: height)
        context.setFillColor(gray: dark ? 0.12 : 0.96, alpha: 1)
        context.fill(bounds)
        // The screen, through the frame's hole: the mask is white where it shows.
        let screen = CGRect(x: art.screenOrigin.x, y: height - art.screenOrigin.y - art.screenSize.height,
                            width: art.screenSize.width, height: art.screenSize.height)
        context.saveGState()
        context.clip(to: bounds, mask: art.screenMask)
        context.setFillColor(CGColor(srgbRed: 0.2, green: 0.45, blue: 0.85, alpha: 1))
        context.fill(screen)
        context.restoreGState()
        context.draw(art.image, in: bounds)
        let image = try #require(context.makeImage())
        let data = try #require(NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:]))
        #expect(data.count > 1000)
        guard let folder = Self.folder else { return }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try data.write(to: folder.appending(path: "\(name).png"))
    }

    /// A SwiftUI view is drawn partly by AppKit, which `ImageRenderer` leaves out: render a
    /// hosting view's layer instead, in a window that is never ordered in.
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
        window.backgroundColor = scheme == .dark ? NSColor(white: 0.12, alpha: 1) : NSColor(white: 0.96, alpha: 1)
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
        context.setFillColor(window.backgroundColor.cgColor)
        context.fill(CGRect(x: 0, y: 0, width: size.width * 2, height: size.height * 2))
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
