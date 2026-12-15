import Foundation
import Synchronization
import Testing
@testable import TetherCore

private final class WindowSession: SplitViewInspecting {
    enum Event: Equatable {
        case touch(TouchPhase, CGPoint), swipe(CGPoint, CGPoint), tap(CGPoint), hold(CGPoint)
    }

    struct Snapshot: Sendable {
        var left: String?
        var right: String?
        var controls: [UIElement] = []
        static let full = Snapshot(left: "Maps", right: "Maps")
        static let split = Snapshot(left: "Maps", right: "Notes")
        static let home = "com.apple.springboard"
    }

    let device: DeviceDescriptor
    let orientation: DeviceOrientation
    let posture: DevicePosture
    let capabilities: DeviceCapabilities
    let snapshots: Mutex<[Snapshot]>
    let input = Mutex<[Event]>([])
    var events: [Event] { input.withLock { $0 } }
    var control: SplitViewControl { SplitViewControl(session: self, sleep: { _ in }) }
    let native: CGSize

    init(_ snapshots: [Snapshot], platform: DevicePlatform = .iOS, rotation: DeviceOrientation = .landscapeRight,
         posture: DevicePosture = .open, capabilities: DeviceCapabilities = [.uiTree, .touch, .foldable]) {
        self.snapshots = Mutex(snapshots)
        self.posture = posture
        self.orientation = rotation
        self.capabilities = capabilities
        self.native = rotation.uprightSize(for: CGSize(width: 1000, height: 700))
        self.device = DeviceDescriptor(id: "test", name: "Test", kind: .simulator, platform: platform,
                                       osVersion: "27.1", modelName: "Test", state: .booted, backendID: "test")
    }

    func postureState() async throws -> PostureState { PostureState(posture: posture) }
    func splitViewTree() async throws -> (tree: UIElement, left: String?, right: String?) {
        let next = snapshots.withLock { $0.count == 1 ? $0[0] : $0.removeFirst() }
        let controls = next.controls.map { element in
            var item = element
            item.frame = DeviceOrientation.portrait.turnedBack(by: orientation)
                .uprightRect(for: item.frame, in: orientation.uprightSize(for: native))
            return item
        }
        return (UIElement(role: "Screen", identifier: Snapshot.home, frame: CGRect(origin: .zero, size: native),
                          children: controls), next.left, next.right)
    }
    func sendTouch(_ phase: TouchPhase, at point: CGPoint) async throws { input.withLock { $0.append(.touch(phase, point)) } }
    func swipe(from start: CGPoint, to end: CGPoint, duration: Duration) async throws { input.withLock { $0.append(.swipe(start, end)) } }
    func tap(at point: CGPoint) async throws { input.withLock { $0.append(.tap(point)) } }
    func longPress(at point: CGPoint, duration: Duration) async throws { input.withLock { $0.append(.hold(point)) } }
}

@Suite struct SplitViewControlTests {
    private func button(_ title: String, x: CGFloat = 55, y: CGFloat = 24) -> UIElement {
        UIElement(role: "Button", label: title, frame: CGRect(x: x - 20, y: y - 12, width: 40, height: 24))
    }
    private func divider(_ value: String? = nil, x: CGFloat = 500) -> UIElement {
        UIElement(role: "Splitter", label: "Split View Divider", value: value, frame: CGRect(x: x - 5, y: 300, width: 10, height: 100))
    }
    private func app(_ id: String, x: CGFloat, width: CGFloat) -> UIElement {
        UIElement(role: "Application", identifier: id, frame: CGRect(x: x, y: 0, width: width, height: 700))
    }

    @Test func statusDoesNotSendTouchesOrConfuseAppColumnsWithTwoApps() async throws {
        let session = WindowSession([.init(left: "Mail", right: "Mail", controls: [
            UIElement(role: "SplitGroup", frame: CGRect(x: 0, y: 0, width: 1000, height: 700)),
            button("Split View Divider", x: 150, y: 70),
        ])])
        #expect(try await session.controlSplitView(action: "status").contains("Full screen"))
        await #expect(throws: DeviceError.self) { try await session.control.perform("swap") }
        #expect(session.events.isEmpty)
    }

    @Test func unsupportedRequestsDoNotSendInput() async throws {
        for session in [
            WindowSession([.full], platform: .android), WindowSession([.full], rotation: .portrait),
            WindowSession([.full], posture: .closed), WindowSession([.full], capabilities: [.uiTree, .touch]),
            WindowSession([.full], capabilities: [.foldable, .touch]), WindowSession([.full], capabilities: [.foldable, .uiTree]),
        ] {
            await #expect(throws: DeviceError.self) { try await session.controlSplitView(action: "left") }
            #expect(session.events.isEmpty)
        }
        let pad = WindowSession([.split], platform: .iPadOS)
        for action in ["pin", "unpin", "bogus"] {
            await #expect(throws: DeviceError.self) { try await pad.control.perform(action) }
        }
        #expect(pad.events.isEmpty)
    }

