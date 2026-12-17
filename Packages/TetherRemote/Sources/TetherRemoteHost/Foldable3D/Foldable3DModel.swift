#if os(macOS)
import Accelerate
import CoreGraphics
import Foundation
import ImageIO
import IOSurface
import Metal
import os
import RealityKit
import simd
import TetherCore
import TetherRemoteKit
import UniformTypeIdentifiers

// MARK: - Locating and caching Xcode's foldable model

/// Finds Xcode's `V68.usdz` on this Mac without copying Apple artwork into the repository.
enum Foldable3DLocator {
    /// Optional override for tests (e.g. pointing at nil to verify graceful fallback).
    nonisolated(unsafe) static var overrideModelURL: URL?

    static func modelURL(developerDirectory: URL) -> URL {
        developerDirectory
            .deletingLastPathComponent()
            .appending(path: "SharedFrameworks/DeviceKit.framework/Versions/A/PlugIns/CoreDevicePopDeviceKitExtension.devicekitplugin/Contents/Resources/V68.usdz")
    }

    /// Resolves the active Xcode developer directory (`DEVELOPER_DIR`, `xcode-select -p`, then
    /// `/Applications/Xcode*.app`) and returns the `V68.usdz` URL when it exists on disk.
    static func discoverModelURL() -> URL? {
        if let overrideModelURL { return overrideModelURL }
        let fm = FileManager.default
        var candidates: [URL] = []
        if let env = ProcessInfo.processInfo.environment["DEVELOPER_DIR"], !env.isEmpty {
            candidates.append(URL(filePath: env))
        }
        if let selected = runXcodeSelect() {
            candidates.append(URL(filePath: selected))
        }
        candidates.append(URL(filePath: "/Applications/Xcode.app/Contents/Developer"))
        if let apps = try? fm.contentsOfDirectory(at: URL(filePath: "/Applications"), includingPropertiesForKeys: nil) {
            for app in apps where app.lastPathComponent.hasPrefix("Xcode") && app.pathExtension == "app" {
                candidates.append(app.appending(path: "Contents/Developer"))
            }
        }
        var seen = Set<String>()
        for dev in candidates {
            let path = dev.standardizedFileURL.path(percentEncoded: false)
            guard seen.insert(path).inserted else { continue }
            let url = modelURL(developerDirectory: dev)
            if fm.fileExists(atPath: url.path(percentEncoded: false)) {
                return url
            }
        }
        return nil
    }

    private static func runXcodeSelect() -> String? {
        let process = Process()
        process.executableURL = URL(filePath: "/usr/bin/xcode-select")
        process.arguments = ["-p"]
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        do {
            try process.run()
            process.waitUntilExit()
            guard process.terminationStatus == 0 else { return nil }
            let data = pipe.fileHandleForReading.readDataToEndOfFile()
            let trimmed = String(data: data, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed?.isEmpty == false ? trimmed : nil
        } catch {
            return nil
        }
    }
}

/// Loads Xcode's foldable model once on `@MainActor` and hands each streaming client its own cloned
/// entity.
@MainActor
final class Foldable3DStore {
    static let shared = Foldable3DStore()

    private enum State {
        case idle
        case loading(Task<Foldable3DModel?, Never>)
        case loaded(Foldable3DModel)
        case unavailable
    }

    private var state = State.idle
    private let log = Logger(subsystem: Tether.identity.loggerSubsystem, category: "RemoteFoldable3D")

    func model(overrideURL: URL? = nil) async -> Foldable3DModel? {
        if let overrideURL {
            return try? await Foldable3DModel.load(contentsOf: overrideURL)
        }
        switch state {
        case .loaded(let model):
            return model.copy()
        case .unavailable:
            return nil
        case .loading(let task):
            return await task.value?.copy()
        case .idle:
            let task = Task<Foldable3DModel?, Never> { @MainActor in
                let url = await Task.detached(priority: .utility) {
                    Foldable3DLocator.discoverModelURL()
                }.value
                guard let url else {
                    self.state = .unavailable
                    return nil
                }
                do {
                    let loaded = try await Foldable3DModel.load(contentsOf: url)
                    self.state = .loaded(loaded)
                    return loaded
                } catch {
                    self.state = .unavailable
                    self.log.notice("Browser 3D foldable model unavailable: \(String(describing: error), privacy: .public)")
                    return nil
                }
            }
            state = .loading(task)
            return await task.value?.copy()
        }
    }

    func reset() {
        state = .idle
    }
}

// MARK: - Appearance & Display

enum Foldable3DAppearance: Sendable, Hashable {
    case dark
    case light

    init(_ remote: RemoteAppearance) {
        self = remote == .light ? .light : .dark
    }
}

enum Foldable3DDisplay: Sendable, Equatable {
    case inner
    case cover

    var remoteKind: RemoteFoldableDisplayKind {
        self == .inner ? .inner : .cover
    }

    func panelUV(forDisplayPoint point: CGPoint, displaySize: CGSize) -> SIMD2<Float> {
        let x = Float(point.x / displaySize.width), y = Float(point.y / displaySize.height)
        switch self {
        case .inner: return SIMD2(1 - y, 1 - x)
        case .cover: return SIMD2(x, 1 - y)
        }
    }

    func pointsPerMetre(displaySize: CGSize, rig: Foldable3DRig) -> CGFloat {
        let panel = self == .inner ? rig.inner : rig.cover
        let axis = rig.meshToRoot * SIMD4(self == .inner ? panel.uAxis : panel.vAxis, 0)
        let metres = simd_length(SIMD3(axis.x, axis.y, axis.z))
        return metres > 0 ? displaySize.height / CGFloat(metres) : 0
    }

    var referenceOpening: Double { self == .inner ? 180 : 0 }
}

// MARK: - Rig & Model Loader

struct Foldable3DRig: Sendable {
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

        static func mix(_ a: JointPose, _ b: JointPose, _ t: Float) -> JointPose {
            JointPose(
                scale: simd_mix(a.scale, b.scale, SIMD3(repeating: t)),
                rotation: simd_slerp(a.rotation, b.rotation, t),
                translation: simd_mix(a.translation, b.translation, SIMD3(repeating: t))
            )
        }
    }

    struct Panel: Sendable {
        var positions: [SIMD3<Float>]
        var uvs: [SIMD2<Float>]
        var triangles: [SIMD3<UInt32>]
        var jointIndices: [Int32]
        var jointWeights: [Float]
        var influencesPerVertex: Int
        var uvOrigin: SIMD3<Float>
        var uAxis: SIMD3<Float>
        var vAxis: SIMD3<Float>

        func restPosition(u: Float, v: Float) -> SIMD3<Float> { uvOrigin + u * uAxis + v * vAxis }

        func nearestVertex(to point: SIMD3<Float>) -> Int {
            positions.indices.min { simd_distance_squared(positions[$0], point) < simd_distance_squared(positions[$1], point) } ?? 0
        }
    }

    struct Button: Sendable, Equatable {
        var joint: Int
        var corners: [SIMD3<Float>]
        var restPose: JointPose?
        var pressedPose: JointPose?

        var centre: SIMD3<Float> { corners.reduce(SIMD3<Float>(repeating: 0), +) / Float(max(corners.count, 1)) }
    }

