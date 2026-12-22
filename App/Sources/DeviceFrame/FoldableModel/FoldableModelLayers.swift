import AppKit
import QuartzCore
import simd
import TetherPresentation

/// Draws the foldable iPhone with Xcode's model, moving as Device Hub moves it.
///
/// `layer` covers the mirror view, in view points. It holds the live picture (`screenLayer`),
/// warped onto the active screen panel with a mesh transform, under the rendered model, whose
/// screens are holes; then the touch indicators. When the device opens from its cover display or
/// closes onto it, `outgoingLayer` keeps the last picture of the display left on its panel until
/// that half has turned away, as Device Hub does. Each picture is masked to its panel's rounded outline before it is warped, so its square corners
/// never show beside the model's rounder ones. The hinge, the turn and the framing each follow
/// one of Device Hub's springs, stepped once per display frame while any of them is moving; the
/// model is rendered again only when one of them, the layout or the screen in use changes.
@MainActor
final class FoldableModelLayers: NSObject {
    let layer = CALayer()
    /// Where the display's picture goes, in native orientation.
    let screenLayer = CALayer()
    /// The last picture of the display just left, on its panel while that half turns away.
    let outgoingLayer = CALayer()
    /// Carry the mesh transforms, which warp the pictures inside them with their masks.
    private let screenMeshLayer = CALayer()
    private let outgoingMeshLayer = CALayer()
    /// The panels' outlines in picture space, masking the pictures.
    private let screenMask = CALayer()
    private let outgoingMask = CALayer()
    /// The mesh last put on `screenMeshLayer`, for the outgoing picture to start from.
    private var screenMesh: AnyObject?
    private let renderLayer = CALayer()
    private let dotsLayer = CALayer()
    private let renderer: FoldableRenderer
    private var rig: FoldableRig { renderer.model.rig }
    private weak var view: NSView?
    private var link: CADisplayLink?
    private var lastStep: CFTimeInterval?

    private struct GridLayout: Equatable {
        var display: FoldableDisplay
        var displaySize: CGSize
        var screen: CGRect
        var canvas: CGSize
        var buttons: [FoldableButtonPlace]
    }

    private var gridLayout: GridLayout?
    /// A display's grid bound to the model, with its panel's outline as a mask.
    private struct BoundGrid {
        var grid: GridLayout
        var binding: FoldableGridBinding
        var buttons: FoldableButtonBinding
        var mask: CGImage?
    }

    /// The last grid bound for each display.
    private var boundGrids: [FoldableDisplay: BoundGrid] = [:]

    /// `bound`'s mask, when it was drawn for the same display size as `grid`'s.
    private func kept(_ bound: BoundGrid?, hasMaskFor grid: GridLayout) -> CGImage? {
        guard let bound, bound.grid.displaySize == grid.displaySize else { return nil }
        return bound.mask
    }

    private var binding: FoldableGridBinding?
    private var buttonBinding: FoldableButtonBinding?
    private var display = FoldableDisplay.inner
    private var hinge = FoldableSpring.hinge(180)
    private var orientation = FoldableOrientationSpring(simd_quatf(ix: 0, iy: 0, iz: 0, r: 1))
    /// From `framingFrom` (0) to `framingTo` (1): a change of screen moves the camera too.
    private var framing = FoldableSpring.zoom(1)
    /// The hardware buttons going in or out, by joint, as Device Hub's press springs move them.
    private var presses: [Int: FoldableSpring] = [:]
    /// Buttons let go before they were pushed in `minimumPressDepth`: they come out once there.
    private var pendingReleases: Set<Int> = []
    private var framingFrom: FoldableCamera?
    private var framingTo: FoldableCamera?
    private var pixelsPerPoint: CGFloat = 2
    private var isRendering = false
    private var needsRender = false
    /// Counts changes to what a frame puts on screen besides the pose (the display, the outgoing
    /// picture): a frame asked for before one of them is not shown, as its screen mesh and
    /// panels no longer match the layers.
    private var presentation = 0

