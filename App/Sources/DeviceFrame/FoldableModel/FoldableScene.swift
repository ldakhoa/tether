import CoreGraphics
import simd

/// The foldable's two displays: the inner one across both halves, and the cover display on the
/// back of the left half.
enum FoldableDisplay: Sendable, Equatable {
    case inner
    case cover

    /// The panel's texture coordinate for a native display point (top-left origin, in points):
    /// how the simulator's picture lies on the model's panel. Unbounded, so points beside the
    /// screen land beside the panel.
    func panelUV(forDisplayPoint point: CGPoint, displaySize: CGSize) -> SIMD2<Float> {
        let x = Float(point.x / displaySize.width), y = Float(point.y / displaySize.height)
        switch self {
        // The inner picture's native top is the panel's right-hand end (u = 1 is +X, across the
        // hinge), and its left edge the panel's far side (v = 1, −Z).
        case .inner: return SIMD2(1 - y, 1 - x)
        case .cover: return SIMD2(x, 1 - y)
        }
    }

    /// Display points per metre of the panel, along the picture's long side.
    func pointsPerMetre(displaySize: CGSize, rig: FoldableRig) -> CGFloat {
        let panel = self == .inner ? rig.inner : rig.cover
        let axis = rig.meshToRoot * SIMD4(self == .inner ? panel.uAxis : panel.vAxis, 0)
        let metres = simd_length(SIMD3(axis.x, axis.y, axis.z))
        return metres > 0 ? displaySize.height / CGFloat(metres) : 0
    }

    /// The pose this display's framing is worked out at: the inner display flat, the cover
    /// display closed.
    var referenceOpening: Double { self == .inner ? 180 : 0 }
}

/// How Xcode's Device Hub places the model in front of its camera, reproduced: the camera looks
/// down −Z from `distance`, the device turns with a per-orientation quaternion and drops away
/// from the camera as it folds, so the folded slab stays centred.
enum FoldableScene {
    /// The camera's distance from the hinge with the device flat, in metres, from Device Hub's
    /// drawing (the camera at 4.2995 times the model's 11.8018 cm reference extent).
    static let cameraDistance: Float = 0.50742
    /// How far the device moves away from the camera when closed, in metres: Device Hub's
    /// `foldCenteringOffset` (4.28 cm in the model), times how far it is folded.
    static let foldDrop: Float = 0.0428

    static func drop(forOpening opening: Double) -> Float {
        foldDrop * Float(1 - min(max(opening, 0), 180) / 180)
    }

    /// The device's turn for a display facing the camera, `quarterTurns` being the drawn
    /// orientation's quarter turns to upright (`DeviceOrientation.quarterTurnsToUpright`).
    ///
    /// Device Hub's tables are a base turn per display followed by quarter turns about the view
    /// axis. Its inner "portrait" is Rx(90°), the inner picture turned one quarter (Tether's
    /// landscape right); its cover portrait is the cover picture upright.
    static func orientation(for display: FoldableDisplay, quarterTurns: Int) -> simd_quatf {
        let base: simd_quatf
        let turns: Int
        switch display {
        case .inner:
            base = simd_quatf(ix: 0.70710677, iy: 0, iz: 0, r: 0.70710677)
            turns = quarterTurns - 1
        case .cover:
            base = simd_quatf(ix: 0.5, iy: 0.5, iz: -0.5, r: 0.5)
            turns = quarterTurns
        }
        // A picture turned clockwise to stand upright turns the device clockwise as seen from
        // the camera, which is negative about +Z.
        let spin = simd_quatf(angle: -Float(turns) * .pi / 2, axis: SIMD3(0, 0, 1))
        return (spin * base).normalized
    }

    /// A root-space point of the posed model in world space.
    static func worldPoint(_ point: SIMD3<Float>, opening: Double, orientation: simd_quatf) -> SIMD3<Float> {
        orientation.act(point - SIMD3(0, drop(forOpening: opening), 0))
    }
}

/// The camera as the view sees it: a pinhole at `FoldableScene.cameraDistance` on +Z looking
/// down −Z, its picture centred at `principalPoint` in view points (top-left origin), with
/// `focalLength` view points per unit of `x / depth`.
struct FoldableCamera: Equatable, Sendable {
    var principalPoint: CGPoint
    var focalLength: CGFloat

    /// The view point of a world point, and its depth in front of the camera.
    func project(_ world: SIMD3<Float>) -> (point: CGPoint, depth: Float) {
        let depth = max(FoldableScene.cameraDistance - world.z, 1e-4)
        return (CGPoint(x: principalPoint.x + focalLength * CGFloat(world.x / depth),
                        y: principalPoint.y - focalLength * CGFloat(world.y / depth)), depth)
    }

    static func mix(_ a: FoldableCamera, _ b: FoldableCamera, _ t: CGFloat) -> FoldableCamera {
        FoldableCamera(principalPoint: CGPoint(x: a.principalPoint.x + (b.principalPoint.x - a.principalPoint.x) * t,
                                               y: a.principalPoint.y + (b.principalPoint.y - a.principalPoint.y) * t),
                       focalLength: a.focalLength + (b.focalLength - a.focalLength) * t)
    }

