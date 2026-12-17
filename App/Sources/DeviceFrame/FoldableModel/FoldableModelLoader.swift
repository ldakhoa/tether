import Foundation
import RealityKit
import simd

/// Xcode's model of the foldable iPhone, loaded and understood: the entity to draw and the
/// `FoldableRig` read out of it.
///
/// Nothing is looked up by the generated names inside the file. The skinned mesh, the two halves,
/// the fold clip and the screen panels are recognised by their shape, and each is checked; when
/// anything does not fit, loading fails with the reason and the mirror keeps its 2D drawing.
@MainActor
final class FoldableModel {
    let root: Entity
    let skinned: ModelEntity
    let rig: FoldableRig
    /// Indices in the skinned entity's materials of the inner and cover screens.
    let innerMaterial: Int
    let coverMaterial: Int
    /// The skinned entity's materials, slot for slot, in each of the model's colour variants.
    let variantMaterials: [FoldableAppearance: [any Material]]

    struct Failure: Error, CustomStringConvertible {
        let description: String
        init(_ description: String) { self.description = description }
    }

    private init(root: Entity, skinned: ModelEntity, rig: FoldableRig, innerMaterial: Int, coverMaterial: Int,
                 variantMaterials: [FoldableAppearance: [any Material]]) {
        self.root = root
        self.skinned = skinned
        self.rig = rig
        self.innerMaterial = innerMaterial
        self.coverMaterial = coverMaterial
        self.variantMaterials = variantMaterials
    }

    /// The model's own materials in `appearance`, slot for slot.
    func materials(for appearance: FoldableAppearance) -> [any Material] {
        variantMaterials[appearance] ?? variantMaterials[.dark] ?? skinned.model?.materials ?? []
    }

    /// A copy with an entity of its own, for another renderer (an entity has one parent).
    func copy() -> FoldableModel? {
        let clone = root.clone(recursive: true)
        var found: ModelEntity?
        func walk(_ entity: Entity) {
            if let model = entity as? ModelEntity, let mesh = model.model?.mesh, !mesh.contents.skeletons.isEmpty { found = model }
            entity.children.forEach(walk)
        }
        walk(clone)
        guard let found else { return nil }
        return FoldableModel(root: clone, skinned: found, rig: rig, innerMaterial: innerMaterial, coverMaterial: coverMaterial,
                             variantMaterials: variantMaterials)
    }

    /// The file's variant set that colours the device, and its two variants. The file selects
    /// the light one; its dark one leaves the base materials as they are.
    static let colorVariantSet = "color"
    static let variantNames: [FoldableAppearance: String] = [.dark: "Dark", .light: "Light"]

    /// The model in each colour variant it has, by appearance: both when the file has the colour
    /// variant set, else the file as it loads, for both.
    private static func loadVariants(contentsOf url: URL) async throws -> [FoldableAppearance: Entity] {
        // RealityKit's shared engine must be created on the main thread. The catalog loads off it,
        // and on macOS 26 creates the engine there and crashes when nothing has before. Making a
        // mesh creates it here.
        _ = MeshResource.generateBox(size: 0.01)
        if let catalog = try? await Entity.ConfigurationCatalog(from: url),
           let set = catalog.configurationSets[colorVariantSet],
           variantNames.values.allSatisfy({ set.configurations[$0] != nil }) {
            var entities: [FoldableAppearance: Entity] = [:]
            for (appearance, name) in variantNames {
                entities[appearance] = try? await Entity(from: catalog, configurations: [colorVariantSet: name])
            }
            if entities[.dark] != nil { return entities }
        }
        do {
            let root = try await Entity(contentsOf: url)
            return [.dark: root]
        } catch {
            throw Failure("The model could not be loaded: \(error.localizedDescription)")
        }
    }

    private static func skinnedEntities(in root: Entity) -> [ModelEntity] {
        var found: [ModelEntity] = []
        func walk(_ entity: Entity) {
            if let model = entity as? ModelEntity, let mesh = model.model?.mesh, !mesh.contents.skeletons.isEmpty { found.append(model) }
            entity.children.forEach(walk)
        }
        walk(root)
        return found
    }

