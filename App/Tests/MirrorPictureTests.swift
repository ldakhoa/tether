import AppKit
import IOSurface
import QuartzCore
import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
import TetherPresentation
@testable import Tether

/// Which of its displays' pictures a mirror shows, and what is drawn around them and over them.
@MainActor
struct MirrorPictureTests {
    /// A display that sends what it is told to, each frame in a surface of its own, and can change its
    /// size, as a device's does when it turns.
    private final class TestDisplay: DeviceDisplay {
        private let state: Mutex<(info: DisplayInfo, sequence: UInt64)>
        private let broadcaster = Broadcaster<DisplayFrame>(delivery: .latestOnly, replaysLatest: true)

        init(width: Int, height: Int) {
            state = Mutex((DisplayInfo(pixelSize: CGSize(width: width, height: height), scale: 1), 0))
        }

        var info: DisplayInfo { state.withLock { $0.info } }
        var latestFrame: DisplayFrame? { broadcaster.latest }
        func frames() -> AsyncStream<DisplayFrame> { broadcaster.stream() }
        func frames(keeping count: Int) -> AsyncStream<DisplayFrame> { broadcaster.stream(keeping: count) }

        func turn() {
            state.withLock { $0.info.pixelSize = CGSize(width: $0.info.pixelSize.height, height: $0.info.pixelSize.width) }
        }

        @discardableResult func send() throws -> IOSurface {
            let (size, sequence) = state.withLock { state in
                state.sequence += 1
                return (state.info.pixelSize, state.sequence)
            }
            let surface = try #require(IOSurface.picture(width: Int(size.width), height: Int(size.height)))
            broadcaster.send(DisplayFrame(surface: surface, sequence: sequence))
            return surface
        }
    }

    private func mirror() -> MirrorNSView { MirrorNSView(frame: CGRect(x: 0, y: 0, width: 300, height: 600)) }

    /// The picture that the mirror shows, which is the same wherever it draws the screen.
    private func picture(of view: MirrorNSView) -> IOSurface? {
        var pictures: [IOSurface?] = []
        func visit(_ layer: CALayer) {
            if let picture = layer as? PictureLayer { pictures.append(picture.picture.contents as? IOSurface) }
            layer.sublayers?.forEach(visit)
        }
        view.layer.map(visit)
        #expect(pictures.allSatisfy { $0 === pictures[0] })
        return pictures.first ?? nil
    }

    private func waitUntil(_ condition: () -> Bool) async throws {
        for _ in 0..<1000 where !condition() { try await Task.sleep(for: .milliseconds(10)) }
        #expect(condition())
    }

    @Test func eachFrameIsShownInEveryMirrorOfTheDisplay() async throws {
        let display = TestDisplay(width: 120, height: 240)
        let views = [mirror(), mirror()]
        defer { views.forEach { $0.stop() } }
        views.forEach { $0.show(display) }
        #expect(views.allSatisfy { picture(of: $0) == nil })
        for _ in 0..<3 {
            let surface = try display.send()
            try await waitUntil { views.allSatisfy { picture(of: $0) === surface } }
        }
        // A mirror that opens later begins with the newest one.
        let later = mirror()
        defer { later.stop() }
        later.show(display)
        #expect(picture(of: later) === display.latestFrame?.surface)
    }

    @Test func onlyTheDisplayThatIsShownNowSendsPictures() async throws {
        let cover = TestDisplay(width: 120, height: 240)
        let inner = TestDisplay(width: 240, height: 200)
        let view = mirror()
        view.show(cover)
        let first = try cover.send()
        try await waitUntil { picture(of: view) === first }
        // The new display is dark until its first frame, rather than showing the old one's picture.
        view.show(inner)
        #expect(picture(of: view) == nil)
        try cover.send()
        try await Task.sleep(for: .milliseconds(50))
        #expect(picture(of: view) == nil)
        let second = try inner.send()
        try await waitUntil { picture(of: view) === second }
        view.layout()
        #expect(view.drawnUprightDisplaySize == CGSize(width: 240, height: 200))
        view.stop()
        #expect(picture(of: view) == nil)
    }

    @Test func aDisplayThatChangedJustBeforeItWasLeftDoesNotComeBack() async throws {
        let former = TestDisplay(width: 120, height: 240)
        let next = TestDisplay(width: 240, height: 200)
        let view = mirror()
        defer { view.stop() }
        view.show(former)
        for _ in 0..<3 { try former.send() }
        try await waitUntil { picture(of: view) === former.latestFrame?.surface }
        former.turn()
        try former.send()
        // Not a suspension: what the view is told of the change waits for this.
        usleep(50_000)
        view.show(next)
        try await Task.sleep(for: .milliseconds(50))
        #expect(picture(of: view) == nil)
        // Its frames are shown although their numbers are lower.
        let shown = try next.send()
        try await waitUntil { picture(of: view) === shown }
    }

    @Test func aChangeFromBeforeTheScreenWasHiddenDoesNotBringItsPictureBack() async throws {
        let display = TestDisplay(width: 120, height: 240)
        let view = mirror()
        defer { view.stop() }
        view.show(display)
        try display.send()
        try await waitUntil { picture(of: view) != nil }
        display.turn()
        try display.send()
        usleep(50_000)
        view.configure(.init(hidesScreen: true))
        view.configure(.init())
        try await Task.sleep(for: .milliseconds(50))
        #expect(picture(of: view) == nil)
        // The device is drawn as it is now all the same.
        view.layout()
        #expect(view.drawnUprightDisplaySize == CGSize(width: 240, height: 120))
        let next = try display.send()
        try await waitUntil { picture(of: view) === next }
    }

