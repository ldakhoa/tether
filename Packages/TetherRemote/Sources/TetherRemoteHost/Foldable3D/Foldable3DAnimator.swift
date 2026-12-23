#if os(macOS)
import CoreGraphics
import Foundation
import simd
import TetherCore
import TetherRemoteKit

/// Drives the 3D iPhone Duo RealityKit shell, Device Hub springs, opening preview, outgoing panel
/// turn-away and projected meshes for one remote browser stream.
///
/// Matches the macOS app's `FoldableModelLayers` and `MirrorNSView` animation behaviour:
/// - Critically damped SmoothDamp springs for hinge (0.25 s), orientation (0.18 s), camera framing
///   (0.22 s) and hardware button presses (0.05 s in, 0.12 s out).
/// - Immediate `openingPreview` when unfolding from the closed cover display, keeping the cover's
///   picture turning away on its half while the inner display lights up.
/// - Springs stepped in fixed steps of animation time (`Foldable3DMotionClock`), each frame stamped
///   with the time it should be shown at, rendered at most a short lead ahead of real time and
///   flow-controlled by the browser's acknowledgements, followed by one full-Retina settled frame
///   (up to 2048 px) once all springs come to rest.
/// - The PNG encode of one frame overlaps the GPU render of the next; frames are sent in order.
@MainActor
final class Foldable3DAnimator {
    private let streamID: UInt32
    private let renderer: Foldable3DRenderer
    private var rig: Foldable3DRig { renderer.model.rig }
    private let statisticsLog: (@Sendable (String) -> Void)?
    private let liveCounts: HostLiveCounts
    private let send: @Sendable (HostMessage) -> Void

    struct Viewport: Equatable {
        var width: CGFloat
        var height: CGFloat
        var pixelsPerPoint: CGFloat
        var appearance: Foldable3DAppearance
    }

    private struct GridLayout: Equatable {
        var display: Foldable3DDisplay
        var displaySize: CGSize
        var screen: CGRect
        var canvas: CGSize
    }

    private struct BoundGrid {
        var grid: GridLayout
        var binding: Foldable3DGridBinding
    }

    private struct Outgoing {
        var binding: Foldable3DGridBinding
        var facingSign: CGFloat
        var incomingFacingSign: CGFloat
    }

    private struct OpeningPreview {
        var screenSize: CGSize
        var orientation: DeviceOrientation
    }

    private struct Pose: Equatable {
        var opening: Double
        var orientation: simd_quatf
        var camera: Foldable3DCamera
        var display: Foldable3DDisplay
        var showsOutgoing: Bool
        var previewingOpening: Bool
        var appearance: Foldable3DAppearance
        var presses: [Int: Double]
        var grid: GridLayout
        var viewSize: CGSize
        var pixels: Int
        var settled: Bool
    }

    private var viewport: Viewport
    private var actualDisplaySize: CGSize
    private var actualOrientation: DeviceOrientation
    private var targetHingeAngle: Double?
    /// Between `willFold(to:)` and `didFinishFold()`: the device's hinge is still easing toward
    /// the angle asked for, so the angles it reports on the way are not the shell's target.
    private var foldInFlight = false

    private var display = Foldable3DDisplay.cover
    private var gridLayout: GridLayout?
    private var boundGrids: [Foldable3DDisplay: BoundGrid] = [:]
    private var binding: Foldable3DGridBinding?
    private let buttonBinding: Foldable3DButtonBinding

    private var hinge = Foldable3DSpring.hinge(0)
    private var orientation = Foldable3DOrientationSpring(simd_quatf(ix: 0, iy: 0, iz: 0, r: 1))
    private var framing = Foldable3DSpring.zoom(1)
    private var framingFrom: Foldable3DCamera?
    private var framingTo: Foldable3DCamera?
    private var presses: [Int: Foldable3DSpring] = [:]
    private var pendingReleases: Set<Int> = []

    private var outgoing: Outgoing?
    private var openingPreview: OpeningPreview?
    private var openingPreviewTimeout: Task<Void, Never>?
    private var lastSignedArea: CGFloat?