    /// What a frame was drawn from: nothing to draw again while it stays the same.
    private struct Pose: Equatable {
        var opening: Double
        var orientation: simd_quatf
        var camera: FoldableCamera
        var display: FoldableDisplay
        var showsOutgoing: Bool
        var appearance: FoldableAppearance
        var presses: [Int: Double]
        var grid: GridLayout
        var bounds: CGRect
        var pixelsPerPoint: CGFloat
    }

    private var drawnPose: Pose?

    /// The last picture of the display being left, for its half to carry away as the device
    /// opens or closes; nil when there is none to show. Set it before the update that changes the
    /// display.
    var outgoingPicture: PictureLayer? {
        didSet {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            PictureLayer.set(outgoingPicture, in: outgoingLayer)
            CATransaction.commit()
            if outgoingPicture == nil, outgoing != nil { endOutgoing() }
        }
    }

    /// The panel of the display left, while its picture turns away: its grid, the sign of its
    /// area when it faced the camera, and the sign the new display's area will have once that
    /// one faces the camera.
    private struct Outgoing {
        var binding: FoldableGridBinding
        var facingSign: CGFloat
        var incomingFacingSign: CGFloat
    }

    private var outgoing: Outgoing?

    /// The grid as last drawn, for mapping input; nil until the first frame is drawn.
    private(set) var projection: FoldableProjection?
    /// Called after each drawn frame, with `projection` up to date.
    var onFrame: (() -> Void)?

    /// `view` gives the frame clock; without one, `advance(by:)` drives the motion.
    init(model: FoldableModel, view: NSView?) throws {
        renderer = try FoldableRenderer(model: model)
        self.view = view
        super.init()
        for sublayer in [screenMeshLayer, outgoingMeshLayer, renderLayer, dotsLayer] {
            sublayer.anchorPoint = .zero
            layer.addSublayer(sublayer)
        }
        for (picture, container, mask) in [(screenLayer, screenMeshLayer, screenMask), (outgoingLayer, outgoingMeshLayer, outgoingMask)] {
            picture.anchorPoint = .zero
            mask.anchorPoint = .zero
            mask.contentsGravity = .resize
            picture.mask = mask
            container.addSublayer(picture)
        }
        layer.anchorPoint = .zero
        screenLayer.backgroundColor = CGColor(gray: 0, alpha: 1)
        screenLayer.contentsGravity = .resize
        screenLayer.minificationFilter = .trilinear
        screenLayer.magnificationFilter = .linear
        outgoingLayer.contentsGravity = .resize
        outgoingLayer.minificationFilter = .trilinear
        outgoingLayer.magnificationFilter = .linear
        // Hidden until they have a mesh: unwarped they would cover the view.
        screenMeshLayer.isHidden = true
        outgoingMeshLayer.isHidden = true
    }

    isolated deinit {
        link?.invalidate()
    }

    /// Stops the frame clock.
    func stop() {
        link?.invalidate()
        link = nil
        lastStep = nil
    }

    /// Where and how big the mirror lays the device out: the 2D drawing's numbers
    /// (`MirrorGeometry`), which the model's framing follows.
    struct Layout: Equatable {
        var display: FoldableDisplay
        /// The drawn orientation's quarter turns to upright.
        var quarterTurns: Int
        var displaySize: CGSize
        var screenInCanvas: CGRect
        var canvasSize: CGSize
        /// View points per device point.
        var scale: CGFloat
        /// The centre of the 2D drawing's screen, in view points.
        var screenCenter: CGPoint
        var viewSize: CGSize
        var pixelsPerPoint: CGFloat
        /// The 2D drawing's buttons, which clicks find on the model's.
        var buttons: [FoldableButtonPlace] = []
    }

