import simd

/// What the mirror needs of Xcode's model of the foldable iPhone, read out of the file once by
/// `FoldableModelLoader`: the skeleton, the fold clip and the two screen panels. Everything here
/// is plain data, so the posing and projection maths can run and be tested without RealityKit.
///
/// Spaces: *mesh* space is the skinned entity's own; `meshToRoot` takes it to the space of the
/// file's root entity, in metres. The device lies flat in the root's XZ plane with the inner
/// screen facing +Y and the hinge along Z through the origin.
struct FoldableRig: Sendable {
    /// One joint's local transform, as the clip stores it.
    struct JointPose: Sendable, Equatable {
        var scale: SIMD3<Float>
        var rotation: simd_quatf
        var translation: SIMD3<Float>

        var matrix: simd_float4x4 {
            var m = simd_float4x4(rotation)
            m.columns.0 *= scale.x
            m.columns.1 *= scale.y
            m.columns.2 *= scale.z
            m.columns.3 = SIMD4(translation, 1)
            return m
        }

        /// The clip's linear tween: positions and scales straight, rotations along the arc.
        static func mix(_ a: JointPose, _ b: JointPose, _ t: Float) -> JointPose {
            JointPose(scale: simd_mix(a.scale, b.scale, SIMD3(repeating: t)),
                      rotation: simd_slerp(a.rotation, b.rotation, t),
                      translation: simd_mix(a.translation, b.translation, SIMD3(repeating: t)))
        }
    }

    /// A screen panel, in mesh space: its triangles at rest, their texture coordinates (the screen's picture
    /// spans 0…1 in both) and how the skeleton moves each vertex.
    struct Panel: Sendable {
        var positions: [SIMD3<Float>]
        var uvs: [SIMD2<Float>]
        var triangles: [SIMD3<UInt32>]
        /// `influencesPerVertex` joint indices and weights for each vertex, one after another.
        var jointIndices: [Int32]
        var jointWeights: [Float]
        var influencesPerVertex: Int
        /// Rest position (mesh space) as an affine function of the texture coordinate:
        /// `origin + u · uAxis + v · vAxis`. Checked when the model loads.
        var uvOrigin: SIMD3<Float>
        var uAxis: SIMD3<Float>
        var vAxis: SIMD3<Float>

        func restPosition(u: Float, v: Float) -> SIMD3<Float> { uvOrigin + u * uAxis + v * vAxis }

        func nearestVertex(to point: SIMD3<Float>) -> Int {
            positions.indices.min { simd_distance_squared(positions[$0], point) < simd_distance_squared(positions[$1], point) } ?? 0
        }
    }

    var jointParents: [Int]
    var inverseBindPoses: [simd_float4x4]
    /// The fold clip, from flat (first frame) to closed, one pose per joint per frame.
    var clipFrames: [[JointPose]]
    var frameInterval: Double
    /// The opening between the halves at each clip frame, in degrees: 180 at the first frame,
    /// falling to 0. Measured from the halves' joints when the model loads.
    var frameOpenings: [Double]
    var meshToRoot: simd_float4x4
    var inner: Panel
    var cover: Panel
    /// The hardware buttons: each the rigid parts held by one joint of their own.
    var buttons: [Button] = []

    /// A hardware button, as the corners of the box around its parts at rest, in mesh space,
    /// and the joint that carries it.
    struct Button: Sendable, Equatable {
        var joint: Int
        var corners: [SIMD3<Float>]
        /// The joint's pose at rest and pushed all the way in, from the button's own clip.
        var restPose: JointPose? = nil
        var pressedPose: JointPose? = nil

        var centre: SIMD3<Float> { corners.reduce(SIMD3<Float>(repeating: 0), +) / Float(max(corners.count, 1)) }
    }