    var jointParents: [Int]
    var inverseBindPoses: [simd_float4x4]
    var clipFrames: [[JointPose]]
    var frameInterval: Double
    var frameOpenings: [Double]
    var meshToRoot: simd_float4x4
    var inner: Panel
    var cover: Panel
    var buttons: [Button]

    func localPoses(atClipTime time: Double, presses: [Int: Double]) -> [JointPose] {
        var poses = localPoses(atClipTime: time)
        for button in buttons {
            guard let depth = presses[button.joint], depth > 0, button.joint < poses.count,
                  let rest = button.restPose, let pressed = button.pressedPose
            else { continue }
            poses[button.joint] = .mix(rest, pressed, Float(min(depth, 1)))
        }
        return poses
    }

    func posedCorner(_ corner: SIMD3<Float>, of button: Button, skin: [simd_float4x4]) -> SIMD3<Float> {
        let posed = button.joint < skin.count ? skin[button.joint] * SIMD4(corner, 1) : SIMD4(corner, 1)
        let root = meshToRoot * SIMD4(posed.x, posed.y, posed.z, 1)
        return SIMD3(root.x, root.y, root.z)
    }

    func clipTime(forOpening angle: Double) -> Double {
        let clamped = min(max(angle, 0), 180)
        guard let last = frameOpenings.indices.last, last > 0 else { return 0 }
        if clamped >= frameOpenings[0] { return 0 }
        for i in 1...last where frameOpenings[i] <= clamped {
            let a = frameOpenings[i - 1], b = frameOpenings[i]
            let f = a == b ? 0 : (a - clamped) / (a - b)
            return (Double(i - 1) + f) * frameInterval
        }
        return Double(last) * frameInterval
    }

    func localPoses(atClipTime time: Double) -> [JointPose] {
        guard let last = clipFrames.indices.last else { return [] }
        let position = min(max(time / frameInterval, 0), Double(last))
        let i = min(Int(position), max(last - 1, 0))
        let f = Float(position - Double(i))
        guard last > 0 else { return clipFrames[0] }
        return zip(clipFrames[i], clipFrames[i + 1]).map { JointPose.mix($0, $1, f) }
    }

    func skinMatrices(for poses: [JointPose]) -> [simd_float4x4] {
        var model = [simd_float4x4](repeating: matrix_identity_float4x4, count: poses.count)
        for j in poses.indices {
            let local = poses[j].matrix
            let parent = jointParents[j]
            model[j] = parent >= 0 && parent < j ? model[parent] * local : local
        }
        return zip(model, inverseBindPoses).map { $0 * $1 }
    }

    func skinnedVertex(_ index: Int, of panel: Panel, skin: [simd_float4x4]) -> SIMD3<Float> {
        skinnedPoint(panel.positions[index], like: index, of: panel, skin: skin)
    }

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

@MainActor
final class Foldable3DModel {
    let root: Entity
    let skinned: ModelEntity
    let rig: Foldable3DRig
    let innerMaterial: Int
    let coverMaterial: Int
    let variantMaterials: [Foldable3DAppearance: [any Material]]

    struct Failure: Error, CustomStringConvertible {
        let description: String
        init(_ description: String) { self.description = description }
    }

    private init(
        root: Entity, skinned: ModelEntity, rig: Foldable3DRig, innerMaterial: Int, coverMaterial: Int,
        variantMaterials: [Foldable3DAppearance: [any Material]]
    ) {
        self.root = root
        self.skinned = skinned
        self.rig = rig
        self.innerMaterial = innerMaterial
        self.coverMaterial = coverMaterial
        self.variantMaterials = variantMaterials
    }

    func materials(for appearance: Foldable3DAppearance) -> [any Material] {
        variantMaterials[appearance] ?? variantMaterials[.dark] ?? skinned.model?.materials ?? []
    }

    func copy() -> Foldable3DModel? {
        let clone = root.clone(recursive: true)
        var found: ModelEntity?
        func walk(_ entity: Entity) {
            if let model = entity as? ModelEntity, let mesh = model.model?.mesh, !mesh.contents.skeletons.isEmpty { found = model }
            entity.children.forEach(walk)
        }
        walk(clone)
        guard let found else { return nil }
        return Foldable3DModel(
            root: clone, skinned: found, rig: rig, innerMaterial: innerMaterial, coverMaterial: coverMaterial,
            variantMaterials: variantMaterials
        )
    }

    private static let colorVariantSet = "color"
    private static let variantNames: [Foldable3DAppearance: String] = [.dark: "Dark", .light: "Light"]