    /// Shows the layout's display facing the camera, folded to `hingeAngle` (nil: flat for the
    /// inner display, closed for the cover), easing there with Device Hub's springs when
    /// `animated`.
    func update(_ layout: Layout, hingeAngle: Double?, animated: Bool) {
        guard layout.scale > 0, layout.viewSize.width > 0, layout.viewSize.height > 0 else { return }
        let display = layout.display
        pixelsPerPoint = layout.pixelsPerPoint
        let bounds = CGRect(origin: .zero, size: layout.viewSize)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        layer.frame = bounds
        for sublayer in [screenMeshLayer, outgoingMeshLayer, screenLayer, outgoingLayer, screenMask, outgoingMask, dotsLayer] {
            sublayer.frame = bounds
        }
        // A layer with a mesh transform is flattened to a bitmap before it is warped, at its
        // bounds times this scale: left at 1, a Retina screen shows the picture at half its
        // sharpness.
        for meshLayer in [screenMeshLayer, outgoingMeshLayer] {
            meshLayer.rasterizationScale = layout.pixelsPerPoint
        }
        CATransaction.commit()

        let grid = GridLayout(display: display, displaySize: layout.displaySize, screen: layout.screenInCanvas, canvas: layout.canvasSize,
                              buttons: layout.buttons)
        // The display being left, when the device turns from it to the new one.
        let leaving = animated && projection != nil && display != self.display ? binding : nil
        let changesOutgoing = !animated || (projection != nil && display != self.display)
        // The outline the leaving picture is clipped to, before the new display's replaces it.
        let leavingMask = screenMask.contents
        if grid != gridLayout {
            // Each display's grid is kept, so folding back and forth does not work it out again.
            let bound: BoundGrid
            if let kept = boundGrids[display], kept.grid == grid {
                bound = kept
            } else {
                let mask = kept(boundGrids[display], hasMaskFor: grid)
                    ?? Self.outlineMask(for: display, displaySize: grid.displaySize, rig: rig)
                bound = BoundGrid(
                    grid: grid,
                    binding: FoldableGridBinding(rig: rig, display: display, displaySize: grid.displaySize, screenInCanvas: grid.screen,
                                                 canvasSize: grid.canvas),
                    buttons: FoldableButtonBinding(rig: rig, display: display, displaySize: grid.displaySize, screenInCanvas: grid.screen,
                                                   places: grid.buttons),
                    mask: mask)
                boundGrids[display] = bound
            }
            if grid.display != gridLayout?.display || grid.displaySize != gridLayout?.displaySize {
                CATransaction.begin()
                CATransaction.setDisableActions(true)
                screenMask.contents = bound.mask
                CATransaction.commit()
            }
            gridLayout = grid
            binding = bound.binding
            buttonBinding = bound.buttons
        }
        let camera = FoldableCamera.framing(
            rig: rig, display: display, quarterTurns: layout.quarterTurns,
            pointsPerMetre: layout.scale * display.pointsPerMetre(displaySize: layout.displaySize, rig: rig),
            screenCenter: layout.screenCenter
        )
        let first = projection == nil && !isRendering
        let changedDisplay = display != self.display
        if changedDisplay { presentation += 1 }
        self.display = display
        renderer.setActiveDisplay(display)

        hinge.target = min(max(hingeAngle ?? display.referenceOpening, 0), 180)
        orientation.target = FoldableScene.orientation(for: display, quarterTurns: layout.quarterTurns)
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
            orientation = FoldableOrientationSpring(orientation.target)
        }
        if let leaving, outgoingPicture != nil, leaving.display != display, let facing = projection?.screenSignedArea, facing != 0,
           let binding, let camera = framingTo {
            // Where the new display ends up, facing the camera: the sign its area has then.
            let settled = binding.project(rig: rig, opening: hinge.target, orientation: orientation.target, camera: camera)
            startOutgoing(leaving, mask: leavingMask, facingSign: facing < 0 ? -1 : 1,
                          incomingFacingSign: settled.screenSignedArea < 0 ? -1 : 1)
        } else if changesOutgoing {
            endOutgoing()
        }
        render()
        if isMoving { startClock() }
    }

    /// Draws the model's colour variant for the app's light or dark appearance.
    func setAppearance(_ appearance: FoldableAppearance) {
        guard appearance != renderer.appearance else { return }
        renderer.setAppearance(appearance)
        render()
    }

    /// The colour variant drawn.
    var appearance: FoldableAppearance { renderer.appearance }

    /// Whether a spring is still moving.
    var isMoving: Bool { !(hinge.isSettled && orientation.isSettled && framing.isSettled && presses.values.allSatisfy(\.isSettled)) }

    /// How far in a button goes, at least, however short the click: Device Hub's minimum.
    static let minimumPressDepth = 0.6

    /// Pushes in the model's button for `control` and lets out any other; nil lets them all out.
    func setPressed(_ control: FrameControl?) {
        let joint = control.flatMap { control in buttonBinding?.matches.first { $0.control == control }?.button.joint }
        for (other, spring) in presses where other != joint && spring.target > 0 {
            if spring.value < Self.minimumPressDepth {
                pendingReleases.insert(other)
            } else {
                presses[other] = .release(from: spring.value, velocity: spring.velocity)
            }
        }
        if let joint, presses[joint].map({ $0.target <= 0 }) ?? true {
            pendingReleases.remove(joint)
            presses[joint] = .press(from: presses[joint]?.value ?? 0, velocity: presses[joint]?.velocity ?? 0)
        }
        render()
        if isMoving { startClock() }
    }

    /// How far in the model's button for `control` is drawn: 0 at rest, 1 all the way in.
    func pressDepth(of control: FrameControl) -> Double {
        guard let joint = buttonBinding?.matches.first(where: { $0.control == control })?.button.joint else { return 0 }
        return pressDepths[joint] ?? 0
    }

    /// How far in each button is drawn, by joint: the springs' values within rest and all the way.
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
            // Back out and still: nothing left to draw for it.
            presses[joint] = spring.target < 0 && spring.isSettled ? nil : spring
        }
    }

    /// The hinge angle drawn now.
    var drawnHingeAngle: Double { hinge.value }

    /// The hinge angle of the frame on screen, which trails `drawnHingeAngle` while the GPU draws.
    var shownHingeAngle: Double? { drawnPose?.opening }

    /// Whether the frame on screen shows the current state.
    var isDrawn: Bool { !isRendering && !needsRender && projection != nil }

    private var currentCamera: FoldableCamera? {
        guard let from = framingFrom, let to = framingTo else { return nil }
        return FoldableCamera.mix(from, to, CGFloat(framing.value))
    }

    /// Touch indicators at view points.
    func showDots(_ points: [CGPoint], diameter: CGFloat, make: (CALayer) -> CALayer) {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        let existing = dotsLayer.sublayers ?? []
        for extra in existing.dropFirst(points.count) { extra.removeFromSuperlayer() }
        for (index, point) in points.enumerated() {
            let dot = index < existing.count ? existing[index] : make(dotsLayer)
            dot.bounds = CGRect(x: 0, y: 0, width: diameter, height: diameter)
            dot.cornerRadius = diameter / 2
            dot.position = point
        }
        CATransaction.commit()
    }

    // MARK: Frame clock

    private func startClock() {
        if link == nil, let view {
            let link = view.displayLink(target: FrameClockTarget(self), selector: #selector(FrameClockTarget.step(_:)))
            link.add(to: .main, forMode: .common)
            self.link = link
        }
        link?.isPaused = false
    }

    fileprivate func step(_ link: CADisplayLink) {
        let dt = lastStep.map { link.timestamp - $0 } ?? (1.0 / 60)
        lastStep = link.timestamp
        advance(by: dt)
        if !isMoving {
            link.isPaused = true
            lastStep = nil
        }
    }

    /// Steps the springs by `dt` seconds (at most 50 ms, as Device Hub does) and draws the
    /// result.
    func advance(by dt: Double) {
        let dt = min(max(dt, 0), 0.05)
        hinge.step(dt)
        framing.step(dt)
        orientation.step(dt)
        stepPresses(dt)
        render()
    }

    // MARK: Rendering

    private func render() {
        guard !isRendering else {
            needsRender = true
            return
        }
        guard let binding, let camera = currentCamera, let grid = gridLayout else { return }
        let opening = hinge.value
        let turn = orientation.value
        var projection = binding.project(rig: rig, opening: opening, orientation: turn, camera: camera)
        var outgoingProjection: FoldableProjection?
        if let outgoing, outgoingPicture != nil {
            let projected = outgoing.binding.project(rig: rig, opening: opening, orientation: turn, camera: camera)
            if showsOutgoing(outgoing, projected, incoming: projection) {
                outgoingProjection = projected
            } else {
                endOutgoing()
            }
        }
        let depths = pressDepths
        let pose = Pose(opening: opening, orientation: turn, camera: camera, display: display, showsOutgoing: outgoingProjection != nil,
                        appearance: renderer.appearance, presses: depths, grid: grid,
                        bounds: screenLayer.bounds, pixelsPerPoint: pixelsPerPoint)
        guard pose != drawnPose else { return }
        if let buttonBinding, !buttonBinding.matches.isEmpty {
            let skin = rig.skinMatrices(for: rig.localPoses(atClipTime: rig.clipTime(forOpening: opening), presses: pressDepths))
            projection.buttons = buttonBinding.outlines(rig: rig, skin: skin, opening: opening, orientation: turn, camera: camera)
        }
        // The square, centred on the camera's axis, that the model fits in whatever its pose.
        let r = Double(renderer.radius), d = Double(FoldableScene.cameraDistance)
        let side = 2 * camera.focalLength * CGFloat(r / (d * d - r * r).squareRoot()) * 1.02 + 4
        let square = CGRect(x: camera.principalPoint.x - side / 2, y: camera.principalPoint.y - side / 2, width: side, height: side)
        isRendering = true
        let presentation = self.presentation
        renderer.render(opening: opening, orientation: turn, camera: camera, side: side, pixelsPerPoint: pixelsPerPoint,
                        presses: depths) { [weak self] surface in
            guard let self else { return }
            self.isRendering = false
            if presentation != self.presentation {
                self.needsRender = true
            } else if let surface {
                self.drawnPose = pose
                self.show(surface, in: square, projection: projection, outgoing: outgoingProjection)
            }
            if self.needsRender {
                self.needsRender = false
                self.render()
            }
        }
    }

    /// Puts a rendered frame and the matching screen mesh on screen together.
    private func show(_ surface: IOSurface, in square: CGRect, projection: FoldableProjection, outgoing: FoldableProjection?) {
        let mesh = projection.screenMesh(in: screenMeshLayer.bounds)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        if let outgoing {
            let outgoingMesh = outgoing.screenMesh(in: outgoingMeshLayer.bounds)
            MeshTransform.apply(MeshTransform.transform(vertices: outgoingMesh.vertices, faces: outgoingMesh.faces), to: outgoingMeshLayer)
        }
        outgoingMeshLayer.isHidden = outgoing == nil
        renderLayer.frame = square
        renderLayer.contents = surface
        // The ring's surfaces are drawn into again and again: Core Animation must re-read the one
        // shown rather than reuse what it read the last time it showed it.
        Self.markContentsChanged(renderLayer)
        screenMesh = MeshTransform.transform(vertices: mesh.vertices, faces: mesh.faces)
        MeshTransform.apply(screenMesh, to: screenMeshLayer)
        screenMeshLayer.isHidden = false
        CATransaction.commit()
        self.projection = projection
        onFrame?()
    }

    /// Whether the last picture of the display left is on its panel now.
    var showsOutgoingPicture: Bool { !outgoingMeshLayer.isHidden }

    /// Keeps the picture of the display being left on its panel, from this moment: where the
    /// screen's picture was last drawn, until the model's next frame moves it. The new display's
    /// picture shows with that frame, on its own panel.
    private func startOutgoing(_ binding: FoldableGridBinding, mask: Any?, facingSign: CGFloat, incomingFacingSign: CGFloat) {
        outgoing = Outgoing(binding: binding, facingSign: facingSign, incomingFacingSign: incomingFacingSign)
        renderer.keepsShowing = binding.display
        presentation += 1
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        outgoingMask.contents = mask
        MeshTransform.apply(screenMesh, to: outgoingMeshLayer)
        outgoingMeshLayer.isHidden = screenMesh == nil
        screenMeshLayer.isHidden = true
        CATransaction.commit()
    }

    /// Whether the outgoing picture still shows as posed: the cover's while its panel faces the
    /// camera; the inner display's (whose halves fold onto each other, where its own area says
    /// nothing) until the cover, on the back of the half folding over, turns to face the camera.
    /// From then the cover's panel is a hole for the cover's picture, and the inner picture
    /// folded beneath it must not show through.
    private func showsOutgoing(_ outgoing: Outgoing, _ projected: FoldableProjection, incoming: FoldableProjection) -> Bool {
        if hinge.isSettled && orientation.isSettled { return false }
        if outgoing.binding.display == .inner { return incoming.screenSignedArea * outgoing.incomingFacingSign <= 0 }
        return projected.screenSignedArea * outgoing.facingSign > 0
    }

    /// Stops showing the outgoing picture: its half has turned away, or the device went back.
    private func endOutgoing() {
        if outgoing != nil { presentation += 1 }
        outgoing = nil
        renderer.keepsShowing = nil
        if outgoingPicture != nil { outgoingPicture = nil }
        if !outgoingMeshLayer.isHidden {
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            outgoingMeshLayer.isHidden = true
            CATransaction.commit()
        }
    }

    // MARK: The panels' outlines

    /// How far past its panel's outline a picture still shows, in display points: enough to meet
    /// the hole's smoothed edge, well within the bezel around it.
    static let outlineMargin: CGFloat = 1

    /// The outline of `display`'s panel across its picture (0…1, top-left origin): the hull of the
    /// panel's texture coordinates, rounded corners and all.
    static func pictureOutline(for display: FoldableDisplay, rig: FoldableRig) -> [CGPoint] {
        let panel = display == .inner ? rig.inner : rig.cover
        let points = panel.uvs.map { uv -> CGPoint in
            // `FoldableDisplay.panelUV(forDisplayPoint:displaySize:)` turned back.
            switch display {
            case .inner: CGPoint(x: CGFloat(1 - uv.y), y: CGFloat(1 - uv.x))
            case .cover: CGPoint(x: CGFloat(uv.x), y: CGFloat(1 - uv.y))
            }
        }
        return FoldableButtonOutline.hull(points)
    }

    /// A mask the size of `display`'s picture, opaque within its panel's outline (and
    /// `outlineMargin` past it), drawn as the picture is: top row first.
    static func outlineMask(for display: FoldableDisplay, displaySize: CGSize, rig: FoldableRig) -> CGImage? {
        let outline = pictureOutline(for: display, rig: rig)
        guard outline.count > 2, displaySize.width > 0, displaySize.height > 0 else { return nil }
        // A pixel per point: its edge lies under the bezel, where a soft edge does not show.
        let pixelsPerPoint = min(1, 2048 / max(displaySize.width, displaySize.height))
        let width = max(Int((displaySize.width * pixelsPerPoint).rounded()), 1)
        let height = max(Int((displaySize.height * pixelsPerPoint).rounded()), 1)
        guard let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                      space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return nil }
        // Top-left origin, in picture fractions.
        context.translateBy(x: 0, y: CGFloat(height))
        context.scaleBy(x: 1, y: -1)
        let path = CGMutablePath()
        path.addLines(between: outline.map { CGPoint(x: $0.x * CGFloat(width), y: $0.y * CGFloat(height)) })
        path.closeSubpath()
        context.setFillColor(CGColor(gray: 1, alpha: 1))
        context.setStrokeColor(CGColor(gray: 1, alpha: 1))
        context.setLineWidth(2 * outlineMargin * pixelsPerPoint)
        context.setLineJoin(.round)
        context.addPath(path)
        context.drawPath(using: .fillStroke)
        return context.makeImage()
    }

    // `-[CALayer setContentsChanged]` exists but is not in the public headers.
    private static let contentsChangedSelector = NSSelectorFromString("setContentsChanged")

    /// Tells Core Animation that the surface `layer` shows was drawn into in place.
    static func markContentsChanged(_ layer: CALayer) {
        if layer.responds(to: contentsChangedSelector) {
            layer.perform(contentsChangedSelector)
        } else {
            let contents = layer.contents
            layer.contents = nil
            layer.contents = contents
        }
    }
}

/// The frame clock's target. A display link keeps its target alive, so it holds the layers weakly
/// and they go away with the mirror that drew them.
@MainActor
private final class FrameClockTarget: NSObject {
    weak var owner: FoldableModelLayers?

    init(_ owner: FoldableModelLayers) {
        self.owner = owner
    }

    @objc func step(_ link: CADisplayLink) {
        guard let owner else {
            link.invalidate()
            return
        }
        owner.step(link)
    }
}