    @Test(arguments: [true, false])
    func duoPicksUpTheForegroundAppWithoutLiftingUntilTheDrop(left: Bool) async throws {
        let session = WindowSession([.full, .full, .init(left: left ? "Maps" : WindowSession.Snapshot.home,
                                                        right: left ? WindowSession.Snapshot.home : "Maps")])
        let result = try await session.control.perform(left ? "left" : "right")
        #expect(result.contains("Home Screen"))
        let events = session.events
        #expect(events.first == .touch(.began, CGPoint(x: 699.5, y: 500)))
        #expect(events.contains(.touch(.moved, CGPoint(x: 350, y: 500))))
        #expect(events.last == .touch(.ended, CGPoint(x: 350, y: left ? 920 : 80)))
        #expect(events.dropFirst().dropLast().allSatisfy { if case .touch(.moved, _) = $0 { true } else { false } })
    }

    @Test func cancellationLiftsTheFinger() async throws {
        let session = WindowSession([.full])
        let control = SplitViewControl(session: session, sleep: { _ in throw CancellationError() })
        await #expect(throws: CancellationError.self) { try await control.perform("left") }
        #expect(session.events == [.touch(.began, CGPoint(x: 699.5, y: 500)), .touch(.cancelled, CGPoint(x: 699.5, y: 500))])
    }

    @Test func swapMustReverseBothApps() async throws {
        let session = WindowSession([.split, .init(left: "Notes", right: "Maps")], rotation: .landscapeLeft)
        #expect(try await session.control.perform("swap").contains("left: Notes"))
        #expect(session.events.first == .touch(.began, CGPoint(x: 0.5, y: 250)))
        #expect(session.events.last == .touch(.ended, CGPoint(x: 350, y: 920)))
        let wrong = WindowSession([.split, .init(left: "Notes", right: "Calendar")])
        await #expect(throws: DeviceError.self) { try await wrong.control.perform("swap") }
    }

    @Test func fullScreenRequiresTheRequestedAppAndNeverRepeatsAGesture() async throws {
        let session = WindowSession([.split, .init(left: "Notes", right: "Notes")])
        #expect(try await session.control.perform("full_right").contains("Full screen"))
        #expect(session.events == [.swipe(CGPoint(x: 350, y: 500), CGPoint(x: 350, y: 999.5))])
        for after: WindowSession.Snapshot in [.split, .full, .init()] {
            let stuck = WindowSession([.split, after])
            await #expect(throws: DeviceError.self) { try await stuck.control.perform("full_right") }
            #expect(stuck.events.count == 1)
        }
    }

    @Test(arguments: [true, false])
    func homeReplacesOnlyTheRequestedSide(left: Bool) async throws {
        let session = WindowSession([.split, .init(left: left ? WindowSession.Snapshot.home : "Maps",
                                                  right: left ? "Notes" : WindowSession.Snapshot.home)])
        let result = try await session.control.perform(left ? "home_left" : "home_right")
        #expect(result.contains("Home Screen"))
        let y: CGFloat = left ? 750 : 250
        #expect(session.events == [.swipe(CGPoint(x: 699.5, y: y), CGPoint(x: 350, y: y))])
    }

    @Test func pairingRequiresEvidenceAndUnpairingKeepsTheLeftApp() async throws {
        let paired = WindowSession.Snapshot(left: "Maps", right: "Notes", controls: [divider("Paired")])
        let unpaired = WindowSession.Snapshot(left: "Maps", right: "Notes", controls: [divider("Unpaired")])
        let session = WindowSession([unpaired, paired, paired, .full])
        #expect(try await session.control.perform("pin").contains("Paired"))
        #expect(try await session.control.perform("unpin").contains("Full screen"))
        #expect(session.events == [.tap(CGPoint(x: 350, y: 500)), .swipe(CGPoint(x: 350, y: 500), CGPoint(x: 350, y: 0.5))])
        let unknown = WindowSession([.split])
        await #expect(throws: DeviceError.self) { try await unknown.control.perform("pin") }
        #expect(unknown.events.isEmpty)
        let stuck = WindowSession([unpaired])
        await #expect(throws: DeviceError.self) { try await stuck.control.perform("pin") }
        #expect(stuck.events.count == 1)
    }