    private static func loadVariants(contentsOf url: URL) async throws -> [Foldable3DAppearance: Entity] {
        // RealityKit's shared engine must be created on the main thread. The catalog loads off it,
        // and on macOS 26 creates the engine there and crashes when nothing has before. Making a
        // mesh creates it here.
        _ = MeshResource.generateBox(size: 0.01)
        if let catalog = try? await Entity.ConfigurationCatalog(from: url),
           let set = catalog.configurationSets[colorVariantSet],
           variantNames.values.allSatisfy({ set.configurations[$0] != nil }) {
            var entities: [Foldable3DAppearance: Entity] = [:]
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

    static func load(contentsOf url: URL) async throws -> Foldable3DModel {
        let variants = try await loadVariants(contentsOf: url)
        guard let root = variants[.dark] else { throw Failure("The model could not be loaded.") }
        let skinnedEntities = skinnedEntities(in: root)
        guard skinnedEntities.count == 1, let skinned = skinnedEntities.first, let model = skinned.model else {
            throw Failure("Expected one skinned mesh, found \(skinnedEntities.count).")
        }
        var variantMaterials: [Foldable3DAppearance: [any Material]] = [.dark: model.materials]
        if let other = variants[.light], let lightModel = Self.skinnedEntities(in: other).first?.model {
            let byName = Dictionary(
                lightModel.materials.compactMap { material in material.name.map { ($0, material) } },
                uniquingKeysWith: { first, _ in first }
            )
            variantMaterials[.light] = model.materials.map { material in material.name.flatMap { byName[$0] } ?? material }
        }
        let contents = model.mesh.contents
        guard contents.skeletons.count == 1, let skeleton = contents.skeletons.first else { throw Failure("Expected one skeleton.") }
        let jointNames = skinned.jointNames
        guard skeleton.joints.count == jointNames.count, !jointNames.isEmpty else {
            throw Failure("The skeleton does not match the entity's joints.")
        }
        let parents = skeleton.joints.map { $0.parentIndex ?? -1 }
        guard parents.enumerated().allSatisfy({ $0.element < $0.offset }) else {
            throw Failure("The skeleton's joints are not in parent order.")
        }
        let inverseBindPoses = skeleton.joints.map(\.inverseBindPoseMatrix)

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
        let frames: [[Foldable3DRig.JointPose]] = clip.frames.map { transforms in
            transforms.map { Foldable3DRig.JointPose(scale: $0.scale, rotation: $0.rotation, translation: $0.translation) }
        }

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
                parts.append(Part(
                    positions: positions, uvs: part.textureCoordinates?.elements, triangles: triangles,
                    jointIndices: elements.map { Int32($0.jointIndex) }, jointWeights: elements.map(\.weight),
                    influencesPerVertex: perVertex, material: part.materialIndex
                ))
            }
        }
        guard !parts.isEmpty else { throw Failure("The skinned mesh has no skinned triangles.") }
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
        guard pair.count == 2, held[pair.first!] > 0, held[pair.last!] > held[pair.first!] / 4 else {
            throw Failure("The two halves could not be told apart.")
        }
        let byX = pair.sorted { heldX[$0] / Float(held[$0]) < heldX[$1] / Float(held[$1]) }
        let (left, right) = (byX[0], byX[1])
        guard heldX[left] < 0, heldX[right] > 0 else { throw Failure("The halves are not either side of the hinge.") }

        let meshUp = simd_normalize(meshToRoot.inverse * SIMD4<Float>(0, 1, 0, 0))
        func normal(_ joint: Int, _ poses: [Foldable3DRig.JointPose]) -> SIMD3<Float> {
            var m = matrix_identity_float4x4
            var chain: [Int] = []
            var j = joint
            while j >= 0 { chain.append(j); j = parents[j] }
            for k in chain.reversed() { m = m * poses[k].matrix }
            let turned = meshToRoot * m * inverseBindPoses[joint] * meshUp
            return simd_normalize(SIMD3(turned.x, turned.y, turned.z))
        }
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
        var first = window.lowerBound
        while first + 1 < window.upperBound, measured[first + 1].opening > 179.99 { first += 1 }
        let fold = first..<window.upperBound

        func panel(from part: Part) -> Foldable3DRig.Panel? {
            guard let uvs = part.uvs, uvs.count == part.positions.count, part.positions.count >= 4 else { return nil }
            let us = uvs.map(\.x), vs = uvs.map(\.y)
            guard let minU = us.min(), let maxU = us.max(), let minV = vs.min(), let maxV = vs.max(),
                  abs(minU) < 0.03, abs(maxU - 1) < 0.03, abs(minV) < 0.03, abs(maxV - 1) < 0.03
            else { return nil }
            var ata = simd_double3x3(0), atx = simd_double3x3(0)
            for (p, uv) in zip(part.positions, uvs) {
                let row = SIMD3<Double>(1, Double(uv.x), Double(uv.y))
                let target = SIMD3<Double>(Double(p.x), Double(p.y), Double(p.z))
                ata += simd_double3x3(columns: (row * row.x, row * row.y, row * row.z))
                atx += simd_double3x3(columns: (row * target.x, row * target.y, row * target.z))
            }
            guard abs(ata.determinant) > 1e-12 else { return nil }
            let solution = ata.inverse * atx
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
            return Foldable3DRig.Panel(
                positions: part.positions, uvs: uvs, triangles: part.triangles, jointIndices: part.jointIndices,
                jointWeights: part.jointWeights, influencesPerVertex: part.influencesPerVertex,
                uvOrigin: origin, uAxis: uAxis, vAxis: vAxis
            )
        }
        var innerCandidates: [(panel: Foldable3DRig.Panel, material: Int, y: Float)] = []
        var coverCandidates: [(panel: Foldable3DRig.Panel, material: Int, y: Float)] = []
        for part in parts {
            guard let found = panel(from: part) else { continue }
            let rootPts = found.positions.map { meshToRoot * SIMD4($0, 1) }
            let xs = rootPts.map(\.x), ys = rootPts.map(\.y)
            let u = meshToRoot * SIMD4(found.uAxis, 0), v = meshToRoot * SIMD4(found.vAxis, 0)
            let n = simd_normalize(simd_cross(SIMD3(u.x, u.y, u.z), SIMD3(v.x, v.y, v.z)))
            guard abs(n.y) > 0.99, let minX = xs.min(), let maxX = xs.max() else { continue }
            let y = ys.reduce(0, +) / Float(ys.count)
            if y > 0, minX < 0, maxX > 0 { innerCandidates.append((found, part.material, y)) }
            if y < 0, maxX < 0 { coverCandidates.append((found, part.material, y)) }
        }
        func outermost(_ candidates: [(panel: Foldable3DRig.Panel, material: Int, y: Float)], sign: Float) -> (Foldable3DRig.Panel, Int)? {
            candidates.max { $0.y * sign < $1.y * sign }.map { ($0.panel, $0.material) }
        }
        guard let (inner, innerMaterial) = outermost(innerCandidates, sign: 1) else { throw Failure("No inner screen panel.") }
        guard let (cover, coverMaterial) = outermost(coverCandidates, sign: -1) else { throw Failure("No cover screen panel.") }
        guard innerMaterial != coverMaterial, innerMaterial < model.materials.count, coverMaterial < model.materials.count else {
            throw Failure("The screen panels do not have materials of their own.")
        }

        var boxes: [Int: (min: SIMD3<Float>, max: SIMD3<Float>)] = [:]
        for part in parts {
            var joints = Set<Int>()
            for v in part.positions.indices {
                let base = v * part.influencesPerVertex
                let heldJoint = (0..<part.influencesPerVertex).first { part.jointWeights[base + $0] > 0.999 }
                joints.insert(heldJoint.map { Int(part.jointIndices[base + $0]) } ?? -1)
            }
            guard joints.count == 1, let joint = joints.first, joint >= 0, joint != left, joint != right else { continue }
            let low = part.positions.reduce(SIMD3<Float>(repeating: .infinity)) { simd_min($0, $1) }
            let high = part.positions.reduce(SIMD3<Float>(repeating: -.infinity)) { simd_max($0, $1) }
            let box = boxes[joint] ?? (low, high)
            boxes[joint] = (simd_min(box.min, low), simd_max(box.max, high))
        }
        let panelSpan = max(simd_length(inner.uAxis), simd_length(inner.vAxis))
        let buttons = boxes.keys.sorted().compactMap { joint -> Foldable3DRig.Button? in
            guard let box = boxes[joint], simd_length(box.max - box.min) < panelSpan / 4 else { return nil }
            let corners = (0..<8).map { i in
                SIMD3(i & 1 == 0 ? box.min.x : box.max.x, i & 2 == 0 ? box.min.y : box.max.y, i & 4 == 0 ? box.min.z : box.max.z)
            }
            let rest = frames[fold.lowerBound][joint]
            let pressed = frames.max { simd_length($0[joint].translation - rest.translation) < simd_length($1[joint].translation - rest.translation) }?[joint]
            return Foldable3DRig.Button(joint: joint, corners: corners, restPose: rest, pressedPose: pressed)
        }

        let rig = Foldable3DRig(
            jointParents: parents, inverseBindPoses: inverseBindPoses, clipFrames: Array(frames[fold]),
            frameInterval: Double(clip.frameInterval), frameOpenings: measured[fold].map(\.opening),
            meshToRoot: meshToRoot, inner: inner, cover: cover, buttons: buttons
        )
        return Foldable3DModel(
            root: root, skinned: skinned, rig: rig, innerMaterial: innerMaterial, coverMaterial: coverMaterial,
            variantMaterials: variantMaterials
        )
    }
}

// MARK: - Scene, Camera, Springs

enum Foldable3DScene {
    static let cameraDistance: Float = 0.50742
    static let foldDrop: Float = 0.0428

    static func drop(forOpening opening: Double) -> Float {
        foldDrop * Float(1 - min(max(opening, 0), 180) / 180)
    }

    static func orientation(for display: Foldable3DDisplay, quarterTurns: Int) -> simd_quatf {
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
        let spin = simd_quatf(angle: -Float(turns) * .pi / 2, axis: SIMD3(0, 0, 1))
        return (spin * base).normalized
    }