    static func load(contentsOf url: URL) async throws -> FoldableModel {
        let variants = try await loadVariants(contentsOf: url)
        guard let root = variants[.dark] else { throw Failure("The model could not be loaded.") }

        let skinnedEntities = skinnedEntities(in: root)
        guard skinnedEntities.count == 1, let skinned = skinnedEntities.first, let model = skinned.model else {
            throw Failure("Expected one skinned mesh, found \(skinnedEntities.count).")
        }
        // Each variant's materials, matched to this entity's slots by name: the slots are not
        // in the same order from one load to the next.
        var variantMaterials: [FoldableAppearance: [any Material]] = [.dark: model.materials]
        if let other = variants[.light], let lightModel = Self.skinnedEntities(in: other).first?.model {
            let byName = Dictionary(lightModel.materials.compactMap { material in material.name.map { ($0, material) } },
                                    uniquingKeysWith: { first, _ in first })
            variantMaterials[.light] = model.materials.map { material in material.name.flatMap { byName[$0] } ?? material }
        }
        let contents = model.mesh.contents
        guard contents.skeletons.count == 1, let skeleton = contents.skeletons.first else { throw Failure("Expected one skeleton.") }
        let jointNames = skinned.jointNames
        guard skeleton.joints.count == jointNames.count, !jointNames.isEmpty else { throw Failure("The skeleton does not match the entity's joints.") }
        let parents = skeleton.joints.map { $0.parentIndex ?? -1 }
        guard parents.enumerated().allSatisfy({ $0.element < $0.offset }) else { throw Failure("The skeleton's joints are not in parent order.") }
        let inverseBindPoses = skeleton.joints.map(\.inverseBindPoseMatrix)

        // The clip: sampled joint transforms for exactly these joints.
        var sampled: [SampledAnimation<JointTransforms>] = []
        func find(_ definition: any AnimationDefinition) {
            if let clip = definition as? SampledAnimation<JointTransforms>, clip.jointNames == jointNames { sampled.append(clip) }
            if let group = definition as? AnimationGroup { group.group.forEach(find) }
            if let view = definition as? AnimationView, let source = view.source { find(source) }
        }
        root.availableAnimations.forEach { find($0.definition) }
        guard let clip = sampled.max(by: { $0.frames.count < $1.frames.count }), clip.frames.count > 2, clip.frameInterval > 0 else {
            throw Failure("No sampled skeletal animation for the model's joints.")
        }
        let frames: [[FoldableRig.JointPose]] = clip.frames.map { transforms in
            transforms.map { FoldableRig.JointPose(scale: $0.scale, rotation: $0.rotation, translation: $0.translation) }
        }

        // Every part, with its skinning; the halves are the two joints holding the most vertices
        // outright.
        struct Part {
            var positions: [SIMD3<Float>]
            var uvs: [SIMD2<Float>]?
            var triangles: [SIMD3<UInt32>]
            var jointIndices: [Int32]
            var jointWeights: [Float]
            var influencesPerVertex: Int
            var material: Int
        }
        var parts: [Part] = []
        for meshModel in contents.models {
            for part in meshModel.parts {
                guard let indices = part.triangleIndices?.elements, let influences = part.jointInfluences else { continue }
                let positions = part.positions.elements
                let elements = influences.influences.elements
                guard !positions.isEmpty, elements.count % positions.count == 0 else { continue }
                let perVertex = elements.count / positions.count
                guard perVertex > 0 else { continue }
                let triangles = stride(from: 0, to: indices.count - 2, by: 3).map { SIMD3(indices[$0], indices[$0 + 1], indices[$0 + 2]) }
                parts.append(Part(positions: positions, uvs: part.textureCoordinates?.elements, triangles: triangles,
                                  jointIndices: elements.map { Int32($0.jointIndex) }, jointWeights: elements.map(\.weight),
                                  influencesPerVertex: perVertex, material: part.materialIndex))
            }
        }
        guard !parts.isEmpty else { throw Failure("The skinned mesh has no skinned triangles.") }
        // The file's own root carries its unit scale; the scene puts the root under its own
        // entities, so the root's transform counts as part of the model.
        let meshToRoot = skinned.transformMatrix(relativeTo: nil)

        var held = [Int](repeating: 0, count: jointNames.count)
        var heldX = [Float](repeating: 0, count: jointNames.count)
        for part in parts {
            for v in part.positions.indices {
                for k in 0..<part.influencesPerVertex where part.jointWeights[v * part.influencesPerVertex + k] > 0.999 {
                    let joint = Int(part.jointIndices[v * part.influencesPerVertex + k])
                    guard joint >= 0, joint < held.count else { continue }
                    held[joint] += 1
                    heldX[joint] += (meshToRoot * SIMD4(part.positions[v], 1)).x
                }
            }
        }
        let ranked = held.indices.sorted { held[$0] > held[$1] }
        let pair = ranked.prefix(2)
        guard pair.count == 2, held[pair.first!] > 0, held[pair.last!] > held[pair.first!] / 4 else { throw Failure("The two halves could not be told apart.") }
        let byX = pair.sorted { heldX[$0] / Float(held[$0]) < heldX[$1] / Float(held[$1]) }
        let (left, right) = (byX[0], byX[1])
        guard heldX[left] < 0, heldX[right] > 0 else { throw Failure("The halves are not either side of the hinge.") }

        // The fold: the run of frames in which the halves turn towards each other in step, from
        // flat to closed.
        func normal(_ joint: Int, _ poses: [FoldableRig.JointPose]) -> SIMD3<Float> {
            var m = matrix_identity_float4x4
            var chain: [Int] = []
            var j = joint
            while j >= 0 { chain.append(j); j = parents[j] }
            for k in chain.reversed() { m = m * poses[k].matrix }
            let turned = meshToRoot * m * inverseBindPoses[joint] * meshUp
            return simd_normalize(SIMD3(turned.x, turned.y, turned.z))
        }
        // Root space's up (the flat inner screen's normal) in mesh space.
        let meshUp = simd_normalize(meshToRoot.inverse * SIMD4<Float>(0, 1, 0, 0))
        let up = SIMD3<Float>(0, 1, 0)
        let measured: [(opening: Double, skew: Double)] = frames.map { poses in
            let l = normal(left, poses), r = normal(right, poses)
            let opening = 180 - Double(acos(min(1, max(-1, simd_dot(l, r))))) * 180 / .pi
            let skew = abs(Double(acos(min(1, max(-1, simd_dot(l, up)))) - acos(min(1, max(-1, simd_dot(r, up))))) * 180 / .pi)
            return (opening, skew)
        }
        var window: Range<Int>?
        var start = 0
        while start < measured.count {
            guard measured[start].opening > 179.5, measured[start].skew < 1 else { start += 1; continue }
            var end = start
            while end + 1 < measured.count, measured[end + 1].opening <= measured[end].opening + 1e-3,
                  measured[end + 1].skew < 1, measured[end].opening > 0.5 {
                end += 1
            }
            if measured[end].opening < 2, end - start >= 10, (window?.count ?? 0) < end - start + 1 { window = start..<(end + 1) }
            start = end + 1
        }
        guard let window else { throw Failure("No part of the animation folds the halves together from flat to closed.") }
        // Keep the flat frame just before the halves start to turn as the first.
        var first = window.lowerBound
        while first + 1 < window.upperBound, measured[first + 1].opening > 179.99 { first += 1 }
        let fold = first..<window.upperBound

        // The screen panels: flat parts whose picture spans them (texture coordinates 0…1, affine
        // in position), the inner one across the hinge on the front, the cover one on the back of
        // the left half.
        func panel(from part: Part) -> FoldableRig.Panel? {
            guard let uvs = part.uvs, uvs.count == part.positions.count, part.positions.count >= 4 else { return nil }
            let us = uvs.map(\.x), vs = uvs.map(\.y)
            guard let minU = us.min(), let maxU = us.max(), let minV = vs.min(), let maxV = vs.max(),
                  abs(minU) < 0.03, abs(maxU - 1) < 0.03, abs(minV) < 0.03, abs(maxV - 1) < 0.03 else { return nil }
            // Least squares for position = origin + u · a + v · b, in mesh space.
            var ata = simd_double3x3(0), atx = simd_double3x3(0)
            for (p, uv) in zip(part.positions, uvs) {
                let row = SIMD3<Double>(1, Double(uv.x), Double(uv.y))
                let target = SIMD3<Double>(Double(p.x), Double(p.y), Double(p.z))
                ata += simd_double3x3(columns: (row * row.x, row * row.y, row * row.z))
                atx += simd_double3x3(columns: (row * target.x, row * target.y, row * target.z))
            }
            guard abs(ata.determinant) > 1e-12 else { return nil }
            let solution = ata.inverse * atx
            // Rows of `solution` are origin, a and b; columns are x, y and z.
            let origin = SIMD3<Float>(Float(solution[0][0]), Float(solution[1][0]), Float(solution[2][0]))
            let uAxis = SIMD3<Float>(Float(solution[0][1]), Float(solution[1][1]), Float(solution[2][1]))
            let vAxis = SIMD3<Float>(Float(solution[0][2]), Float(solution[1][2]), Float(solution[2][2]))
            let extent = max(simd_length(uAxis), simd_length(vAxis))
            guard extent > 0 else { return nil }
            var worst: Float = 0
            for (p, uv) in zip(part.positions, uvs) {
                worst = max(worst, simd_distance(p, origin + uv.x * uAxis + uv.y * vAxis))
            }
            guard worst < 0.002 * extent else { return nil }
            return FoldableRig.Panel(positions: part.positions, uvs: uvs, triangles: part.triangles, jointIndices: part.jointIndices,
                                     jointWeights: part.jointWeights, influencesPerVertex: part.influencesPerVertex,
                                     uvOrigin: origin, uAxis: uAxis, vAxis: vAxis)
        }
        var innerCandidates: [(panel: FoldableRig.Panel, material: Int, y: Float)] = []
        var coverCandidates: [(panel: FoldableRig.Panel, material: Int, y: Float)] = []
        for part in parts {
            guard let found = panel(from: part) else { continue }
            let root = found.positions.map { meshToRoot * SIMD4($0, 1) }
            let xs = root.map(\.x), ys = root.map(\.y)
            let u = meshToRoot * SIMD4(found.uAxis, 0), v = meshToRoot * SIMD4(found.vAxis, 0)
            let normal = simd_normalize(simd_cross(SIMD3(u.x, u.y, u.z), SIMD3(v.x, v.y, v.z)))
            guard abs(normal.y) > 0.99, let minX = xs.min(), let maxX = xs.max() else { continue }
            let y = ys.reduce(0, +) / Float(ys.count)
            if y > 0, minX < 0, maxX > 0 { innerCandidates.append((found, part.material, y)) }
            if y < 0, maxX < 0 { coverCandidates.append((found, part.material, y)) }
        }
        // A dark backing a little larger than the screen lies just under it, flat and textured
        // too: the screen is the outermost candidate on its side.
        func outermost(_ candidates: [(panel: FoldableRig.Panel, material: Int, y: Float)], sign: Float) -> (FoldableRig.Panel, Int)? {
            candidates.max { $0.y * sign < $1.y * sign }.map { ($0.panel, $0.material) }
        }
        guard let (inner, innerMaterial) = outermost(innerCandidates, sign: 1) else { throw Failure("No inner screen panel.") }
        guard let (cover, coverMaterial) = outermost(coverCandidates, sign: -1) else { throw Failure("No cover screen panel.") }
        guard innerMaterial != coverMaterial, innerMaterial < model.materials.count, coverMaterial < model.materials.count else {
            throw Failure("The screen panels do not have materials of their own.")
        }

        // The hardware buttons: small rigid parts each held outright by a joint of its own, not
        // one of the halves. Which button each is gets settled against the 2D drawing's buttons.
        var boxes: [Int: (min: SIMD3<Float>, max: SIMD3<Float>)] = [:]
        for part in parts {
            var joints = Set<Int>()
            for v in part.positions.indices {
                let base = v * part.influencesPerVertex
                let held = (0..<part.influencesPerVertex).first { part.jointWeights[base + $0] > 0.999 }
                joints.insert(held.map { Int(part.jointIndices[base + $0]) } ?? -1)
            }
            guard joints.count == 1, let joint = joints.first, joint >= 0, joint != left, joint != right else { continue }
            let low = part.positions.reduce(SIMD3<Float>(repeating: .infinity)) { simd_min($0, $1) }
            let high = part.positions.reduce(SIMD3<Float>(repeating: -.infinity)) { simd_max($0, $1) }
            let box = boxes[joint] ?? (low, high)
            boxes[joint] = (simd_min(box.min, low), simd_max(box.max, high))
        }
        // A button is much smaller than the inner screen.
        let panelSpan = max(simd_length(inner.uAxis), simd_length(inner.vAxis))
        let buttons = boxes.keys.sorted().compactMap { joint -> FoldableRig.Button? in
            guard let box = boxes[joint], simd_length(box.max - box.min) < panelSpan / 4 else { return nil }
            let corners = (0..<8).map { i in
                SIMD3(i & 1 == 0 ? box.min.x : box.max.x, i & 2 == 0 ? box.min.y : box.max.y, i & 4 == 0 ? box.min.z : box.max.z)
            }
            // Its own clip pushes it in: the frame farthest from where the fold leaves it.
            let rest = frames[fold.lowerBound][joint]
            let pressed = frames.max { simd_length($0[joint].translation - rest.translation) < simd_length($1[joint].translation - rest.translation) }?[joint]
            return FoldableRig.Button(joint: joint, corners: corners, restPose: rest, pressedPose: pressed)
        }

        let rig = FoldableRig(jointParents: parents, inverseBindPoses: inverseBindPoses, clipFrames: Array(frames[fold]),
                              frameInterval: Double(clip.frameInterval), frameOpenings: measured[fold].map(\.opening),
                              meshToRoot: meshToRoot, inner: inner, cover: cover, buttons: buttons)
        return FoldableModel(root: root, skinned: skinned, rig: rig, innerMaterial: innerMaterial, coverMaterial: coverMaterial,
                             variantMaterials: variantMaterials)
    }
}

/// Which of the model's colour variants is drawn: the app's light or dark appearance.
enum FoldableAppearance: Sendable, Hashable {
    case dark
    case light
}