    private var hasSentFirstFrame = false
    private var drawnPose: Pose?
    /// A pose is being drawn on the GPU.
    private var isRendering = false
    /// Drawn shells waiting for their encode and send.
    private var encodesInFlight = 0
    /// Frames rendered or being rendered that have not been sent yet.
    private var unsentFrames: UInt64 = 0
    /// Sends the encoded shells in the order they were drawn.
    private var sendChain: Task<Void, Never>?
    private var needsRender = false
    private var stopped = false
    /// Whether the shell stands still, while the stream that would replace this one is being taken.
    private(set) var isPaused = false

    private var sequence: UInt64 = 0
    private var ackedSequence: UInt64 = 0
    private var clock = Foldable3DMotionClock()
    /// Wakes the motion up when the next step comes within the lead, or when acknowledgements
    /// have stopped for too long.
    private var wakeTask: Task<Void, Never>?
    /// Since when flow control has held the next moving frame back.
    private var ackBlockedSince: UInt64?
    private var renderWait: (began: UInt64, attempts: Int)?
    private var ackWait: (began: UInt64, attempts: Int)?
    private var pendingAckTimes: [UInt64: UInt64] = [:]

    /// Maximum unacknowledged motion frames in flight. It covers the frames rendered up to the
    /// clock's lead ahead plus those on the way, so a local network keeps every 60 Hz step while
    /// slower links fall behind and skip steps instead of building latency.
    static let maxInFlight: UInt64 = 6
    /// At most this many drawn shells wait for their encode, so the renderer's ring of three
    /// surfaces always has a free one for the next draw.
    private static let maxEncodesInFlight = 2
    /// When acknowledgements stop for this long while the shell moves (a page that went away or
    /// stalled), the springs go on to real time without rendering, so the settled frame still
    /// goes out.
    private static let ackStallMicros: UInt64 = 300_000
    private static let minimumPressDepth = 0.6
    private static let viewMargin: CGFloat = 16
    private static let innerDisplayMinimumWidth: CGFloat = 560
    /// The largest side of a moving shell, in pixels: as sharp as the page's stage at 2x allows
    /// while its draw, crop and encode stay well within one 60 Hz step.
    static let maxMotionPixels = 1280

    init(
        streamID: UInt32,
        model: Foldable3DModel,
        viewport: Viewport,
        displaySize: CGSize,
        orientation: DeviceOrientation,
        hingeAngle: Double?,
        statisticsLog: (@Sendable (String) -> Void)? = nil,
        liveCounts: HostLiveCounts = .unowned,
        send: @escaping @Sendable (HostMessage) -> Void
    ) throws {
        self.streamID = streamID
        self.liveCounts = liveCounts
        self.renderer = try Foldable3DRenderer(model: model, liveCounts: liveCounts)
        self.buttonBinding = Foldable3DButtonBinding(rig: model.rig)
        self.viewport = viewport
        self.actualDisplaySize = displaySize
        self.actualOrientation = orientation
        self.targetHingeAngle = hingeAngle
        self.send = send
        self.statisticsLog = statisticsLog
        renderer.setAppearance(viewport.appearance)
        liveCounts.add(.animators)
        liveCounts.add(.runningAnimators)
        recomputeLayout(animated: false)
    }

    isolated deinit {
        liveCounts.remove(.animators)
        if !stopped { liveCounts.remove(.runningAnimators) }
        if clock.isRunning { liveCounts.remove(.loops) }
    }

    var isMoving: Bool {
        !(hinge.isSettled && orientation.isSettled && framing.isSettled && presses.values.allSatisfy(\.isSettled))
    }

    var drawnHingeAngle: Double { hinge.value }

    func stop() {
        guard !stopped else { return }
        stopped = true
        liveCounts.remove(.runningAnimators)
        endMotion()
        openingPreviewTimeout?.cancel()
        openingPreviewTimeout = nil
    }

    /// Draws nothing until `resume()`, but goes on taking in what the device does and what the browser
    /// asks for.
    func pause() {
        guard !stopped, !isPaused else { return }
        isPaused = true
        endMotion()
        renderWait = nil
        ackWait = nil
    }

    /// Goes on from the pose drawn last to where the device is now. The browser may never have got the
    /// frames sent last: they are not waited for, and the pose is sent even when it is the same.
    func resume() {
        guard !stopped else { return }
        isPaused = false
        ackedSequence = sequence
        pendingAckTimes.removeAll()
        drawnPose = nil
        scheduleRender()
    }

    func updateViewport(_ next: Viewport) {
        guard !stopped, next != viewport else { return }
        viewport = next
        renderer.setAppearance(next.appearance)
        recomputeLayout(animated: false)
    }