    static func worldPoint(_ point: SIMD3<Float>, opening: Double, orientation: simd_quatf) -> SIMD3<Float> {
        orientation.act(point - SIMD3(0, drop(forOpening: opening), 0))
    }
}

struct Foldable3DCamera: Equatable, Sendable {
    var principalPoint: CGPoint
    var focalLength: CGFloat

    func project(_ world: SIMD3<Float>) -> (point: CGPoint, depth: Float) {
        let depth = max(Foldable3DScene.cameraDistance - world.z, 1e-4)
        return (
            CGPoint(
                x: principalPoint.x + focalLength * CGFloat(world.x / depth),
                y: principalPoint.y - focalLength * CGFloat(world.y / depth)
            ),
            depth
        )
    }

    static func mix(_ a: Foldable3DCamera, _ b: Foldable3DCamera, _ t: CGFloat) -> Foldable3DCamera {
        Foldable3DCamera(
            principalPoint: CGPoint(
                x: a.principalPoint.x + (b.principalPoint.x - a.principalPoint.x) * t,
                y: a.principalPoint.y + (b.principalPoint.y - a.principalPoint.y) * t
            ),
            focalLength: a.focalLength + (b.focalLength - a.focalLength) * t
        )
    }

    static func framing(
        rig: Foldable3DRig, display: Foldable3DDisplay, quarterTurns: Int, pointsPerMetre: CGFloat, screenCenter: CGPoint
    ) -> Foldable3DCamera {
        let panel = display == .inner ? rig.inner : rig.cover
        let opening = display.referenceOpening
        let orientation = Foldable3DScene.orientation(for: display, quarterTurns: quarterTurns)
        let poses = rig.localPoses(atClipTime: rig.clipTime(forOpening: opening))
        let skin = rig.skinMatrices(for: poses)
        let rest = panel.restPosition(u: 0.5, v: 0.5)
        let nearest = panel.nearestVertex(to: rest)
        let centre = Foldable3DScene.worldPoint(
            rig.skinnedPoint(rest, like: nearest, of: panel, skin: skin), opening: opening, orientation: orientation
        )
        let depth = Foldable3DScene.cameraDistance - centre.z
        let focal = pointsPerMetre * CGFloat(depth)
        let seen = CGPoint(x: focal * CGFloat(centre.x / depth), y: -focal * CGFloat(centre.y / depth))
        return Foldable3DCamera(principalPoint: CGPoint(x: screenCenter.x - seen.x, y: screenCenter.y - seen.y), focalLength: focal)
    }
}

struct Foldable3DSpring: Equatable, Sendable {
    var value: Double
    var target: Double
    var velocity: Double = 0
    let smoothTime: Double
    let epsilon: Double
    let settleVelocity: Double

    static func hinge(_ value: Double) -> Foldable3DSpring {
        Foldable3DSpring(value: value, target: value, smoothTime: 0.25, epsilon: 0.05, settleVelocity: 0.5)
    }

    static func zoom(_ value: Double) -> Foldable3DSpring {
        Foldable3DSpring(value: value, target: value, smoothTime: 0.22, epsilon: 0.001, settleVelocity: 0.01)
    }

    static func press(from value: Double, velocity: Double = 0) -> Foldable3DSpring {
        Foldable3DSpring(value: value, target: 1.25, velocity: velocity, smoothTime: 0.05, epsilon: 0.001, settleVelocity: 0.01)
    }

    static func release(from value: Double, velocity: Double = 0) -> Foldable3DSpring {
        Foldable3DSpring(value: value, target: -0.05, velocity: velocity, smoothTime: 0.12, epsilon: 0.001, settleVelocity: 0.01)
    }

    var isSettled: Bool { value == target && velocity == 0 }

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

struct Foldable3DOrientationSpring: Equatable, Sendable {
    var value: simd_quatf
    var target: simd_quatf
    var velocity = SIMD4<Double>(repeating: 0)
    static let smoothTime = 0.18