    @Test func iPadUsesTheMeasuredDividerAndApplicationFrames() async throws {
        let pad = WindowSession([.init(controls: [app("Maps", x: 0, width: 320), divider(x: 325), app("Notes", x: 330, width: 670)]),
                                 .init(controls: [app("Maps", x: 0, width: 1000)])], platform: .iPadOS, rotation: .portrait)
        #expect(try await pad.control.perform("full_left").contains("Maps"))
        #expect(pad.events == [.swipe(CGPoint(x: 325, y: 350), CGPoint(x: 999.5, y: 350))])
    }

    @Test func iPadCanExpandAWindowThroughItsOwnControls() async throws {
        let controls = [button("Window Controls", x: 50), button("Window Controls", x: 550)]
        let pad = WindowSession([.init(left: "Maps", right: "Notes", controls: controls),
                                 .init(controls: [button("Full Screen", x: 620)]),
                                 .init(left: "Notes", right: "Notes")], platform: .iPadOS, rotation: .portrait)
        #expect(try await pad.control.perform("full_right").contains("Notes"))
        #expect(pad.events == [.tap(CGPoint(x: 550, y: 24)), .tap(CGPoint(x: 620, y: 24))])
    }

    @Test func iPadRecognizesHomeIconsOnlyOutsideTheDock() async throws {
        let icons = [100, 200, 300].map { UIElement(role: "Icon", frame: CGRect(x: $0, y: 120, width: 60, height: 60)) }
        let pad = WindowSession([.init(left: "Maps", right: "Notes", controls: [button("Maps, Multitasking controls", x: 250)]),
                                 .init(controls: icons + [app("Notes", x: 505, width: 495)])], platform: .iPadOS, rotation: .portrait)
        #expect(try await pad.control.perform("home_left").contains("Home Screen"))
        #expect(pad.events == [.swipe(CGPoint(x: 250, y: 24), CGPoint(x: 250, y: 700.0 * 0.55))])
    }

    @Test func iPadOpensTheMultitaskingSubmenuBeforeChoosingASide() async throws {
        let pad = WindowSession([.init(left: "Maps", right: "Maps", controls: [button("Maps, Multitasking controls")]),
                                 .init(controls: [button("Split View", y: 105)]),
                                 .init(controls: [button("Right Split", y: 165)]),
                                 .init(left: WindowSession.Snapshot.home, right: "Maps")], platform: .iPadOS, rotation: .portrait)
        #expect(try await pad.control.perform("right").contains("right: Maps"))
        #expect(pad.events == [.tap(CGPoint(x: 55, y: 24)), .tap(CGPoint(x: 55, y: 105)), .tap(CGPoint(x: 55, y: 165))])
    }

    @Test func iPadPrefersTheTwoWindowLayout() async throws {
        let pad = WindowSession([.init(left: "Maps", right: "Maps", controls: [button("Window Controls")]),
                                 .init(controls: [button("Left", y: 110), button("Left and Right", y: 200)]),
                                 .split], platform: .iPadOS, rotation: .portrait)
        #expect(try await pad.control.perform("left").contains("left: Maps"))
        #expect(pad.events == [.hold(CGPoint(x: 55, y: 24)), .tap(CGPoint(x: 55, y: 200))])
    }

    @Test func iPadRevealsWindowControlsFromTheAppName() async throws {
        let pad = WindowSession([.init(left: "Maps", right: "Maps", controls: [button("Maps")]),
                                 .init(controls: [button("Window Controls", y: 60)]),
                                 .init(controls: [button("Tile Right", y: 155)]),
                                 .init(left: "Notes", right: "Maps")], platform: .iPadOS, rotation: .portrait)
        #expect(try await pad.control.perform("right").contains("right: Maps"))
        #expect(pad.events == [.tap(CGPoint(x: 55, y: 24)), .hold(CGPoint(x: 55, y: 60)), .tap(CGPoint(x: 55, y: 155))])
    }

    @Test func overlappingWindowsAndAppOwnedControlsAreNotSplitView() async throws {
        let windows = [app("Maps", x: 0, width: 680), app("Notes", x: 320, width: 680)]
        let overlapping = WindowSession([.init(controls: windows)], platform: .iPadOS)
        await #expect(throws: DeviceError.self) { try await overlapping.control.perform("full_left") }
        #expect(overlapping.events.isEmpty)

        var unrelated = app("Maps", x: 0, width: 1000)
        unrelated.children = [button("Window Controls"), divider()]
        let fakeMenu = WindowSession([.init(controls: [unrelated])], platform: .iPadOS)
        await #expect(throws: DeviceError.self) { try await fakeMenu.control.perform("left") }
        #expect(fakeMenu.events.isEmpty)
    }
}