    /// The camera that draws `display`'s panel, at its reference pose, the size of the 2D
    /// drawing's screen and centred where that screen's centre is: Tether's layout and zoom
    /// with Device Hub's perspective.
    ///
    /// - Parameters:
    ///   - pointsPerMetre: view points per metre of panel (the layout's scale times the display
    ///     points per metre).
    ///   - screenCenter: the centre of the screen in the 2D layout, in view points.
    static func framing(rig: FoldableRig, display: FoldableDisplay, quarterTurns: Int, pointsPerMetre: CGFloat,
                        screenCenter: CGPoint) -> FoldableCamera {
        let panel = display == .inner ? rig.inner : rig.cover
        let opening = display.referenceOpening
        let orientation = FoldableScene.orientation(for: display, quarterTurns: quarterTurns)
        let poses = rig.localPoses(atClipTime: rig.clipTime(forOpening: opening))
        let skin = rig.skinMatrices(for: poses)
        // The panel's centre, moved by the joints that move the vertex nearest it. At the
        // reference poses each panel's centre is on a rigid part, so this is exact.
        let rest = panel.restPosition(u: 0.5, v: 0.5)
        let nearest = panel.nearestVertex(to: rest)
        let centre = FoldableScene.worldPoint(rig.skinnedPoint(rest, like: nearest, of: panel, skin: skin), opening: opening, orientation: orientation)
        let depth = FoldableScene.cameraDistance - centre.z
        let focal = pointsPerMetre * CGFloat(depth)
        let seen = CGPoint(x: focal * CGFloat(centre.x / depth), y: -focal * CGFloat(centre.y / depth))
        return FoldableCamera(principalPoint: CGPoint(x: screenCenter.x - seen.x, y: screenCenter.y - seen.y), focalLength: focal)
    }
}

/// Device Hub's spring (Unity's SmoothDamp): critically damped, never overshooting, settling
/// once close and slow.
struct FoldableSpring: Equatable, Sendable {
    var value: Double
    var target: Double
    var velocity: Double = 0
    let smoothTime: Double
    let epsilon: Double
    let settleVelocity: Double

    /// The hinge: 0.25 s, settled within 0.05° at under 0.5°/s.
    static func hinge(_ value: Double) -> FoldableSpring {
        FoldableSpring(value: value, target: value, smoothTime: 0.25, epsilon: 0.05, settleVelocity: 0.5)
    }

    /// The zoom (here the framing, 0…1 between two cameras): 0.22 s.
    static func zoom(_ value: Double) -> FoldableSpring {
        FoldableSpring(value: value, target: value, smoothTime: 0.22, epsilon: 0.001, settleVelocity: 0.01)
    }

    /// A hardware button going in: 0.05 s towards 1.25, past all the way in so it gets there
    /// quickly.
    static func press(from value: Double, velocity: Double = 0) -> FoldableSpring {
        FoldableSpring(value: value, target: 1.25, velocity: velocity, smoothTime: 0.05, epsilon: 0.001, settleVelocity: 0.01)
    }

    /// A hardware button coming back out: 0.12 s towards −0.05, just past rest.
    static func release(from value: Double, velocity: Double = 0) -> FoldableSpring {
        FoldableSpring(value: value, target: -0.05, velocity: velocity, smoothTime: 0.12, epsilon: 0.001, settleVelocity: 0.01)
    }

    var isSettled: Bool { value == target && velocity == 0 }

    /// Advances by `dt` seconds.
    mutating func step(_ dt: Double) {
        if abs(value - target) < epsilon, velocity == 0 {
            value = target
            return
        }
        let omega = 2 / max(smoothTime, 1e-4)
        let x = omega * dt
        let e = 1 / (1 + x + 0.48 * x * x + 0.235 * x * x * x)
        let change = value - target
        let temp = (velocity + omega * change) * dt
        velocity = (velocity - omega * temp) * e
        var next = target + (change + temp) * e
        if (target > value) == (next > target) {
            next = target
            velocity = 0
        }
        if abs(next - target) < epsilon, abs(velocity) < settleVelocity {
            next = target
            velocity = 0
        }
        value = next
    }
}

/// Device Hub's orientation spring: SmoothDamp on each component of the quaternion (0.18 s),
/// on the target's nearer hemisphere, normalised after each step.
struct FoldableOrientationSpring: Equatable, Sendable {
    var value: simd_quatf
    var target: simd_quatf
    var velocity = SIMD4<Double>(repeating: 0)
    static let smoothTime = 0.18

    init(_ value: simd_quatf) {
        self.value = value
        target = value
    }

    var isSettled: Bool { value == target && velocity == .zero }

    mutating func step(_ dt: Double) {
        var goal = SIMD4<Double>(target.vector)
        let current = SIMD4<Double>(value.vector)
        if simd_dot(goal, current) < 0 { goal = -goal }
        let angle = 2 * acos(min(1, abs(simd_dot(simd_normalize(goal), simd_normalize(current)))))
        if angle < 0.002, simd_length(velocity) < 0.02 {
            value = target
            velocity = .zero
            return
        }
        let omega = 2 / Self.smoothTime
        let x = omega * dt
        let e = 1 / (1 + x + 0.48 * x * x + 0.235 * x * x * x)
        let change = current - goal
        let temp = (velocity + omega * change) * dt
        velocity = (velocity - omega * temp) * e
        let next = goal + (change + temp) * e
        let length = simd_length(next)
        value = length > 0 ? simd_quatf(vector: SIMD4<Float>(next / length)) : simd_quatf(ix: 0, iy: 0, iz: 0, r: 1)
    }
}