    init(_ value: simd_quatf) {
        self.value = value
        self.target = value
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

// MARK: - Grid Binding, Outline Hull, Hardware Buttons

enum Foldable3DHull {
    static func hull(_ points: [CGPoint]) -> [CGPoint] {
        let sorted = points.sorted { $0.x != $1.x ? $0.x < $1.x : $0.y < $1.y }
        guard sorted.count > 2 else { return sorted }
        func cross(_ o: CGPoint, _ a: CGPoint, _ b: CGPoint) -> CGFloat {
            (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x)
        }
        var lower: [CGPoint] = []
        for p in sorted {
            while lower.count >= 2, cross(lower[lower.count - 2], lower[lower.count - 1], p) <= 0 { lower.removeLast() }
            lower.append(p)
        }
        var upper: [CGPoint] = []
        for p in sorted.reversed() {
            while upper.count >= 2, cross(upper[upper.count - 2], upper[upper.count - 1], p) <= 0 { upper.removeLast() }
            upper.append(p)
        }
        return Array(lower.dropLast() + upper.dropLast())
    }

    static func pictureOutline(for display: Foldable3DDisplay, rig: Foldable3DRig) -> [Float] {
        let panel = display == .inner ? rig.inner : rig.cover
        let points = panel.uvs.map { uv -> CGPoint in
            switch display {
            case .inner: CGPoint(x: CGFloat(1 - uv.y), y: CGFloat(1 - uv.x))
            case .cover: CGPoint(x: CGFloat(uv.x), y: CGFloat(1 - uv.y))
            }
        }
        let poly = hull(points)
        var flat: [Float] = []
        flat.reserveCapacity(poly.count * 2)
        for p in poly {
            flat.append(Float(p.x))
            flat.append(Float(p.y))
        }
        return flat
    }
}

struct Foldable3DGridBinding: Sendable {
    private enum Anchor: Sendable {
        case triangle(Int, SIMD3<Float>)
        case beside(SIMD3<Float>, vertex: Int)
    }

    let display: Foldable3DDisplay
    let displaySize: CGSize
    let screenInCanvas: CGRect
    private struct Sampling: Sendable {
        let xs: [Float]
        let ys: [Float]
        let screenColumns: ClosedRange<Int>
        let screenRows: ClosedRange<Int>
        let anchors: [Anchor]
    }

    let outline: [Float]
    private let settledSampling: Sampling
    private let motionSampling: Sampling

    static let screenColumnCount = 16
    static let screenRowCount = 24
    static let hingeBand: CGFloat = 0.12
    static let hingeRowCount = 24

    init(rig: Foldable3DRig, display: Foldable3DDisplay, displaySize: CGSize, screenInCanvas screen: CGRect, canvasSize: CGSize) {
        self.display = display
        self.displaySize = displaySize
        self.screenInCanvas = screen
        self.outline = Foldable3DHull.pictureOutline(for: display, rig: rig)
        let panel = display == .inner ? rig.inner : rig.cover
        func lines(_ start: CGFloat, _ length: CGFloat, _ canvas: CGFloat, fractions: [CGFloat]) -> ([CGFloat], ClosedRange<Int>) {
            var values: [CGFloat] = start > 0 ? [0] : []
            let first = values.count
            values += fractions.map { start + $0 * length }
            let last = values.count - 1
            if start + length < canvas { values.append(canvas) }
            return (values, first...last)
        }
        let columnFractions = (0...Self.screenColumnCount).map { CGFloat($0) / CGFloat(Self.screenColumnCount) }
        let rowFractions: [CGFloat]
        if display == .inner {
            let band = Self.hingeBand
            let outer = (0...Self.screenRowCount / 2).map { CGFloat($0) / CGFloat(Self.screenRowCount / 2) * (0.5 - band) }
            let inner = (1..<Self.hingeRowCount).map { 0.5 - band + 2 * band * CGFloat($0) / CGFloat(Self.hingeRowCount) }
            rowFractions = outer + inner + outer.reversed().map { 1 - $0 }
        } else {
            rowFractions = (0...Self.screenRowCount).map { CGFloat($0) / CGFloat(Self.screenRowCount) }
        }
        let (xsCG, cols) = lines(screen.minX, screen.width, canvasSize.width, fractions: columnFractions)
        let (ysCG, rows) = lines(screen.minY, screen.height, canvasSize.height, fractions: rowFractions)

        var anchors: [Anchor] = []
        anchors.reserveCapacity(xsCG.count * ysCG.count)
        let buckets = TriangleBuckets(panel)
        for y in ysCG {
            for x in xsCG {
                let uv = display.panelUV(forDisplayPoint: CGPoint(x: x - screen.minX, y: y - screen.minY), displaySize: displaySize)
                if let (triangle, weights) = Self.triangle(containing: uv, in: panel, buckets: buckets) {
                    anchors.append(.triangle(triangle, weights))
                } else {
                    let rest = panel.restPosition(u: uv.x, v: uv.y)
                    anchors.append(.beside(rest, vertex: panel.nearestVertex(to: rest)))
                }
            }
        }
        settledSampling = Sampling(
            xs: xsCG.map(Float.init), ys: ysCG.map(Float.init),
            screenColumns: cols, screenRows: rows, anchors: anchors
        )

        // Keep both sides of every screen edge and every row in the curved hinge band.
        let columns = xsCG.indices.filter { !cols.contains($0) || ($0 - cols.lowerBound).isMultiple(of: 2) }
        let hingeStart = rows.lowerBound + Self.screenRowCount / 2
        let hingeEnd = hingeStart + Self.hingeRowCount
        let rowsKept = ysCG.indices.filter {
            !rows.contains($0) || ($0 - rows.lowerBound).isMultiple(of: 2)
                || (display == .inner && (hingeStart...hingeEnd).contains($0))
        }
        func keptRange(_ original: ClosedRange<Int>, in indices: [Int]) -> ClosedRange<Int> {
            let start = indices.prefix { $0 < original.lowerBound }.count
            let end = indices.prefix { $0 <= original.upperBound }.count - 1
            return start...end
        }
        motionSampling = Sampling(
            xs: columns.map { Float(xsCG[$0]) }, ys: rowsKept.map { Float(ysCG[$0]) },
            screenColumns: keptRange(cols, in: columns),
            screenRows: keptRange(rows, in: rowsKept),
            anchors: rowsKept.flatMap { row in columns.map { col in anchors[row * xsCG.count + col] } }
        )
    }

    private struct TriangleBuckets {
        static let cells = 32
        private var lists: [[Int]]

        init(_ panel: Foldable3DRig.Panel) {
            lists = Array(repeating: [], count: Self.cells * Self.cells)
            for (index, triangle) in panel.triangles.enumerated() {
                let a = panel.uvs[Int(triangle.x)], b = panel.uvs[Int(triangle.y)], c = panel.uvs[Int(triangle.z)]
                let low = Self.cell(pointwiseMin(pointwiseMin(a, b), c) - 1e-4)
                let high = Self.cell(pointwiseMax(pointwiseMax(a, b), c) + 1e-4)
                for row in low.y...high.y {
                    for column in low.x...high.x { lists[row * Self.cells + column].append(index) }
                }
            }
        }

        private static func cell(_ uv: SIMD2<Float>) -> (x: Int, y: Int) {
            let last = Float(cells - 1)
            return (Int(min(max(uv.x * Float(cells), 0), last)), Int(min(max(uv.y * Float(cells), 0), last)))
        }

        func triangles(near uv: SIMD2<Float>) -> [Int] {
            let c = Self.cell(uv)
            return lists[c.y * Self.cells + c.x]
        }
    }

    private static func triangle(containing uv: SIMD2<Float>, in panel: Foldable3DRig.Panel, buckets: TriangleBuckets) -> (Int, SIMD3<Float>)? {
        guard uv.x >= -1e-4, uv.x <= 1 + 1e-4, uv.y >= -1e-4, uv.y <= 1 + 1e-4 else { return nil }
        for index in buckets.triangles(near: uv) {
            let triangle = panel.triangles[index]
            let a = panel.uvs[Int(triangle.x)], b = panel.uvs[Int(triangle.y)], c = panel.uvs[Int(triangle.z)]
            guard uv.x >= min(a.x, b.x, c.x) - 1e-5, uv.x <= max(a.x, b.x, c.x) + 1e-5,
                  uv.y >= min(a.y, b.y, c.y) - 1e-5, uv.y <= max(a.y, b.y, c.y) + 1e-5
            else { continue }
            let v0 = b - a, v1 = c - a, v2 = uv - a
            let det = v0.x * v1.y - v1.x * v0.y
            guard abs(det) > 1e-12 else { continue }
            let w1 = (v2.x * v1.y - v1.x * v2.y) / det
            let w2 = (v0.x * v2.y - v2.x * v0.y) / det
            let w0 = 1 - w1 - w2
            if w0 >= -1e-5, w1 >= -1e-5, w2 >= -1e-5 { return (index, SIMD3(w0, w1, w2)) }
        }
        return nil
    }

    func project(
        rig: Foldable3DRig, opening: Double, orientation: simd_quatf, camera: Foldable3DCamera, moving: Bool = false
    ) -> (mesh: RemoteFoldableScreenMesh, signedArea: CGFloat) {
        let panel = display == .inner ? rig.inner : rig.cover
        let skin = rig.skinMatrices(for: rig.localPoses(atClipTime: rig.clipTime(forOpening: opening)))
        var skinned: [Int: SIMD3<Float>] = [:]
        func vertex(_ index: Int) -> SIMD3<Float> {
            if let known = skinned[index] { return known }
            let posed = rig.skinnedVertex(index, of: panel, skin: skin)
            skinned[index] = posed
            return posed
        }
        let sampling = moving ? motionSampling : settledSampling
        var points: [Float] = []
        var depths: [Float] = []
        points.reserveCapacity(sampling.anchors.count * 2)
        depths.reserveCapacity(sampling.anchors.count)
        for anchor in sampling.anchors {
            let root: SIMD3<Float>
            switch anchor {
            case .triangle(let index, let weights):
                let triangle = panel.triangles[index]
                root = weights.x * vertex(Int(triangle.x)) + weights.y * vertex(Int(triangle.y)) + weights.z * vertex(Int(triangle.z))
            case .beside(let rest, let nearest):
                root = rig.skinnedPoint(rest, like: nearest, of: panel, skin: skin)
            }
            let seen = camera.project(Foldable3DScene.worldPoint(root, opening: opening, orientation: orientation))
            points.append(Float(seen.point.x))
            points.append(Float(seen.point.y))
            depths.append(seen.depth)
        }
        let cols = sampling.xs.count
        func pt(_ col: Int, _ row: Int) -> CGPoint {
            let i = (row * cols + col) * 2
            return CGPoint(x: CGFloat(points[i]), y: CGFloat(points[i + 1]))
        }
        let corners = [
            pt(sampling.screenColumns.lowerBound, sampling.screenRows.lowerBound),
            pt(sampling.screenColumns.upperBound, sampling.screenRows.lowerBound),
            pt(sampling.screenColumns.upperBound, sampling.screenRows.upperBound),
            pt(sampling.screenColumns.lowerBound, sampling.screenRows.upperBound),
        ]
        let signedArea = corners.indices.reduce(CGFloat(0)) { sum, i in
            let a = corners[i], b = corners[(i + 1) % corners.count]
            return sum + (a.x * b.y - b.x * a.y)
        }
        let mesh = RemoteFoldableScreenMesh(
            xs: sampling.xs,
            ys: sampling.ys,
            screenColStart: UInt16(sampling.screenColumns.lowerBound),
            screenColEnd: UInt16(sampling.screenColumns.upperBound),
            screenRowStart: UInt16(sampling.screenRows.lowerBound),
            screenRowEnd: UInt16(sampling.screenRows.upperBound),
            screenX: Float(screenInCanvas.minX),
            screenY: Float(screenInCanvas.minY),
            screenWidth: Float(screenInCanvas.width),
            screenHeight: Float(screenInCanvas.height),
            points: points,
            depths: depths,
            outline: outline,
            displayWidth: Float(displaySize.width),
            displayHeight: Float(displaySize.height)
        )
        return (mesh, signedArea)
    }
}

struct Foldable3DButtonBinding: Sendable {
    struct Place: Equatable, Sendable {
        var button: RemoteButton
        var rect: CGRect
    }

    let matches: [(button: RemoteButton, rigButton: Foldable3DRig.Button)]
    static let matchDistance: Float = 0.12

    /// Matches the physical hardware buttons once against the open inner panel in rest pose, where
    /// every button sits directly beside its panel edge; skinning carries those exact joints into
    /// place at every fold angle from closed (cover) to open (inner).
    init(rig: Foldable3DRig) {
        let displaySize = CGSize(width: 669, height: 951)
        let inset: CGFloat = 17
        let buttonDepth: CGFloat = 4
        let margin: CGFloat = buttonDepth + 1
        let screen = CGRect(x: margin + inset, y: margin + inset, width: displaySize.width, height: displaySize.height)
        let bodyOrigin = CGPoint(x: margin, y: margin)
        let places: [Place] = [
            Place(button: .volumeUp, rect: CGRect(x: bodyOrigin.x - buttonDepth, y: bodyOrigin.y + 147 - 33, width: buttonDepth + 1, height: 66)),
            Place(button: .volumeDown, rect: CGRect(x: bodyOrigin.x - buttonDepth, y: bodyOrigin.y + 221 - 33, width: buttonDepth + 1, height: 66)),
            Place(button: .lock, rect: CGRect(x: bodyOrigin.x + 252 - 56.5, y: bodyOrigin.y - buttonDepth, width: 113, height: buttonDepth + 1)),
        ]

        let panel = rig.inner
        let normal = simd_normalize(simd_cross(panel.uAxis, panel.vAxis))
        let span = max(simd_length(panel.uAxis), simd_length(panel.vAxis))
        func across(_ point: SIMD3<Float>) -> SIMD3<Float> { point - simd_dot(point, normal) * normal }
        var unused = rig.buttons
        var matches: [(button: RemoteButton, rigButton: Foldable3DRig.Button)] = []
        for place in places {
            let uv = Foldable3DDisplay.inner.panelUV(
                forDisplayPoint: CGPoint(x: place.rect.midX - screen.minX, y: place.rect.midY - screen.minY),
                displaySize: displaySize
            )
            let drawn = across(panel.restPosition(u: uv.x, v: uv.y))
            let ranked = unused.indices.map { (index: $0, distance: simd_length(across(unused[$0].centre) - drawn)) }
            guard let best = ranked.min(by: { $0.distance < $1.distance }), best.distance < Self.matchDistance * span else { continue }
            matches.append((place.button, unused.remove(at: best.index)))
        }
        self.matches = matches
    }

    func regions(
        rig: Foldable3DRig, skin: [simd_float4x4], opening: Double, orientation: simd_quatf, camera: Foldable3DCamera
    ) -> [RemoteFoldableButtonRegion] {
        matches.map { match in
            let seen = match.rigButton.corners.map { corner in
                camera.project(Foldable3DScene.worldPoint(
                    rig.posedCorner(corner, of: match.rigButton, skin: skin), opening: opening, orientation: orientation
                ))
            }
            let centre = camera.project(Foldable3DScene.worldPoint(
                rig.posedCorner(match.rigButton.centre, of: match.rigButton, skin: skin), opening: opening, orientation: orientation
            ))
            let poly = Foldable3DHull.hull(seen.map(\.point))
            var outline: [Float] = []
            outline.reserveCapacity(poly.count * 2)
            for p in poly {
                outline.append(Float(p.x))
                outline.append(Float(p.y))
            }
            return RemoteFoldableButtonRegion(
                button: match.button,
                outline: outline,
                centreX: Float(centre.point.x),
                centreY: Float(centre.point.y),
                depth: centre.depth
            )
        }
    }
}

// MARK: - RealityKit Renderer + Cropped PNG Encoding

@MainActor
final class Foldable3DRenderer {
    let model: Foldable3DModel
    private let liveCounts: HostLiveCounts
    private let renderer: RealityRenderer
    private let wrapper = Entity()
    private let dropper = Entity()
    private let camera = PerspectiveCamera()
    private let device: any MTLDevice
    private var ring: [(surface: IOSurface, texture: any MTLTexture)] = []
    private var ringIndex = 0
    private var shellMaterials: [any Material]
    private(set) var activeDisplay: Foldable3DDisplay?
    private(set) var appearance = Foldable3DAppearance.dark
    let radius: Float

    var keepsShowing: Foldable3DDisplay? {
        didSet { if keepsShowing != oldValue { applyMaterials() } }
    }

    init(model: Foldable3DModel, liveCounts: HostLiveCounts = .unowned) throws {
        self.liveCounts = liveCounts
        guard let device = MTLCreateSystemDefaultDevice() else { throw Foldable3DModel.Failure("No Metal device.") }
        self.device = device
        self.model = model
        renderer = try RealityRenderer()
        shellMaterials = Self.shellMaterials(for: model.materials(for: .dark))
        let bounds = model.root.visualBounds(relativeTo: nil)
        radius = max(simd_length(bounds.min), simd_length(bounds.max), 0.01)

        if model.root.parent != nil { model.root.removeFromParent() }
        dropper.addChild(model.root)
        wrapper.addChild(dropper)
        renderer.entities.append(wrapper)
        camera.camera.near = 0.01
        camera.camera.far = 10
        camera.look(at: SIMD3(0, 0, 0), from: SIMD3(0, 0, Foldable3DScene.cameraDistance), upVector: SIMD3(0, 1, 0), relativeTo: nil)
        renderer.entities.append(camera)
        renderer.activeCamera = camera
        renderer.cameraSettings.colorBackground = .color(CGColor(srgbRed: 0, green: 0, blue: 0, alpha: 0))
        if let light = Self.defaultLight() { renderer.lighting.resource = light }
        renderer.lighting.intensityExponent = Self.lightExponent
        setActiveDisplay(.inner)
        liveCounts.add(.renderers)
    }

    deinit {
        liveCounts.remove(.renderers)
    }

    func setActiveDisplay(_ display: Foldable3DDisplay) {
        guard display != activeDisplay else { return }
        activeDisplay = display
        applyMaterials()
    }

    func setAppearance(_ appearance: Foldable3DAppearance) {
        guard appearance != self.appearance else { return }
        self.appearance = appearance
        shellMaterials = Self.shellMaterials(for: model.materials(for: appearance))
        applyMaterials()
    }

    private func applyMaterials() {
        guard let display = activeDisplay, var component = model.skinned.model else { return }
        var materials = shellMaterials
        let off = UnlitMaterial(color: .black)
        materials[model.innerMaterial] = display == .inner || keepsShowing == .inner ? OcclusionMaterial() : off
        materials[model.coverMaterial] = display == .cover || keepsShowing == .cover ? OcclusionMaterial() : off
        component.materials = materials
        model.skinned.model = component
    }

    struct RenderTiming: Sendable {
        var gpuStart: UInt64
        var gpuEnd: UInt64
        var scanStart: UInt64 = 0
        var scanEnd: UInt64 = 0
        var encodeEnd: UInt64 = 0
    }

    struct RenderedShell: Sendable {
        var png: Data
        var rect: CGRect
        var timing: RenderTiming?
    }

    /// A shell drawn on the GPU into one of the renderer's surfaces, waiting for its crop and PNG
    /// encode. The renderer keeps three surfaces in a ring, so at most two drawn shells may wait
    /// for their encode while the next one is drawn.
    struct DrawnShell: @unchecked Sendable {
        fileprivate let surface: IOSurface
        let square: CGRect
        let pixels: Int
        let timing: RenderTiming?

        /// Crops to the tight non-empty alpha bounding box and encodes a PNG. Call it off the main
        /// actor.
        func encode() -> RenderedShell? {
            Foldable3DRenderer.cropAndEncodePNG(surface: surface, square: square, pixels: pixels, timing: timing)
        }
    }

    /// Renders the shell into an IOSurface on the GPU, then crops to the tight non-empty alpha
    /// bounding box and encodes a PNG off the main actor.
    func render(
        opening: Double, orientation: simd_quatf, camera view: Foldable3DCamera, square: CGRect, pixels: Int,
        presses: [Int: Double], measure: Bool
    ) async -> RenderedShell? {
        guard let drawn = await draw(
            opening: opening, orientation: orientation, camera: view, square: square, pixels: pixels,
            presses: presses, measure: measure
        ) else { return nil }
        return await Task.detached(priority: .userInitiated) { drawn.encode() }.value
    }

    /// Renders the shell into the next IOSurface of the ring on the GPU and returns once the GPU
    /// has finished, leaving the crop and encode to the caller.
    func draw(
        opening: Double, orientation: simd_quatf, camera view: Foldable3DCamera, square: CGRect, pixels: Int,
        presses: [Int: Double], measure: Bool
    ) async -> DrawnShell? {
        let rig = model.rig
        let poses = rig.localPoses(atClipTime: rig.clipTime(forOpening: opening), presses: presses)
        model.skinned.jointTransforms = poses.map { Transform(scale: $0.scale, rotation: $0.rotation, translation: $0.translation) }
        wrapper.orientation = orientation
        dropper.position = SIMD3(0, -Foldable3DScene.drop(forOpening: opening), 0)
        camera.camera.fieldOfViewInDegrees = Float(2 * atan(square.width / 2 / max(view.focalLength, 1)) * 180 / .pi)

        let clampedPixels = min(max(pixels, 32), Self.maximumPixels)
        guard let target = nextTarget(pixels: clampedPixels) else { return nil }
        let gpuStart = measure ? RemoteClock.nowMicros() : 0
        let gpuEnd: UInt64? = await withCheckedContinuation { continuation in
            do {
                let output = try RealityRenderer.CameraOutput(.singleProjection(colorTexture: target.texture))
                try renderer.updateAndRender(deltaTime: 0, cameraOutput: output) { _ in
                    continuation.resume(returning: measure ? RemoteClock.nowMicros() : 0)
                }
            } catch {
                continuation.resume(returning: nil)
            }
        }
        guard let gpuEnd else { return nil }
        let timing = measure ? RenderTiming(gpuStart: gpuStart, gpuEnd: gpuEnd) : nil
        return DrawnShell(surface: target.surface, square: square, pixels: clampedPixels, timing: timing)
    }

    static let maximumPixels = 2048

    private func nextTarget(pixels: Int) -> (surface: IOSurface, texture: any MTLTexture)? {
        if ring.first?.surface.width != pixels {
            ring = (0..<3).compactMap { _ in makeTarget(pixels: pixels) }
            ringIndex = 0
        }
        guard !ring.isEmpty else { return nil }
        ringIndex = (ringIndex + 1) % ring.count
        return ring[ringIndex]
    }

    private func makeTarget(pixels: Int) -> (surface: IOSurface, texture: any MTLTexture)? {
        let bytesPerRow = (pixels * 4 + 63) / 64 * 64
        guard let surface = IOSurface(properties: [
            .width: pixels, .height: pixels, .bytesPerElement: 4, .bytesPerRow: bytesPerRow,
            .pixelFormat: UInt32(0x4247_5241),
        ]) else { return nil }
        if let space = CGColorSpace(name: CGColorSpace.sRGB)?.copyPropertyList() {
            IOSurfaceSetValue(surface, kIOSurfaceColorSpace, space)
        }
        let descriptor = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .bgra8Unorm_srgb, width: pixels, height: pixels, mipmapped: false)
        descriptor.usage = [.renderTarget, .shaderRead]
        descriptor.storageMode = .shared
        guard let texture = device.makeTexture(descriptor: descriptor, iosurface: surface, plane: 0) else { return nil }
        return (surface, texture)
    }

    /// Finds the exact nonempty alpha bounds with a vectorized channel extraction and row scans.
    nonisolated static func alphaBounds(
        base: UnsafeMutableRawPointer, width: Int, height: Int, bytesPerRow: Int
    ) -> CGRect? {
        let alpha = UnsafeMutablePointer<UInt8>.allocate(capacity: width * height)
        defer { alpha.deallocate() }
        let empty = UnsafeMutablePointer<UInt8>.allocate(capacity: width)
        empty.initialize(repeating: 0, count: width)
        defer { empty.deallocate() }
        var bgra = vImage_Buffer(data: base, height: UInt(height), width: UInt(width), rowBytes: bytesPerRow)
        var plane = vImage_Buffer(data: alpha, height: UInt(height), width: UInt(width), rowBytes: width)
        guard vImageExtractChannel_ARGB8888(&bgra, &plane, 3, vImage_Flags(kvImageDoNotTile)) == kvImageNoError else {
            return nil
        }

        var left = width
        var right = -1
        var top: Int?
        var bottom = 0
        for y in 0..<height {
            let row = alpha + y * width
            if memcmp(row, empty, width) == 0 { continue }
            if top == nil { top = y }
            bottom = y

            // Pixels between the previously seen edges cannot enlarge the crop.
            if memcmp(row, empty, left) != 0 {
                var start = 0
                var end = left - 1
                while start < end {
                    let middle = (start + end) / 2
                    if memcmp(row + start, empty, middle - start + 1) == 0 {
                        start = middle + 1
                    } else {
                        end = middle
                    }
                }
                left = start
            }
            if memcmp(row + (right + 1), empty, width - right - 1) != 0 {
                var start = right + 1
                var end = width - 1
                while start < end {
                    let middle = (start + end + 1) / 2
                    if memcmp(row + middle, empty, end - middle + 1) == 0 {
                        end = middle - 1
                    } else {
                        start = middle
                    }
                }
                right = start
            }
        }

        guard let top else { return CGRect(x: 0, y: 0, width: 1, height: 1) }
        let x = max(0, left - 1)
        let y = max(0, top - 1)
        return CGRect(x: x, y: y, width: min(width, right + 2) - x, height: min(height, bottom + 2) - y)
    }

    /// Encodes only the tight alpha crop, padded by one pixel.
    nonisolated static func cropAndEncodePNG(
        surface: IOSurface, square: CGRect, pixels: Int, timing: RenderTiming?
    ) -> RenderedShell? {
        var timing = timing
        if timing != nil { timing?.scanStart = RemoteClock.nowMicros() }
        surface.lock(options: .readOnly, seed: nil)
        defer { surface.unlock(options: .readOnly, seed: nil) }
        let bytesPerRow = surface.bytesPerRow
        let base = surface.baseAddress
        guard let crop = alphaBounds(base: base, width: surface.width, height: surface.height, bytesPerRow: bytesPerRow) else {
            return nil
        }
        let minX = Int(crop.minX)
        let minY = Int(crop.minY)
        if timing != nil { timing?.scanEnd = RemoteClock.nowMicros() }
        let cropW = Int(crop.width)
        let cropH = Int(crop.height)
        let offset = minY * bytesPerRow + minX * 4
        let byteCount = (cropH - 1) * bytesPerRow + cropW * 4
        // Zero-copy view into the locked IOSurface; the surface stays locked through Finalize.
        guard let provider = CGDataProvider(
                  dataInfo: nil, data: base.advanced(by: offset), size: byteCount, releaseData: { _, _, _ in }
              ),
              let space = CGColorSpace(name: CGColorSpace.sRGB),
              let cg = CGImage(
                  width: cropW, height: cropH, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: bytesPerRow,
                  space: space,
                  bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue),
                  provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent
              )
        else { return nil }

        let out = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(out, UTType.png.identifier as CFString, 1, nil) else { return nil }
        let pngOptions: CFDictionary = [
            kCGImagePropertyPNGDictionary: [
                kCGImagePropertyPNGCompressionFilter: IMAGEIO_PNG_FILTER_SUB,
            ],
        ] as CFDictionary
        CGImageDestinationAddImage(destination, cg, pngOptions)
        guard CGImageDestinationFinalize(destination) else { return nil }

        if timing != nil { timing?.encodeEnd = RemoteClock.nowMicros() }
        let scale = square.width / CGFloat(pixels)
        let rect = CGRect(
            x: square.minX + CGFloat(minX) * scale,
            y: square.minY + CGFloat(minY) * scale,
            width: CGFloat(cropW) * scale,
            height: CGFloat(cropH) * scale
        )
        return RenderedShell(png: out as Data, rect: rect, timing: timing)
    }

