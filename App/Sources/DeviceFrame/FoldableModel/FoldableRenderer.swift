import CoreGraphics
import Foundation
import IOSurface
import Metal
import RealityKit
import simd

/// Renders Xcode's foldable model the way Device Hub does: RealityKit, one perspective camera on
/// +Z, the built-in image-based light and no other lights, a clear background, and the screens
/// as holes (occlusion material) for the live picture behind to show through.
///
/// Frames go into a small ring of IOSurfaces that a layer can show directly.
@MainActor
final class FoldableRenderer {
    let model: FoldableModel
    private let renderer: RealityRenderer
    private let wrapper = Entity()
    private let dropper = Entity()
    private let camera = PerspectiveCamera()
    private let device: any MTLDevice
    private var ring: [(surface: IOSurface, texture: any MTLTexture)] = []
    private var ringIndex = 0
    private var shellMaterials: [any Material]
    private(set) var activeDisplay: FoldableDisplay?
    /// The colour variant drawn; dark until told otherwise.
    private(set) var appearance = FoldableAppearance.dark
    /// The model's radius about the hinge, in metres: what the camera must see whatever the pose.
    let radius: Float

    init(model: FoldableModel) throws {
        guard let device = MTLCreateSystemDefaultDevice() else { throw FoldableModel.Failure("No Metal device.") }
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
        camera.look(at: SIMD3(0, 0, 0), from: SIMD3(0, 0, FoldableScene.cameraDistance), upVector: SIMD3(0, 1, 0), relativeTo: nil)
        renderer.entities.append(camera)
        renderer.activeCamera = camera
        renderer.cameraSettings.colorBackground = .color(CGColor(srgbRed: 0, green: 0, blue: 0, alpha: 0))
        if let light = Self.defaultLight() { renderer.lighting.resource = light }
        renderer.lighting.intensityExponent = Self.lightExponent
        setActiveDisplay(.inner)
    }

    /// Shows the live picture through `display`'s panel; the other panel is a dark screen.
    func setActiveDisplay(_ display: FoldableDisplay) {
        guard display != activeDisplay else { return }
        activeDisplay = display
        applyMaterials()
    }

    /// Draws the model's colour variant for `appearance`, as Device Hub follows the app's.
    func setAppearance(_ appearance: FoldableAppearance) {
        guard appearance != self.appearance else { return }
        self.appearance = appearance
        shellMaterials = Self.shellMaterials(for: model.materials(for: appearance))
        applyMaterials()
    }

    /// The display just left, whose panel stays a hole too while the other display is in use:
    /// for its last picture to turn away with its half as the device opens or closes, as Device
    /// Hub shows it.
    var keepsShowing: FoldableDisplay? {
        didSet { if keepsShowing != oldValue { applyMaterials() } }
    }

    /// The materials drawn now, slot for slot.
    var materials: [any Material] { model.skinned.model?.materials ?? [] }

    private func applyMaterials() {
        guard let display = activeDisplay, var component = model.skinned.model else { return }
        var materials = shellMaterials
        let off = UnlitMaterial(color: .black)
        materials[model.innerMaterial] = display == .inner || keepsShowing == .inner ? OcclusionMaterial() : off
        materials[model.coverMaterial] = display == .cover || keepsShowing == .cover ? OcclusionMaterial() : off
        component.materials = materials
        model.skinned.model = component
    }

    /// Renders the model folded `opening` degrees apart and turned by `orientation`, seen by
    /// `camera`, over the square `side` view points wide centred on the camera's principal
    /// point, at `pixelsPerPoint`. `completion` gets the surface once the GPU has drawn it.
    func render(opening: Double, orientation: simd_quatf, camera view: FoldableCamera, side: CGFloat, pixelsPerPoint: CGFloat,
                presses: [Int: Double] = [:], completion: @escaping @MainActor (IOSurface?) -> Void) {
        let rig = model.rig
        let poses = rig.localPoses(atClipTime: rig.clipTime(forOpening: opening), presses: presses)
        model.skinned.jointTransforms = poses.map { Transform(scale: $0.scale, rotation: $0.rotation, translation: $0.translation) }
        wrapper.orientation = orientation
        dropper.position = SIMD3(0, -FoldableScene.drop(forOpening: opening), 0)
        camera.camera.fieldOfViewInDegrees = Float(2 * atan(side / 2 / max(view.focalLength, 1)) * 180 / .pi)

        let pixels = min(max(Int((side * pixelsPerPoint).rounded(.up)), 16), Self.maximumPixels)
        guard let target = nextTarget(pixels: pixels) else { completion(nil); return }
        let surface = Unchecked(target.surface)
        do {
            let output = try RealityRenderer.CameraOutput(.singleProjection(colorTexture: target.texture))
            try renderer.updateAndRender(deltaTime: 0, cameraOutput: output, onComplete: { _ in
                Task { @MainActor in completion(surface.value) }
            })
        } catch {
            completion(nil)
        }
    }

    /// The largest render, in pixels a side.
    static let maximumPixels = 4096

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
            .pixelFormat: UInt32(0x4247_5241), // 'BGRA'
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

    // MARK: Look

    /// How much the image-based light is dimmed, as a power of two. Fitted, not taken from Device
    /// Hub: with RealityKit's defaults the lit shell comes out about 1.35 times too bright in
    /// linear light next to Device Hub's picture of the same pose (its outer rim about 15 levels
    /// of 255 too light), and 2^-0.4 brings the rim and the hinge barrel to within a few levels,
    /// flat and at 130°. Tone mapping, in-place tone mapping, extended dynamic range, opaque
    /// blending and the output colour space were each ruled out as the cause.
    static let lightExponent: Float = -0.4

    /// Device Hub's shell: the model's own materials replaced from a fixed table of neutral greys
    /// (Device Hub's material override), by material name. Lit entries become physically based
    /// materials, transparent only when the table makes them so; unlit entries draw black, which
    /// is how they come out on Device Hub's screen whatever grey the table gives them.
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

    struct ShellEntry {
        var grey: CGFloat
        /// Roughness, metallic, specular and opacity of a lit material; nil for unlit.
        var lit: (roughness: Float, metallic: Float, specular: Float, opacity: Float)?
    }

    /// Device Hub's table, as it gives it. The unlit greys are kept for the record; they draw black.
    static let shellTable: [String: ShellEntry] = [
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

    /// RealityKit's built-in default image-based light, which Device Hub lights the model with.
    /// `EnvironmentResource.defaultObject()` is not public API, so it is looked up by its symbol
    /// and the model is drawn without it when it is missing.
    private static func defaultLight() -> EnvironmentResource? {
        typealias DefaultObject = @convention(thin) () -> EnvironmentResource
        guard let handle = dlopen(nil, RTLD_NOW), let symbol = dlsym(handle, "$s10RealityKit19EnvironmentResourceC13defaultObjectACyFZ") else { return nil }
        return unsafeBitCast(symbol, to: DefaultObject.self)()
    }
}

/// Carries a value the compiler cannot prove sendable across a hop that is safe by construction.
private struct Unchecked<Value>: @unchecked Sendable {
    let value: Value
    init(_ value: Value) { self.value = value }
}