    /// The joints' poses at `time` in the fold clip, with each button in `presses` (by joint)
    /// pushed in that far: 0 at rest, 1 all the way.
    func localPoses(atClipTime time: Double, presses: [Int: Double]) -> [JointPose] {
        var poses = localPoses(atClipTime: time)
        for button in buttons {
            guard let depth = presses[button.joint], depth > 0, button.joint < poses.count,
                  let rest = button.restPose, let pressed = button.pressedPose else { continue }
            poses[button.joint] = .mix(rest, pressed, Float(min(depth, 1)))
        }
        return poses
    }

    /// Where a button's corner is, posed, in root space.
    func posedCorner(_ corner: SIMD3<Float>, of button: Button, skin: [simd_float4x4]) -> SIMD3<Float> {
        let posed = button.joint < skin.count ? skin[button.joint] * SIMD4(corner, 1) : SIMD4(corner, 1)
        let root = meshToRoot * SIMD4(posed.x, posed.y, posed.z, 1)
        return SIMD3(root.x, root.y, root.z)
    }

    // MARK: Fold

    /// The clip time, in seconds from the clip's first frame, that draws the halves `angle`
    /// degrees apart (180 flat, 0 closed).
    func clipTime(forOpening angle: Double) -> Double {
        let angle = min(max(angle, 0), 180)
        guard let last = frameOpenings.indices.last, last > 0 else { return 0 }
        if angle >= frameOpenings[0] { return 0 }
        for i in 1...last where frameOpenings[i] <= angle {
            let a = frameOpenings[i - 1], b = frameOpenings[i]
            let f = a == b ? 0 : (a - angle) / (a - b)
            return (Double(i - 1) + f) * frameInterval
        }
        return Double(last) * frameInterval
    }

    /// Every joint's local pose at `time` seconds into the clip.
    func localPoses(atClipTime time: Double) -> [JointPose] {
        guard let last = clipFrames.indices.last else { return [] }
        let position = min(max(time / frameInterval, 0), Double(last))
        let i = min(Int(position), max(last - 1, 0))
        let f = Float(position - Double(i))
        guard last > 0 else { return clipFrames[0] }
        return zip(clipFrames[i], clipFrames[i + 1]).map { JointPose.mix($0, $1, f) }
    }

    /// Each joint's skinning matrix for a pose: mesh space at rest to mesh space posed.
    func skinMatrices(for poses: [JointPose]) -> [simd_float4x4] {
        var model = [simd_float4x4](repeating: matrix_identity_float4x4, count: poses.count)
        for j in poses.indices {
            let local = poses[j].matrix
            let parent = jointParents[j]
            // Parents come before their children in the skeleton.
            model[j] = parent >= 0 && parent < j ? model[parent] * local : local
        }
        return zip(model, inverseBindPoses).map { $0 * $1 }
    }

    /// Where a panel vertex is, posed, in root space.
    func skinnedVertex(_ index: Int, of panel: Panel, skin: [simd_float4x4]) -> SIMD3<Float> {
        skinnedPoint(panel.positions[index], like: index, of: panel, skin: skin)
    }

    /// Where a rest point is, posed, in root space, moved by the joints that move a panel vertex
    /// (the one nearest it, for a point beside the panel).
    func skinnedPoint(_ point: SIMD3<Float>, like index: Int, of panel: Panel, skin: [simd_float4x4]) -> SIMD3<Float> {
        let rest = SIMD4(point, 1)
        var sum = SIMD4<Float>(repeating: 0)
        var total: Float = 0
        let base = index * panel.influencesPerVertex
        for k in 0..<panel.influencesPerVertex {
            let weight = panel.jointWeights[base + k]
            guard weight > 0 else { continue }
            let joint = Int(panel.jointIndices[base + k])
            guard joint >= 0, joint < skin.count else { continue }
            sum += weight * (skin[joint] * rest)
            total += weight
        }
        let posed = total > 0 ? sum / total : rest
        let root = meshToRoot * SIMD4(posed.x, posed.y, posed.z, 1)
        return SIMD3(root.x, root.y, root.z)
    }
}