    // MARK: Device Hub Look

    static let lightExponent: Float = -0.4

    private static func shellMaterials(for originals: [any Material]) -> [any Material] {
        originals.map { original in
            guard let name = original.name, let entry = shellTable[name] else { return original }
            guard let lit = entry.lit else { return UnlitMaterial(color: .black) }
            let colour = CGColor(srgbRed: entry.grey, green: entry.grey, blue: entry.grey, alpha: 1)
            var material = PhysicallyBasedMaterial()
            material.baseColor = .init(tint: .init(cgColor: colour) ?? .gray)
            material.roughness = .init(floatLiteral: lit.roughness)
            material.metallic = .init(floatLiteral: lit.metallic)
            material.specular = .init(floatLiteral: lit.specular)
            if lit.opacity < 1 {
                material.blending = .transparent(opacity: .init(floatLiteral: lit.opacity))
            }
            return material
        }
    }

    private struct ShellEntry {
        var grey: CGFloat
        var lit: (roughness: Float, metallic: Float, specular: Float, opacity: Float)?
    }

    private static let shellTable: [String: ShellEntry] = [
        "BpyJHmntcFyNbpi": ShellEntry(grey: 0.5705, lit: (1, 1, 0.5, 1)),
        "DalMywJTbMzKHhJ": ShellEntry(grey: 0.4756, lit: (1, 1, 0.5, 1)),
        "HCGQGgQPyxtjDwz": ShellEntry(grey: 0.4756, lit: (0.5, 0, 0.5, 1)),
        "HtHHabetaCtVdYj": ShellEntry(grey: 0.3706, lit: nil),
        "KQflzzRyzmDVLKR": ShellEntry(grey: 0.3706, lit: nil),
        "NgeeybQSjqpuSBr": ShellEntry(grey: 0.5741, lit: (1, 1, 0.5, 1)),
        "PLzJQjJEDhjIwvC": ShellEntry(grey: 0.5741, lit: nil),
        "TzYENmopFAzWHxj": ShellEntry(grey: 0.5741, lit: nil),
        "UzUzwPKtObjRjQN": ShellEntry(grey: 0.7541, lit: (1, 1, 0, 1)),
        "angCfuidNsLdRXd": ShellEntry(grey: 0.5705, lit: (1, 1, 0, 1)),
        "cVTxCUWyGoaEFOH": ShellEntry(grey: 0.5705, lit: nil),
        "cbPOUScIEwDvetK": ShellEntry(grey: 0.5741, lit: (1, 1, 0.5, 1)),
        "koAgRGAzVMlaxZO": ShellEntry(grey: 0.5705, lit: (1, 1, 0, 1)),
        "mcThCvSMUbymmZu": ShellEntry(grey: 0.5741, lit: (1, 1, 0.5, 1)),
        "oDtAtvTEJpneDvo": ShellEntry(grey: 0.5705, lit: (0.5, 0, 0.5, 0)),
        "tDyevDmZRbbFVYk": ShellEntry(grey: 0.5705, lit: (1, 1, 0.5, 1)),
        "vRKRfcmuxoTczcH": ShellEntry(grey: 0.5705, lit: (1, 1, 0, 1)),
        "wNuugqgtovLtQlc": ShellEntry(grey: 0.5705, lit: (1, 1, 0.5, 1)),
        "zQbRMtkwMXgbghg": ShellEntry(grey: 0.5705, lit: (1, 1, 0.5, 0)),
    ]

    private static func defaultLight() -> EnvironmentResource? {
        typealias DefaultObject = @convention(thin) () -> EnvironmentResource
        guard let handle = dlopen(nil, RTLD_NOW),
              let symbol = dlsym(handle, "$s10RealityKit19EnvironmentResourceC13defaultObjectACyFZ")
        else { return nil }
        return unsafeBitCast(symbol, to: DefaultObject.self)()
    }
}

#endif