    @Test func aDisplayThatTurnsIsDrawnAnewWithItsFirstTurnedFrame() async throws {
        let display = TestDisplay(width: 120, height: 240)
        let view = mirror()
        defer { view.stop() }
        view.show(display)
        try display.send()
        try await waitUntil { picture(of: view) != nil }
        view.layoutSubtreeIfNeeded()
        #expect(view.drawnUprightDisplaySize == CGSize(width: 120, height: 240))
        #expect(!view.needsLayout)
        display.turn()
        let turned = try display.send()
        try await waitUntil { picture(of: view) === turned }
        view.layoutSubtreeIfNeeded()
        #expect(view.drawnUprightDisplaySize == CGSize(width: 240, height: 120))
        let next = try display.send()
        try await waitUntil { picture(of: view) === next }
    }

    @Test func thePictureIsResampledForTheSizeItIsDrawnAt() async throws {
        let display = TestDisplay(width: 120, height: 240)
        let view = mirror()
        defer { view.stop() }
        func filters() -> [CALayerContentsFilter] {
            var found: [CALayerContentsFilter] = []
            func visit(_ layer: CALayer) {
                if let picture = layer as? PictureLayer { found.append(picture.picture.minificationFilter) }
                layer.sublayers?.forEach(visit)
            }
            view.layer.map(visit)
            return found
        }
        // Without a window there are two pixels to a point, so half size is one to one.
        view.configure(.init(zoom: .scale(0.5)))
        view.show(display)
        try display.send()
        try await waitUntil { picture(of: view) != nil }
        view.layout()
        #expect(filters() == [.nearest])
        // Another picture in the same place, without a layout.
        view.configure(.init(zoom: .scale(0.5), hidesScreen: true))
        view.configure(.init(zoom: .scale(0.5)))
        #expect(filters() == [.nearest])
        // The display's size changes with a frame of its own.
        display.turn()
        let turned = try display.send()
        try await waitUntil { picture(of: view) === turned }
        view.layout()
        #expect(filters() == [.nearest])
        view.configure(.init(zoom: .scale(0.2)))
        view.layout()
        #expect(filters() == [.trilinear])
    }

    @Test func theViewSaysAtWhichScaleThePictureIsShownPixelForPixel() {
        let view = mirror()
        defer { view.stop() }
        var scales: [CGFloat?] = []
        view.onPixelExactScaleChange = { scales.append($0) }
        // Without a window there are two pixels to a point, and the display has one to each of its own.
        view.show(TestDisplay(width: 120, height: 240))
        view.layout()
        view.configure(.init(zoom: .scale(0.7)))
        view.layout()
        #expect(scales == [0.5])
        view.show(nil)
        view.layout()
        #expect(scales == [0.5, nil])
    }

    /// A tool that shows the screen's pixels, and counts how often it was drawn.
    private final class PixelTool: CanvasPointerTool {
        let redrawsWithEachFrame: Bool
        private(set) var drawn = 0

        init(redrawsWithEachFrame: Bool) { self.redrawsWithEachFrame = redrawsWithEachFrame }

        func draw(in layer: CALayer, canvas: CanvasToolContext) { drawn += 1 }
    }

    @Test func aToolThatShowsPixelsIsDrawnAgainWithEachFrame() async throws {
        let display = TestDisplay(width: 120, height: 240)
        let view = mirror()
        defer { view.stop() }
        view.show(display)
        try display.send()
        try await waitUntil { picture(of: view) != nil }
        view.layout()

        let magnifier = PixelTool(redrawsWithEachFrame: true)
        view.pointerTool = magnifier
        for _ in 0..<3 {
            let before = magnifier.drawn
            try display.send()
            try await waitUntil { magnifier.drawn > before }
        }
        // One that shows none is not, nor is one that was put away.
        let ruler = PixelTool(redrawsWithEachFrame: false)
        view.pointerTool = ruler
        let before = (magnifier.drawn, ruler.drawn)
        let last = try display.send()
        try await waitUntil { picture(of: view) === last }
        try await Task.sleep(for: .milliseconds(30))
        #expect((magnifier.drawn, ruler.drawn) == before)
        // The one the mirror shows again starts with the frames that come from now on.
        view.pointerTool = magnifier
        let drawn = magnifier.drawn
        view.configure(.init(hidesScreen: true))
        view.configure(.init())
        try display.send()
        try await waitUntil { magnifier.drawn > drawn }
    }

    @Test func aMirrorThatIsNotStoppedLeavesNothingBehind() async throws {
        let display = TestDisplay(width: 120, height: 240)
        weak var gone: MirrorNSView?
        weak var tool: PixelTool?
        try await {
            let view = mirror()
            view.show(display)
            let magnifier = PixelTool(redrawsWithEachFrame: true)
            view.pointerTool = magnifier
            try display.send()
            try await waitUntil { picture(of: view) != nil }
            (gone, tool) = (view, magnifier)
        }()
        try await waitUntil { gone == nil && tool == nil }
        let surface = try display.send()
        try await Task.sleep(for: .milliseconds(30))
        // Only the display still has its newest frame.
        #expect(display.latestFrame?.surface === surface)
    }
}