    /// Called before `session.fold` completes so the 3D model begins moving right away, matching
    /// `MirrorNSView.updateOpeningPreview`.
    func willFold(to target: RemoteFoldTarget) {
        guard !stopped else { return }
        let angle: Double?
        switch target {
        case .posture(let posture): angle = posture.devicePosture.presetAngle
        case .hingeAngle(let degrees): angle = min(max(degrees, 0), 180)
        }
        guard let angle else { return }
        targetHingeAngle = angle
        foldInFlight = true
        let actualKind = Self.displayKind(for: actualDisplaySize)
        let wantsInner = DevicePosture.showsInnerDisplay(hingeAngle: angle, showingInner: openingPreview != nil || actualKind == .inner)
        if actualKind == .cover, wantsInner, openingPreview == nil {
            let unit = min(actualDisplaySize.width, actualDisplaySize.height) / 466
            openingPreview = OpeningPreview(
                screenSize: CGSize(width: 669 * unit, height: 951 * unit),
                orientation: actualOrientation.turned(by: .landscapeRight)
            )
            scheduleOpeningPreviewTimeout()
        } else if !wantsInner, openingPreview != nil {
            cancelOpeningPreview()
        }
        recomputeLayout(animated: true)
    }

    /// Reverts any optimistic opening preview when a fold command fails.
    func didFailFold() {
        foldInFlight = false
        guard !stopped, openingPreview != nil else { return }
        cancelOpeningPreview()
        recomputeLayout(animated: true)
    }

    /// The device reached the posture asked for: its reported angle is the shell's target again.
    func didFinishFold() {
        foldInFlight = false
    }

    /// Called when the host reports a new live display size, orientation or posture from the device.
    /// While a fold asked for here is under way, the angle reported is where the device's hinge
    /// has got to, behind the shell that already moves toward the angle asked for: following it
    /// would stop the shell and start it again with each reading.
    func updateDevice(displaySize: CGSize, orientation: DeviceOrientation, hingeAngle: Double?, switchedDisplay: Bool) {
        guard !stopped else { return }
        let displayChanged = switchedDisplay || Self.displayKind(for: displaySize) != Self.displayKind(for: actualDisplaySize)
        actualDisplaySize = displaySize
        actualOrientation = orientation
        if let hingeAngle, !foldInFlight { targetHingeAngle = hingeAngle }
        if displayChanged, openingPreview != nil {
            // The real inner display arrived (or went back to cover): end the preview seamlessly.
            cancelOpeningPreview()
        }
        recomputeLayout(animated: hasSentFirstFrame)
    }

    /// Animates pressing and releasing one of the hardware buttons on the 3D body.
    func triggerButton(_ button: RemoteButton) {
        // A press while the shell stands still is over by the time it moves again.
        guard !stopped, !isPaused, let joint = buttonBinding.matches.first(where: { $0.button == button })?.rigButton.joint else { return }
        let existing = presses[joint]
        presses[joint] = .press(from: existing?.value ?? 0, velocity: existing?.velocity ?? 0)
        pendingReleases.insert(joint)
        scheduleRender()
    }

    func ack(sequence: UInt64) {
        guard !stopped, sequence <= self.sequence else { return }
        if sequence > ackedSequence {
            ackedSequence = sequence
            if let statisticsLog {
                let now = RemoteClock.nowMicros()
                for (acknowledged, since) in pendingAckTimes where acknowledged <= sequence {
                    statisticsLog("model ack \(streamID) \(acknowledged) \(now - since)")
                    pendingAckTimes.removeValue(forKey: acknowledged)
                }
            }
        }
        if needsRender && !isRendering {
            needsRender = false
            scheduleRender()
        }
    }

    /// Advances all springs by `steps` steps of the animation clock.
    private func advance(steps: Int) {
        let dt = 1 / Double(Foldable3DMotionClock.stepsPerSecond)
        for _ in 0..<max(steps, 1) {
            hinge.step(dt)
            framing.step(dt)
            orientation.step(dt)
            stepPresses(dt)
        }
    }

    // MARK: Layout & Springs

    private static func displayKind(for size: CGSize) -> Foldable3DDisplay {
        min(size.width, size.height) >= innerDisplayMinimumWidth ? .inner : .cover
    }

    private func scheduleOpeningPreviewTimeout() {
        openingPreviewTimeout?.cancel()
        openingPreviewTimeout = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(3))
            guard let self, !Task.isCancelled, self.openingPreview != nil else { return }
            self.cancelOpeningPreview()
            self.recomputeLayout(animated: true)
        }
    }

    private func cancelOpeningPreview() {
        openingPreview = nil
        openingPreviewTimeout?.cancel()
        openingPreviewTimeout = nil
    }

    private var currentCamera: Foldable3DCamera? {
        guard let from = framingFrom, let to = framingTo else { return nil }
        return Foldable3DCamera.mix(from, to, CGFloat(framing.value))
    }

    private var pressDepths: [Int: Double] {
        presses.compactMapValues { spring in
            let depth = min(max(spring.value, 0), 1)
            return depth > 0 ? depth : nil
        }
    }

    private func stepPresses(_ dt: Double) {
        for joint in Array(presses.keys) {
            guard var spring = presses[joint] else { continue }
            spring.step(dt)
            if pendingReleases.contains(joint), spring.value >= Self.minimumPressDepth {
                pendingReleases.remove(joint)
                spring = .release(from: spring.value, velocity: spring.velocity)
            }
            presses[joint] = spring.target < 0 && spring.isSettled ? nil : spring
        }
    }

    private func recomputeLayout(animated: Bool) {
        guard viewport.width > 0, viewport.height > 0 else { return }
        let drawnSize = openingPreview?.screenSize ?? actualDisplaySize
        let drawnOrientation = openingPreview?.orientation ?? actualOrientation
        guard drawnSize.width > 0, drawnSize.height > 0 else { return }

        let nextDisplay = Self.displayKind(for: drawnSize)
        let quarterTurns = drawnOrientation.quarterTurnsToUpright
        let metrics = Self.compute2DMetrics(
            display: nextDisplay,
            pointSize: drawnSize,
            quarterTurns: quarterTurns,
            viewSize: CGSize(width: viewport.width, height: viewport.height)
        )
        guard metrics.scale > 0 else { return }

        let grid = GridLayout(
            display: nextDisplay,
            displaySize: drawnSize,
            screen: metrics.screenInCanvas,
            canvas: metrics.canvasSize
        )

        let leaving = animated && hasSentFirstFrame && nextDisplay != self.display ? binding : nil
        let changesOutgoing = !animated || (hasSentFirstFrame && nextDisplay != self.display)

        if grid != gridLayout {
            let bound: BoundGrid
            if let kept = boundGrids[nextDisplay], kept.grid == grid {
                bound = kept
            } else {
                bound = BoundGrid(
                    grid: grid,
                    binding: Foldable3DGridBinding(
                        rig: rig, display: nextDisplay, displaySize: grid.displaySize,
                        screenInCanvas: grid.screen, canvasSize: grid.canvas
                    )
                )
                boundGrids[nextDisplay] = bound
            }
            gridLayout = grid
            binding = bound.binding
        }

        let camera = Foldable3DCamera.framing(
            rig: rig,
            display: nextDisplay,
            quarterTurns: quarterTurns,
            pointsPerMetre: metrics.scale * nextDisplay.pointsPerMetre(displaySize: drawnSize, rig: rig),
            screenCenter: metrics.screenCenter
        )

        let first = !hasSentFirstFrame
        let changedDisplay = nextDisplay != self.display
        self.display = nextDisplay
        renderer.setActiveDisplay(nextDisplay)

        hinge.target = min(max(targetHingeAngle ?? nextDisplay.referenceOpening, 0), 180)
        orientation.target = Foldable3DScene.orientation(for: nextDisplay, quarterTurns: quarterTurns)

        if animated, changedDisplay, !first, let current = currentCamera {
            framingFrom = current
            framingTo = camera
            framing = .zoom(0)
            framing.target = 1
        } else if !animated || framing.isSettled || first {
            framingFrom = camera
            framingTo = camera
            framing = .zoom(1)
        } else {
            framingTo = camera
        }

        if !animated || first {
            hinge = .hinge(hinge.target)
            orientation = Foldable3DOrientationSpring(orientation.target)
        }

        if let leaving, leaving.display != nextDisplay, let facing = lastSignedArea, facing != 0,
           let binding, let destCamera = framingTo {
            let settled = binding.project(rig: rig, opening: hinge.target, orientation: orientation.target, camera: destCamera)
            outgoing = Outgoing(
                binding: leaving,
                facingSign: facing < 0 ? -1 : 1,
                incomingFacingSign: settled.signedArea < 0 ? -1 : 1
            )
            renderer.keepsShowing = leaving.display
        } else if changesOutgoing {
            endOutgoing()
        }

        scheduleRender()
    }

    private func showsOutgoing(_ outgoing: Outgoing, outgoingSignedArea: CGFloat, incomingSignedArea: CGFloat) -> Bool {
        if hinge.isSettled && orientation.isSettled { return false }
        if outgoing.binding.display == .inner {
            return incomingSignedArea * outgoing.incomingFacingSign <= 0
        }
        return outgoingSignedArea * outgoing.facingSign > 0
    }

    private func endOutgoing() {
        outgoing = nil
        renderer.keepsShowing = nil
    }

    // MARK: Motion

    private func endMotion() {
        wakeTask?.cancel()
        wakeTask = nil
        ackBlockedSince = nil
        if clock.isRunning {
            clock.end()
            liveCounts.remove(.loops)
        }
    }

    private func wake(atMicros time: UInt64) {
        wakeTask?.cancel()
        wakeTask = Task { @MainActor [weak self] in
            let now = RemoteClock.nowMicros()
            if time > now {
                try? await Task.sleep(for: .microseconds(time - now), tolerance: .microseconds(500))
            }
            guard let self, !Task.isCancelled, !self.stopped else { return }
            self.wakeTask = nil
            self.scheduleRender()
        }
    }

    /// Acknowledgements stopped while the shell moves: step the springs to real time without
    /// rendering, so that once they rest the settled frame, which flow control lets through,
    /// still goes out.
    private func catchUpWithoutRendering() {
        let now = RemoteClock.nowMicros()
        while clock.isRunning, isMoving, case .render(let steps) = clock.next(nowMicros: now) {
            advance(steps: steps)
            _ = clock.take(steps: steps)
        }
    }

    // MARK: Rendering

    /// Renders what comes next: the next step of a motion when its time is within the lead and the
    /// pipeline and flow control have room, or the pose at rest when something changed.
    private func scheduleRender() {
        guard !stopped, !isPaused else { return }
        let poseTime = statisticsLog == nil ? 0 : RemoteClock.nowMicros()
        if isRendering || encodesInFlight >= Self.maxEncodesInFlight {
            if isMoving, poseTime != 0 {
                if renderWait == nil { renderWait = (poseTime, 0) }
                renderWait?.attempts += 1
            }
            needsRender = true
            return
        }
        if let wait = renderWait {
            statisticsLog?("model wait \(streamID) render \(poseTime) \(poseTime - wait.began) \(wait.attempts)")
            renderWait = nil
        }

        var settled = !isMoving
        var stamp: UInt64
        if settled && !clock.isRunning {
            stamp = 0
        } else {
            let now = RemoteClock.nowMicros()
            if !clock.isRunning {
                clock.begin(nowMicros: now)
                liveCounts.add(.loops)
            }
            // Flow control during motion; settled frames always go through.
            if sequence + unsentFrames - min(ackedSequence, sequence) >= Self.maxInFlight {
                if poseTime != 0 {
                    if ackWait == nil { ackWait = (poseTime, 0) }
                    ackWait?.attempts += 1
                }
                let blockedSince = ackBlockedSince ?? now
                ackBlockedSince = blockedSince
                needsRender = true
                guard now - blockedSince >= Self.ackStallMicros else {
                    wake(atMicros: blockedSince + Self.ackStallMicros)
                    return
                }
                catchUpWithoutRendering()
                if isMoving {
                    wake(atMicros: now + Self.ackStallMicros)
                    return
                }
                needsRender = false
                settled = true
            }
            ackBlockedSince = nil
            if let wait = ackWait {
                statisticsLog?("model wait \(streamID) ack \(poseTime) \(poseTime - wait.began) \(wait.attempts)")
                ackWait = nil
            }
            if !settled {
                switch clock.next(nowMicros: now) {
                case .wait(let time):
                    wake(atMicros: time)
                    return
                case .render(let steps):
                    advance(steps: steps)
                    stamp = clock.take(steps: steps)
                    settled = !isMoving
                    statisticsLog?("model tick \(streamID) \(now) \(steps) \(stamp)")
                }
            } else {
                stamp = clock.take(steps: 0)
            }
        }
        if settled {
            endMotion()
            if stamp == 0 { stamp = clock.stamp(nowMicros: RemoteClock.nowMicros()) }
        }

        guard let binding, let camera = currentCamera, let grid = gridLayout else { return }
        let opening = hinge.value
        let turn = orientation.value
        let activeProjected = binding.project(rig: rig, opening: opening, orientation: turn, camera: camera, moving: !settled)
        lastSignedArea = activeProjected.signedArea

        var outgoingMesh: RemoteFoldableScreenMesh?
        if let outgoing {
            let outProjected = outgoing.binding.project(rig: rig, opening: opening, orientation: turn, camera: camera, moving: !settled)
            if showsOutgoing(outgoing, outgoingSignedArea: outProjected.signedArea, incomingSignedArea: activeProjected.signedArea) {
                outgoingMesh = outProjected.mesh
            } else {
                endOutgoing()
            }
        }

        let r = Double(renderer.radius), d = Double(Foldable3DScene.cameraDistance)
        let side = 2 * camera.focalLength * CGFloat(r / (d * d - r * r).squareRoot()) * 1.02 + 4
        let square = CGRect(x: camera.principalPoint.x - side / 2, y: camera.principalPoint.y - side / 2, width: side, height: side)
        let dpr = min(max(viewport.pixelsPerPoint, 1), 3)
        let effectiveScale = settled ? dpr : min(dpr, 2.0)
        let maxPx = settled ? Foldable3DRenderer.maximumPixels : Self.maxMotionPixels
        let pixels = min(max(Int((side * effectiveScale).rounded(.up)), 32), maxPx)

        let depths = pressDepths
        let pose = Pose(
            opening: opening, orientation: turn, camera: camera, display: display,
            showsOutgoing: outgoingMesh != nil, previewingOpening: openingPreview != nil,
            appearance: renderer.appearance, presses: depths, grid: grid,
            viewSize: CGSize(width: viewport.width, height: viewport.height),
            pixels: pixels, settled: settled
        )
        guard pose != drawnPose else {
            // Nothing visible changed in this step: go on to the next one.
            if clock.isRunning { scheduleRender() }
            return
        }

        var buttonRegions: [RemoteFoldableButtonRegion] = []
        if !buttonBinding.matches.isEmpty {
            let skin = rig.skinMatrices(for: rig.localPoses(atClipTime: rig.clipTime(forOpening: opening), presses: depths))
            buttonRegions = buttonBinding.regions(rig: rig, skin: skin, opening: opening, orientation: turn, camera: camera)
        }

        isRendering = true
        unsentFrames += 1
        drawnPose = pose
        let activeDisplayKind = display.remoteKind
        let isPreviewing = openingPreview != nil
        let viewWidth = Float(viewport.width)
        let viewHeight = Float(viewport.height)
        var meshes = [activeProjected.mesh]
        if let outgoingMesh { meshes.append(outgoingMesh) }

        let liveCounts = self.liveCounts
        liveCounts.add(.renders)
        Task { @MainActor [weak self] in
            guard let self else {
                liveCounts.remove(.renders)
                return
            }
            let renderStart = poseTime == 0 ? 0 : RemoteClock.nowMicros()
            let drawn = await self.renderer.draw(
                opening: opening, orientation: turn, camera: camera, square: square, pixels: pixels, presses: depths, measure: poseTime != 0
            )
            self.isRendering = false
            guard let drawn, !self.stopped else {
                liveCounts.remove(.renders)
                self.unsentFrames -= 1
                if drawn == nil { self.drawnPose = nil }
                self.renderNextIfNeeded()
                return
            }
            // Encode off the main actor while the next pose is drawn; send in drawing order.
            self.encodesInFlight += 1
            let encoding = Task.detached(priority: .userInitiated) { drawn.encode() }
            let previous = self.sendChain
            self.sendChain = Task { @MainActor [weak self] in
                let shell = await encoding.value
                await previous?.value
                defer { liveCounts.remove(.renders) }
                guard let self else { return }
                self.encodesInFlight -= 1
                self.unsentFrames -= 1
                if !self.stopped, let shell {
                    self.hasSentFirstFrame = true
                    self.sequence += 1
                    let frame = RemoteFoldableModelFrame(
                        streamId: self.streamID,
                        sequence: self.sequence,
                        activeDisplay: activeDisplayKind,
                        previewingOpening: isPreviewing,
                        hingeAngle: Float(opening),
                        settled: settled,
                        viewWidth: viewWidth,
                        viewHeight: viewHeight,
                        shellPng: shell.png,
                        shellX: Float(shell.rect.minX),
                        shellY: Float(shell.rect.minY),
                        shellWidth: Float(shell.rect.width),
                        shellHeight: Float(shell.rect.height),
                        meshes: meshes,
                        buttons: buttonRegions,
                        presentationMicros: stamp
                    )
                    let sendStart = poseTime == 0 ? 0 : RemoteClock.nowMicros()
                    self.send(.foldableModelFrame(frame))
                    if let log = self.statisticsLog, let timing = shell.timing {
                        let sent = RemoteClock.nowMicros()
                        if !settled { self.pendingAckTimes[self.sequence] = sent }
                        log("model frame \(self.streamID) \(self.sequence) \(poseTime) \(renderStart) "
                            + "\(timing.gpuStart) \(timing.gpuEnd) \(timing.scanStart) \(timing.scanEnd) \(timing.encodeEnd) "
                            + "\(sendStart) \(sent) \(self.sequence - min(self.sequence, self.ackedSequence)) \(stamp) \(pixels)")
                    }
                } else if shell == nil {
                    self.drawnPose = nil
                }
                self.renderNextIfNeeded()
            }
            self.renderNextIfNeeded()
        }
    }

    /// Goes on with what waited for the pipeline: a change asked for meanwhile, or the next step.
    private func renderNextIfNeeded() {
        guard !stopped else { return }
        if needsRender || clock.isRunning {
            needsRender = false
            scheduleRender()
        }
    }

    // MARK: 2D Framing Reference (matches DeviceShape & frame.js)

    private struct FrameMetrics {
        var scale: CGFloat
        var screenInCanvas: CGRect
        var canvasSize: CGSize
        var screenCenter: CGPoint
    }

    private static func compute2DMetrics(
        display: Foldable3DDisplay, pointSize: CGSize, quarterTurns: Int, viewSize: CGSize
    ) -> FrameMetrics {
        let short = min(pointSize.width, pointSize.height)
        let insets: (top: CGFloat, right: CGFloat, bottom: CGFloat, left: CGFloat)
        let buttonDepth: CGFloat = 4
        let margin: CGFloat = buttonDepth + 1

        if display == .cover {
            let u = short / 466
            insets = (14 * u, 22 * u, 14 * u, 26 * u)
        } else {
            let u = short / 669
            insets = (17 * u, 17 * u, 17 * u, 17 * u)
        }

        let bodyW = insets.left + pointSize.width + insets.right
        let bodyH = insets.top + pointSize.height + insets.bottom
        let canvasW = bodyW + 2 * margin
        let canvasH = bodyH + 2 * margin
        let screenInCanvas = CGRect(x: margin + insets.left, y: margin + insets.top, width: pointSize.width, height: pointSize.height)

        let quarter = ((quarterTurns % 4) + 4) % 4
        let uprightBodyW = quarter % 2 == 0 ? bodyW : bodyH
        let uprightBodyH = quarter % 2 == 0 ? bodyH : bodyW

        let room = min(Self.viewMargin, min(viewSize.width, viewSize.height) / 8)
        let scale = max(0, min((viewSize.width - 2 * room) / uprightBodyW, (viewSize.height - 2 * room) / uprightBodyH))

        // Screen rect inside body, rotated clockwise by `quarter` turns.
        var sx = insets.left
        var sy = insets.top
        var sw = pointSize.width
        var sh = pointSize.height
        var bw = bodyW
        var bh = bodyH
        for _ in 0..<quarter {
            (sx, sy, sw, sh) = (bh - sy - sh, sx, sh, sw)
            (bw, bh) = (bh, bw)
        }
        let originX = (viewSize.width - bw * scale) / 2
        let originY = (viewSize.height - bh * scale) / 2
        let screenCenter = CGPoint(
            x: originX + (sx + sw / 2) * scale,
            y: originY + (sy + sh / 2) * scale
        )

        return FrameMetrics(
            scale: scale,
            screenInCanvas: screenInCanvas,
            canvasSize: CGSize(width: canvasW, height: canvasH),
            screenCenter: screenCenter
        )
    }
}
#endif
