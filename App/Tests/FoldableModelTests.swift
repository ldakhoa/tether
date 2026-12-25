import AppKit
import CoreGraphics
import Foundation
import Metal
import QuartzCore
import RealityKit
import simd
import Testing
import TetherCore
import TetherCoreTesting
import TetherPresentation
@testable import Tether

private let innerScreen = CGSize(width: 669, height: 951)
private let innerShape = DeviceShape.make(.foldableInner, screenSize: innerScreen)
private let coverScreen = CGSize(width: 466, height: 678)
private let coverShape = DeviceShape.make(.foldableCover, screenSize: coverScreen)

/// A made-up foldable: two halves turning about the hinge (Z through the origin), the inner
/// screen across both, facing +Y when flat, the same proportions as the real inner display. Its
/// fold clip runs from flat to closed in six frames, 15° a half per frame.
private func syntheticRig() -> FoldableRig {
    // The inner panel: u across the hinge (+X), v towards −Z, as in Xcode's model.
    let length: Float = 0.12
    let width = length * Float(innerScreen.width / innerScreen.height)
    let origin = SIMD3<Float>(-length / 2, 0, width / 2)
    let uAxis = SIMD3<Float>(length, 0, 0), vAxis = SIMD3<Float>(0, 0, -width)
    let columns = 13, rows = 5
    var positions: [SIMD3<Float>] = [], uvs: [SIMD2<Float>] = [], indices: [Int32] = [], weights: [Float] = []
    for row in 0..<rows {
        for column in 0..<columns {
            let uv = SIMD2(Float(column) / Float(columns - 1), Float(row) / Float(rows - 1))
            let position = origin + uv.x * uAxis + uv.y * vAxis
            positions.append(position)
            uvs.append(uv)
            // Joint 1 moves the right half, joint 2 the left; the hinge line stays put either way.
            indices.append(position.x >= 0 ? 1 : 2)
            weights.append(1)
        }
    }
    var triangles: [SIMD3<UInt32>] = []
    for row in 0..<(rows - 1) {
        for column in 0..<(columns - 1) {
            let i = UInt32(row * columns + column), below = i + UInt32(columns)
            triangles += [SIMD3(i, i + 1, below + 1), SIMD3(i, below + 1, below)]
        }
    }
    let inner = FoldableRig.Panel(
        positions: positions, uvs: uvs, triangles: triangles, jointIndices: indices, jointWeights: weights,
        influencesPerVertex: 1, uvOrigin: origin, uAxis: uAxis, vAxis: vAxis)
    let still = FoldableRig.JointPose(scale: SIMD3(repeating: 1), rotation: simd_quatf(ix: 0, iy: 0, iz: 0, r: 1), translation: .zero)
    let frames: [[FoldableRig.JointPose]] = (0...6).map { frame in
        let half = Float(frame) * 15 * .pi / 180
        var right = still, left = still
        // Folding lifts each half's outer end towards +Y, screens facing.
        right.rotation = simd_quatf(angle: half, axis: SIMD3(0, 0, 1))
        left.rotation = simd_quatf(angle: -half, axis: SIMD3(0, 0, 1))
        return [still, right, left]
    }
    return FoldableRig(
        jointParents: [-1, 0, 0],
        inverseBindPoses: Array(repeating: matrix_identity_float4x4, count: 3),
        clipFrames: frames,
        frameInterval: 1.0 / 24,
        frameOpenings: (0...6).map { 180 - 30 * Double($0) },
        meshToRoot: matrix_identity_float4x4,
        inner: inner,
        cover: inner
    )
}

private func close(_ a: CGPoint, _ b: CGPoint, _ tolerance: CGFloat) -> Bool {
    abs(a.x - b.x) <= tolerance && abs(a.y - b.y) <= tolerance
}

/// The motion of the foldable drawn with Xcode's model: Device Hub's springs.
struct FoldableSpringTests {
    /// Steps `spring` at `rate` frames a second for `seconds`.
    private func run(_ spring: inout FoldableSpring, for seconds: Double, rate: Double = 120) {
        for _ in 0..<Int((seconds * rate).rounded()) { spring.step(1 / rate) }
    }

    @Test func theHingeEasesLikeACriticallyDampedSpring() {
        var hinge = FoldableSpring.hinge(130)
        hinge.target = 180
        run(&hinge, for: 0.25)
        // Critically damped with ω = 2 / 0.25 s: (1 + ωt)·e^(−ωt) of the way left at t = 0.25 s.
        let left = 50 * 3 * exp(-2.0)
        #expect(abs(hinge.value - (180 - left)) < 0.5, "\(hinge.value)")
        var previous = hinge.value
        for _ in 0..<240 {
            hinge.step(1.0 / 120)
            #expect(hinge.value >= previous && hinge.value <= 180, "never turns back or overshoots")
            previous = hinge.value
        }
        #expect(hinge.isSettled)
        #expect(hinge.value == 180)
    }

    @Test func theMotionDoesNotDependOnTheFrameRate() {
        var at60 = FoldableSpring.hinge(0), at120 = FoldableSpring.hinge(0)
        at60.target = 130
        at120.target = 130
        for frame in 1...30 {
            at60.step(1.0 / 60)
            at120.step(1.0 / 120)
            at120.step(1.0 / 120)
            #expect(abs(at60.value - at120.value) < 0.3, "frame \(frame)")
        }
    }

    @Test func theZoomAndTheTurnAreQuicker() {
        var zoom = FoldableSpring.zoom(0)
        zoom.target = 1
        var hinge = FoldableSpring.hinge(0)
        hinge.target = 1
        run(&zoom, for: 0.2)
        run(&hinge, for: 0.2)
        #expect(zoom.value > hinge.value)
        #expect(FoldableOrientationSpring.smoothTime < zoom.smoothTime && zoom.smoothTime < hinge.smoothTime)
    }

    @Test func theTurnTakesTheShortWayAndStaysARotation() {
        let start = simd_quatf(angle: 0, axis: SIMD3(0, 0, 1))
        // The same turn written on the far hemisphere.
        let target = simd_quatf(vector: -simd_quatf(angle: .pi / 2, axis: SIMD3(0, 0, 1)).vector)
        var spring = FoldableOrientationSpring(start)
        spring.target = target
        var largest: Float = 0
        for _ in 0..<240 {
            spring.step(1.0 / 120)
            #expect(abs(simd_length(spring.value.vector) - 1) < 1e-4)
            let angle = 2 * acos(min(1, abs(simd_dot(spring.value.vector, start.vector))))
            largest = max(largest, angle)
        }
        #expect(spring.isSettled)
        #expect(largest <= .pi / 2 + 1e-3, "turned \(largest) radians")
    }
}

/// Where the model is posed and placed, worked out on a made-up rig.
struct FoldablePlacementTests {
    @Test func anAngleMapsToTheClipTimeThatDrawsIt() {
        let rig = syntheticRig()
        let frame = 1.0 / 24
        #expect(rig.clipTime(forOpening: 180) == 0)
        #expect(abs(rig.clipTime(forOpening: 165) - 0.5 * frame) < 1e-9)
        #expect(abs(rig.clipTime(forOpening: 90) - 3 * frame) < 1e-9)
        #expect(abs(rig.clipTime(forOpening: 0) - 6 * frame) < 1e-9)
        // Out of range, the ends.
        #expect(rig.clipTime(forOpening: 200) == 0)
        #expect(abs(rig.clipTime(forOpening: -5) - 6 * frame) < 1e-9)
        // Between frames the clip's poses are tweened: halfway from 150° to 120° each half is
        // turned 22.5°.
        let poses = rig.localPoses(atClipTime: rig.clipTime(forOpening: 135))
        #expect(abs(poses[1].rotation.angle - 22.5 * .pi / 180) < 1e-4)
    }

    @Test func theDeviceDropsAwayAsItFolds() {
        #expect(FoldableScene.drop(forOpening: 180) == 0)
        #expect(abs(FoldableScene.drop(forOpening: 0) - FoldableScene.foldDrop) < 1e-7)
        #expect(abs(FoldableScene.drop(forOpening: 90) - FoldableScene.foldDrop / 2) < 1e-7)
    }

    @Test func coverAndInnerDifferByATurnAboutTheHinge() {
        // A closed device opening swings about its hinge (the root's Z axis), as in Device Hub.
        for turns in 0..<4 {
            let cover = FoldableScene.orientation(for: .cover, quarterTurns: turns)
            let inner = FoldableScene.orientation(for: .inner, quarterTurns: turns + 1)
            let between = inner.inverse * cover
            let hinge = simd_quatf(angle: -.pi / 2, axis: SIMD3(0, 0, 1))
            #expect(abs(abs(simd_dot(between.vector, hinge.vector)) - 1) < 1e-5, "turns \(turns)")
        }
        // The inner screen (root +Y) faces the camera (+Z), its hinge upright in Tether's
        // landscape right.
        let inner = FoldableScene.orientation(for: .inner, quarterTurns: DeviceOrientation.landscapeRight.quarterTurnsToUpright)
        #expect(simd_distance(inner.act(SIMD3(0, 1, 0)), SIMD3(0, 0, 1)) < 1e-5)
        #expect(simd_distance(inner.act(SIMD3(0, 0, 1)), SIMD3(0, -1, 0)) < 1e-5)
    }

    @Test func aPointOnTheCameraAxisIsSeenAtThePrincipalPoint() {
        let camera = FoldableCamera(principalPoint: CGPoint(x: 300, y: 200), focalLength: 1000)
        #expect(close(camera.project(.zero).point, CGPoint(x: 300, y: 200), 1e-9))
        let seen = camera.project(SIMD3(0.01, 0.02, 0))
        let depth = CGFloat(FoldableScene.cameraDistance)
        #expect(close(seen.point, CGPoint(x: 300 + 10 / depth, y: 200 - 20 / depth), 1e-3))
    }

    /// The model's flat screen lands exactly where the 2D drawing puts the screen, the same way
    /// round: Tether's layout and zoom with Device Hub's perspective.
    @Test func theFlatScreenIsWhereThe2DDrawingPutsIt() {
        let rig = syntheticRig()
        for orientation in [DeviceOrientation.landscapeRight, .portrait, .landscapeLeft] {
            let plain = MirrorGeometry(displaySize: innerScreen, shape: innerShape, orientation: orientation,
                                       bounds: CGRect(x: 0, y: 0, width: 1000, height: 800))
            let projection = project(rig, plain, opening: 180)
            var geometry = plain
            geometry.projection = projection
            for point in [CGPoint.zero, CGPoint(x: 669, y: 0), CGPoint(x: 0, y: 951), CGPoint(x: 669, y: 951), CGPoint(x: 200, y: 700)] {
                let expected = plain.viewPoint(forDisplayPoint: point)
                let seen = geometry.viewPoint(forDisplayPoint: point)
                #expect(close(seen, expected, 0.5), "\(orientation) \(point): \(seen) vs \(expected)")
            }
        }
    }

    /// Input maps back through the pose on screen: a display point and the view point it is
    /// seen at take each other there and back, flat and half folded.
    @Test func inputRoundTripsThroughTheFoldedScreen() throws {
        let rig = syntheticRig()
        let plain = MirrorGeometry(displaySize: innerScreen, shape: innerShape, orientation: .landscapeRight,
                                   bounds: CGRect(x: 0, y: 0, width: 1000, height: 800))
        for opening in [180.0, 150, 130, 100] {
            var geometry = plain
            geometry.projection = project(rig, plain, opening: opening)
            for x in stride(from: 10.0, through: 660, by: 65) {
                for y in stride(from: 10.0, through: 940, by: 47) {
                    let point = CGPoint(x: x, y: y)
                    let view = geometry.viewPoint(forDisplayPoint: point)
                    let back = try #require(geometry.displayPoint(for: view), "\(opening)° \(point)")
                    #expect(close(back, point, 0.01), "\(opening)° \(point): \(back)")
                }
            }
            // Off the screen stays off it.
            #expect(geometry.displayPoint(for: CGPoint(x: 2, y: 2)) == nil)
        }
        // Folded, the far half is foreshortened: the screen is seen narrower than drawn flat.
        var folded = plain
        folded.projection = project(rig, plain, opening: 100)
        let left = folded.viewPoint(forDisplayPoint: CGPoint(x: 300, y: 951))
        let right = folded.viewPoint(forDisplayPoint: CGPoint(x: 300, y: 0))
        #expect(right.x - left.x < plain.screenViewRect.width - 50)
    }

    private func project(_ rig: FoldableRig, _ geometry: MirrorGeometry, opening: Double) -> FoldableProjection {
        let display = FoldableDisplay.inner
        let binding = FoldableGridBinding(rig: rig, display: display, displaySize: geometry.displaySize,
                                          screenInCanvas: geometry.screenInCanvas, canvasSize: geometry.canvasSize)
        let screen = geometry.screenViewRect
        let camera = FoldableCamera.framing(
            rig: rig, display: display, quarterTurns: geometry.orientation.quarterTurnsToUpright,
            pointsPerMetre: geometry.scale * display.pointsPerMetre(displaySize: geometry.displaySize, rig: rig),
            screenCenter: CGPoint(x: screen.midX, y: screen.midY))
        let orientation = FoldableScene.orientation(for: display, quarterTurns: geometry.orientation.quarterTurnsToUpright)
        return binding.project(rig: rig, opening: opening, orientation: orientation, camera: camera)
    }
}

/// Xcode's own model, read from the Xcode on this Mac. Skipped where there is none: the model is
/// never copied into the repository.
@MainActor
struct FoldableXcodeModelTests {
    nonisolated static let modelURL: URL? = {
        let process = Process()
        process.executableURL = URL(filePath: "/usr/bin/xcode-select")
        process.arguments = ["-p"]
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = FileHandle.nullDevice
        guard (try? process.run()) != nil else { return nil }
        process.waitUntilExit()
        let output = String(decoding: pipe.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard process.terminationStatus == 0, !output.isEmpty else { return nil }
        let url = FoldableModelLocator.modelURL(developerDirectory: URL(filePath: output, directoryHint: .isDirectory))
        return FileManager.default.fileExists(atPath: url.path) ? url : nil
    }()

    @Test(.enabled(if: modelURL != nil, "Needs Xcode's model of the foldable iPhone"))
    func theModelIsFoundAndUnderstood() async throws {
        let model = try await FoldableModel.load(contentsOf: #require(Self.modelURL))
        let rig = model.rig
        #expect(rig.frameOpenings.first == 180)
        #expect((rig.frameOpenings.last ?? 180) < 1)
        #expect(zip(rig.frameOpenings, rig.frameOpenings.dropFirst()).allSatisfy { $0 >= $1 })
        // Device Hub's half-open pose sits 1.388 s into the clip.
        #expect(abs(rig.clipTime(forOpening: 130) - 1.388) < 0.01)
        #expect(!rig.inner.triangles.isEmpty && !rig.cover.triangles.isEmpty)
    }

    /// Drawn with the model, the flat inner screen sits where the 2D drawing puts it, and a fold
    /// eases in with Device Hub's hinge spring.
    @Test(.enabled(if: modelURL != nil, "Needs Xcode's model of the foldable iPhone"))
    func theModelIsDrawnWhereThe2DDrawingIs() async throws {
        // Without Core Animation's mesh transform the mirror keeps its 2D drawing.
        guard MeshTransform.isAvailable else { return }
        let model = try await FoldableModel.load(contentsOf: #require(Self.modelURL))
        let layers = try FoldableModelLayers(model: model, view: nil)
        let size = CGSize(width: 1000, height: 800)
        let geometry = MirrorGeometry(displaySize: innerScreen, shape: innerShape, orientation: .landscapeRight,
                                      bounds: CGRect(origin: .zero, size: size))
        let screen = geometry.screenViewRect
        let layout = FoldableModelLayers.Layout(
            display: .inner, quarterTurns: 1, displaySize: innerScreen, screenInCanvas: geometry.screenInCanvas,
            canvasSize: geometry.canvasSize, scale: geometry.scale, screenCenter: CGPoint(x: screen.midX, y: screen.midY),
            viewSize: size, pixelsPerPoint: 1)
        layers.update(layout, hingeAngle: nil, animated: false)
        try await waitUntilDrawn(layers)
        var drawn = geometry
        let projection: FoldableProjection = try #require(layers.projection)
        drawn.projection = projection
        for point in [CGPoint.zero, CGPoint(x: 669, y: 951), CGPoint(x: 400, y: 100)] {
            #expect(close(drawn.viewPoint(forDisplayPoint: point), geometry.viewPoint(forDisplayPoint: point), 1))
        }

        layers.update(layout, hingeAngle: 130, animated: true)
        #expect(layers.isMoving)
        layers.advance(by: 0.25)
        // One 50 ms step at most, as Device Hub clamps it.
        var expected = FoldableSpring.hinge(180)
        expected.target = 130
        expected.step(0.05)
        #expect(abs(layers.drawnHingeAngle - expected.value) < 1e-9)
        for _ in 0..<120 { layers.advance(by: 1.0 / 60) }
        #expect(!layers.isMoving)
        #expect(layers.drawnHingeAngle == 130)
        try await waitUntilDrawn(layers)
        layers.stop()
    }

    private static let snapshotFolder = ProcessInfo.processInfo.environment["TETHER_SNAPSHOT_DIR"].map {
        URL(filePath: $0, directoryHint: .isDirectory)
    }

    /// The mirror draws an open foldable with the model when it has one, and maps touches through
    /// the pose it shows.
    @Test(.enabled(if: modelURL != nil, "Needs Xcode's model of the foldable iPhone"))
    func theMirrorDrawsTheFoldableWithTheModel() async throws {
        guard MeshTransform.isAvailable else { return }
        let model = try await FoldableModel.load(contentsOf: #require(Self.modelURL))
        let device = DeviceDescriptor(
            id: "DUO", name: "TetherTest-Duo", kind: .simulator, platform: .iOS, osVersion: "27.1",
            modelName: "iPhone Duo", modelIdentifier: "iPhone19,4", state: .booted, backendID: "test")
        let size = CGSize(width: 1000, height: 760)
        for angle in [180.0, 130] {
            let view = MirrorNSView(frame: CGRect(origin: .zero, size: size))
            view.foldableModelSource = { model.copy() }
            view.configure(MirrorNSView.Configuration(device: device, orientation: .landscapeRight, hingeAngle: angle))
            view.show(FakeDisplay(pixelSize: CGSize(width: innerScreen.width * 3, height: innerScreen.height * 3), scale: 3))
            // The first frame reaches the view on a main-actor task, the model's a moment later.
            for _ in 0..<Self.longestWait where !view.isDrawingModel {
                view.layout()
                try await Task.sleep(for: .milliseconds(10))
            }
            #expect(view.isDrawingModel, "\(angle)°")
            let flat = MirrorGeometry(displaySize: innerScreen, shape: innerShape, orientation: .landscapeRight,
                                      bounds: CGRect(origin: .zero, size: size))
            let layer = try #require(view.layer)
            let image = try #require(Self.render(layer, size: size))
            // The screen's middle shows the picture (the hinge's crease aside), the corner of the
            // view the backdrop.
            let middle = CGPoint(x: flat.screenViewRect.midX + 60, y: flat.screenViewRect.midY)
            #expect((Self.gray(image, at: middle) ?? 0) > 30, "\(angle)°")
            #expect((Self.gray(image, at: CGPoint(x: 4, y: 4)) ?? 255) < 15, "\(angle)°")
            view.stop()
            guard let folder = Self.snapshotFolder,
                  let data = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])
            else { continue }
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try data.write(to: folder.appending(path: "duo-model-\(Int(angle)).png"))
        }
    }

    private static func gray(_ image: CGImage, at point: CGPoint) -> Int? {
        var pixel = [UInt8](repeating: 0, count: 4)
        let drawn = pixel.withUnsafeMutableBytes { raw -> Bool in
            guard let context = CGContext(data: raw.baseAddress, width: 1, height: 1, bitsPerComponent: 8, bytesPerRow: 4,
                                          space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                          bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
            else { return false }
            context.draw(image, in: CGRect(x: -point.x, y: point.y + 1 - CGFloat(image.height),
                                           width: CGFloat(image.width), height: CGFloat(image.height)))
            return true
        }
        return drawn ? (Int(pixel[0]) + Int(pixel[1]) + Int(pixel[2])) / 3 : nil
    }

    /// Draws `layer` with `CARenderer` into a Metal texture.
    private static func render(_ layer: CALayer, size: CGSize) -> CGImage? {
        guard let device = MTLCreateSystemDefaultDevice(), let queue = device.makeCommandQueue() else { return nil }
        let width = Int(size.width), height = Int(size.height)
        let descriptor = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .bgra8Unorm, width: width, height: height, mipmapped: false)
        descriptor.usage = [.renderTarget, .shaderRead]
        descriptor.storageMode = device.hasUnifiedMemory ? .shared : .managed
        guard let texture = device.makeTexture(descriptor: descriptor), let clear = queue.makeCommandBuffer() else { return nil }
        // CARenderer draws over what the texture holds.
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].clearColor = MTLClearColor(red: 0, green: 0, blue: 0, alpha: 1)
        pass.colorAttachments[0].storeAction = .store
        clear.makeRenderCommandEncoder(descriptor: pass)?.endEncoding()
        clear.commit()
        let space = CGColorSpace(name: CGColorSpace.sRGB)!
        let renderer = CARenderer(mtlTexture: texture, options: [kCARendererMetalCommandQueue: queue, kCARendererColorSpace: space])
        renderer.layer = layer
        renderer.bounds = CGRect(origin: .zero, size: size)
        CATransaction.flush()
        renderer.beginFrame(atTime: CACurrentMediaTime(), timeStamp: nil)
        renderer.addUpdate(renderer.bounds)
        renderer.render()
        renderer.endFrame()
        guard let buffer = queue.makeCommandBuffer() else { return nil }
        if texture.storageMode == .managed, let blit = buffer.makeBlitCommandEncoder() {
            blit.synchronize(resource: texture)
            blit.endEncoding()
        }
        buffer.commit()
        buffer.waitUntilCompleted()
        var bytes = [UInt8](repeating: 0, count: width * height * 4)
        texture.getBytes(&bytes, bytesPerRow: width * 4, from: MTLRegionMake2D(0, 0, width, height), mipmapLevel: 0)
        guard let provider = CGDataProvider(data: Data(bytes) as CFData) else { return nil }
        return CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: width * 4, space: space,
                       bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue),
                       provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
    }

    /// The model carries a light and a dark colour variant, and the renderer follows the
    /// appearance asked for. Device Hub's grey table replaces the shell's own colours in both, and
    /// its unlit entries draw black.
    @Test(.enabled(if: modelURL != nil, "Needs Xcode's model of the foldable iPhone"))
    func bothColourVariantsLoadAndTheShellTableAppliesToEach() async throws {
        let model = try await FoldableModel.load(contentsOf: #require(Self.modelURL))
        let dark = model.materials(for: .dark), light = model.materials(for: .light)
        #expect(dark.count == light.count && !dark.isEmpty)
        #expect(zip(dark, light).allSatisfy { $0.name == $1.name })
        // The frame: near black in the dark finish, pale in the light one.
        func tint(_ materials: [any Material], _ name: String) -> CGFloat? {
            (materials.first { $0.name == name } as? PhysicallyBasedMaterial)?.baseColor.tint.redComponent
        }
        let frame = "koAgRGAzVMlaxZO"
        #expect((tint(dark, frame) ?? 1) < 0.2)
        #expect((tint(light, frame) ?? 0) > 0.6)

        let renderer = try FoldableRenderer(model: model)
        #expect(renderer.appearance == .dark)
        for appearance in [FoldableAppearance.light, .dark] {
            renderer.setAppearance(appearance)
            #expect(renderer.appearance == appearance)
            // The renderer's materials are new ones, without names: match them by slot.
            let drawn = renderer.materials
            #expect(drawn.count == dark.count)
            for (slot, original) in dark.enumerated() {
                guard let name = original.name, let entry = FoldableRenderer.shellTable[name], slot < drawn.count else { continue }
                if entry.lit != nil {
                    let tint = (drawn[slot] as? PhysicallyBasedMaterial)?.baseColor.tint.usingColorSpace(.sRGB)?.redComponent
                    #expect(abs((tint ?? 0) - entry.grey) < 0.01, "\(appearance) \(name)")
                } else {
                    let unlit = try #require(drawn[slot] as? UnlitMaterial, "\(name)")
                    #expect(unlit.color.tint.whiteComponentIfGrey < 0.01, "\(appearance) \(name)")
                }
            }
        }
    }

    /// Clicks find the side button and the volume buttons where the model shows them, flat and
    /// folded.
    @Test(.enabled(if: modelURL != nil, "Needs Xcode's model of the foldable iPhone"))
    func theButtonsAreHitWhereTheModelShowsThem() async throws {
        guard MeshTransform.isAvailable else { return }
        let model = try await FoldableModel.load(contentsOf: #require(Self.modelURL))
        #expect(model.rig.buttons.count >= 3)
        let layers = try FoldableModelLayers(model: model, view: nil)
        let size = CGSize(width: 1000, height: 800)
        let geometry = MirrorGeometry(displaySize: innerScreen, shape: innerShape, orientation: .landscapeRight,
                                      bounds: CGRect(origin: .zero, size: size))
        let screen = geometry.screenViewRect
        let layout = FoldableModelLayers.Layout(
            display: .inner, quarterTurns: 1, displaySize: innerScreen, screenInCanvas: geometry.screenInCanvas,
            canvasSize: geometry.canvasSize, scale: geometry.scale, screenCenter: CGPoint(x: screen.midX, y: screen.midY),
            viewSize: size, pixelsPerPoint: 1, buttons: geometry.buttonPlaces)
        let controls: Set<FrameControl> = [.button(.lock), .button(.volumeUp), .button(.volumeDown)]
        for angle in [180.0, 130, 90] {
            layers.update(layout, hingeAngle: angle, animated: false)
            try await waitUntilDrawn(layers)
            let projection = try #require(layers.projection)
            #expect(Set(projection.buttons.map(\.control)) == controls, "\(angle)°")
            var drawn = geometry
            drawn.projection = projection
            for button in projection.buttons {
                #expect(drawn.control(at: button.centre) == button.control, "\(angle)° \(button.control)")
                if angle == 180 {
                    // Flat, the model's button is near where the 2D drawing has it (the drawing's
                    // volume-down button sits about 16 points further along the edge).
                    let place = try #require(geometry.buttonPlaces.first { $0.control == button.control })
                    let upright = geometry.orientation.uprightRect(for: place.rect, in: geometry.canvasSize)
                    let expected = CGPoint(x: geometry.canvasRect.minX + upright.midX * geometry.scale,
                                           y: geometry.canvasRect.minY + upright.midY * geometry.scale)
                    #expect(close(button.centre, expected, 20), "\(button.control): \(button.centre) vs \(expected)")
                }
            }
            // The middle of the screen is not a button.
            #expect(drawn.control(at: CGPoint(x: screen.midX + 40, y: screen.midY)) == nil)
        }
        layers.stop()
    }

    /// A pressed button goes in on Device Hub's press spring and comes back out when let go;
    /// however short the click, it goes at least `minimumPressDepth` in first.
    @Test(.enabled(if: modelURL != nil, "Needs Xcode's model of the foldable iPhone"))
    func theButtonsGoInWhenPressed() async throws {
        guard MeshTransform.isAvailable else { return }
        let model = try await FoldableModel.load(contentsOf: #require(Self.modelURL))
        #expect(model.rig.buttons.allSatisfy { $0.restPose != nil && $0.pressedPose != nil })
        #expect(model.rig.buttons.contains { $0.restPose != $0.pressedPose })
        let layers = try FoldableModelLayers(model: model, view: nil)
        let size = CGSize(width: 1000, height: 800)
        let geometry = MirrorGeometry(displaySize: innerScreen, shape: innerShape, orientation: .landscapeRight,
                                      bounds: CGRect(origin: .zero, size: size))
        let screen = geometry.screenViewRect
        let layout = FoldableModelLayers.Layout(
            display: .inner, quarterTurns: 1, displaySize: innerScreen, screenInCanvas: geometry.screenInCanvas,
            canvasSize: geometry.canvasSize, scale: geometry.scale, screenCenter: CGPoint(x: screen.midX, y: screen.midY),
            viewSize: size, pixelsPerPoint: 1, buttons: geometry.buttonPlaces)
        layers.update(layout, hingeAngle: 180, animated: false)
        try await waitUntilDrawn(layers)
        let lock = FrameControl.button(.lock)
        let restCentre = try #require(layers.projection?.buttons.first { $0.control == lock }?.centre)

        // Held: all the way in within a few frames, then still.
        layers.setPressed(lock)
        for _ in 0..<30 { layers.advance(by: 1.0 / 60) }
        try await waitUntilDrawn(layers)
        #expect(layers.pressDepth(of: lock) == 1)
        #expect(!layers.isMoving)
        let pressedCentre = try #require(layers.projection?.buttons.first { $0.control == lock }?.centre)
        #expect(hypot(pressedCentre.x - restCentre.x, pressedCentre.y - restCentre.y) > 0.3)

        // Let go: back out.
        layers.setPressed(nil)
        for _ in 0..<60 { layers.advance(by: 1.0 / 60) }
        try await waitUntilDrawn(layers)
        #expect(layers.pressDepth(of: lock) == 0)
        #expect(!layers.isMoving)
        let releasedCentre = try #require(layers.projection?.buttons.first { $0.control == lock }?.centre)
        #expect(close(releasedCentre, restCentre, 0.01))

        // A click let go at once still goes in past the minimum before it comes out.
        layers.setPressed(lock)
        layers.setPressed(nil)
        var deepest = 0.0
        for _ in 0..<60 {
            layers.advance(by: 1.0 / 120)
            deepest = max(deepest, layers.pressDepth(of: lock))
        }
        #expect(deepest >= FoldableModelLayers.minimumPressDepth)
        #expect(layers.pressDepth(of: lock) == 0)
        layers.stop()
    }

    /// Opening from the cover display, the cover's picture stays on its half while that half
    /// still faces the camera, and goes once it has turned away.
    @Test(.enabled(if: modelURL != nil, "Needs Xcode's model of the foldable iPhone"))
    func theCoverPictureTurnsAwayWithItsHalf() async throws {
        guard MeshTransform.isAvailable else { return }
        let model = try await FoldableModel.load(contentsOf: #require(Self.modelURL))
        let layers = try FoldableModelLayers(model: model, view: nil)
        layers.update(Self.layout(.cover, coverScreen, coverShape, .portrait), hingeAngle: nil, animated: false)
        try await waitUntilDrawn(layers)
        #expect(!layers.showsOutgoingPicture)
        layers.outgoingPicture = Self.lastPicture()
        layers.update(Self.layout(.inner, innerScreen, innerShape, .landscapeRight), hingeAngle: 130, animated: true)
        // From the moment the display changes, not from the model's next frame.
        #expect(layers.showsOutgoingPicture)
        layers.advance(by: 1.0 / 60)
        try await waitUntilDrawn(layers)
        #expect(layers.showsOutgoingPicture)
        for _ in 0..<120 { layers.advance(by: 1.0 / 60) }
        try await waitUntilDrawn(layers)
        #expect(!layers.isMoving)
        #expect(!layers.showsOutgoingPicture)
        layers.stop()
    }

    /// Closing onto the cover display, the inner display's last picture stays on its panel from
    /// the moment the display changes, as in Device Hub, rather than going dark while the device
    /// turns; and it goes as soon as the cover, on the back of the half folding over, faces the
    /// camera: from then the cover's panel shows the cover's own picture, never the inner one
    /// folded beneath it.
    @Test(.enabled(if: modelURL != nil, "Needs Xcode's model of the foldable iPhone"))
    func theInnerPictureStaysOnItsPanelWhileTheDeviceCloses() async throws {
        guard MeshTransform.isAvailable else { return }
        let model = try await FoldableModel.load(contentsOf: #require(Self.modelURL))
        let layers = try FoldableModelLayers(model: model, view: nil)
        layers.update(Self.layout(.inner, innerScreen, innerShape, .landscapeRight), hingeAngle: 180, animated: false)
        try await waitUntilDrawn(layers)
        layers.outgoingPicture = Self.lastPicture()
        layers.update(Self.layout(.cover, coverScreen, coverShape, .portrait), hingeAngle: 0, animated: true)
        #expect(layers.showsOutgoingPicture)
        // The cover's area, frame by frame, and whether the inner picture showed with it.
        var frames: [(area: CGFloat, showsInner: Bool, moving: Bool)] = []
        for _ in 0..<120 {
            layers.advance(by: 1.0 / 60)
            try await waitUntilDrawn(layers)
            frames.append((try #require(layers.projection).screenSignedArea, layers.showsOutgoingPicture, layers.isMoving))
        }
        let facing = try #require(frames.last).area
        #expect(!layers.isMoving)
        #expect(layers.outgoingPicture == nil)
        let shown = frames.prefix { $0.showsInner }
        // The inner picture turns with the device for a while, then goes before it settles…
        #expect(shown.count >= 3)
        #expect(frames[shown.count].moving)
        // …and never shows while the cover faces the camera.
        for frame in frames where frame.area * facing > 0 {
            #expect(!frame.showsInner)
        }
        #expect(shown.allSatisfy { $0.area * facing <= 0 })

        // Shown without a fold (a new window, a new device), there is nothing to carry away.
        layers.outgoingPicture = Self.lastPicture()
        layers.update(Self.layout(.inner, innerScreen, innerShape, .landscapeRight), hingeAngle: 180, animated: false)
        #expect(!layers.showsOutgoingPicture)
        layers.stop()
    }

    /// A frame of the model asked for before the display changed is not put on screen once it
    /// is drawn: its screen mesh is the old display's, and with it the panel the outgoing picture
    /// is on would go dark for a frame.
    @Test(.enabled(if: modelURL != nil, "Needs Xcode's model of the foldable iPhone"))
    func aFrameAskedForBeforeTheDisplayChangesIsNotShown() async throws {
        guard MeshTransform.isAvailable else { return }
        let model = try await FoldableModel.load(contentsOf: #require(Self.modelURL))
        let layers = try FoldableModelLayers(model: model, view: nil)
        layers.update(Self.layout(.inner, innerScreen, innerShape, .landscapeRight), hingeAngle: 180, animated: false)
        try await waitUntilDrawn(layers)
        var shown: [Bool] = []
        layers.onFrame = { shown.append(layers.showsOutgoingPicture) }
        // The device starts to close on the inner display, and a frame is on its way…
        layers.update(Self.layout(.inner, innerScreen, innerShape, .landscapeRight), hingeAngle: 0, animated: true)
        layers.advance(by: 1.0 / 60)
        #expect(!layers.isDrawn)
        // …when the cover display takes over.
        layers.outgoingPicture = Self.lastPicture()
        layers.update(Self.layout(.cover, coverScreen, coverShape, .portrait), hingeAngle: 0, animated: true)
        try await waitUntilDrawn(layers)
        #expect(shown == [true])
        layers.stop()
    }

    /// The live picture is clipped to its panel's rounded outline: a white cover picture leaves
    /// the closed device's rounded right-hand corners dark, where the picture's square corners
    /// would otherwise stick out past the body.
    @Test(.enabled(if: modelURL != nil, "Needs Xcode's model of the foldable iPhone"))
    func thePictureStaysInsideThePanelsRoundedCorners() async throws {
        guard MeshTransform.isAvailable else { return }
        let model = try await FoldableModel.load(contentsOf: #require(Self.modelURL))
        let layers = try FoldableModelLayers(model: model, view: nil)
        layers.setAppearance(.dark)
        let size = CGSize(width: 1000, height: 800)
        let geometry = MirrorGeometry(displaySize: coverScreen, shape: coverShape, orientation: .portrait, bounds: CGRect(origin: .zero, size: size))
        layers.update(Self.layout(.cover, coverScreen, coverShape, .portrait, size: size), hingeAngle: nil, animated: false)
        layers.screenLayer.contents = CGImage.solid(gray: 1)
        try await waitUntilDrawn(layers)
        var drawn = geometry
        let projection: FoldableProjection = try #require(layers.projection)
        drawn.projection = projection
        let image = try #require(Self.render(layers.layer, size: size))
        let middle = drawn.viewPoint(forDisplayPoint: CGPoint(x: coverScreen.width / 2, y: coverScreen.height / 2))
        #expect((Self.gray(image, at: middle) ?? 0) > 200)
        let (w, h) = (coverScreen.width, coverScreen.height)
        // The picture's square corners, a little inside them and a little past them, diagonally.
        for (corner, outward) in [(CGPoint(x: w, y: 0), CGVector(dx: 1, dy: -1)), (CGPoint(x: w, y: h), CGVector(dx: 1, dy: 1))] {
            for step in [-1.0, 0, 1.5, 3] {
                let point = drawn.viewPoint(forDisplayPoint: CGPoint(x: corner.x + outward.dx * step, y: corner.y + outward.dy * step))
                let level = try #require(Self.gray(image, at: point))
                #expect(level < 120, "corner \(corner), \(step) pt out: \(level)")
            }
        }
        if let folder = Self.snapshotFolder, let data = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:]) {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try data.write(to: folder.appending(path: "duo-cover-white.png"))
        }
        layers.stop()
    }

    /// Asked to open, the closed device keeps showing its cover's picture until the model draws
    /// the device opening: no frame shows the cover dark in between. With Reduce Motion on, the
    /// device is drawn open at once, so the test turns that off whatever this Mac is set to.
    @Test(.enabled(if: modelURL != nil, "Needs Xcode's model of the foldable iPhone"))
    func theCoverPictureStaysWhileTheDeviceStartsToOpen() async throws {
        guard MeshTransform.isAvailable else { return }
        let model = try await FoldableModel.load(contentsOf: #require(Self.modelURL))
        let device = DeviceDescriptor(
            id: "DUO", name: "TetherTest-Duo", kind: .simulator, platform: .iOS, osVersion: "27.1",
            modelName: "iPhone Duo", modelIdentifier: "iPhone19,4", state: .booted, backendID: "test")
        let size = CGSize(width: 1000, height: 760)
        let window = NSWindow(contentRect: CGRect(origin: .zero, size: size), styleMask: [.borderless], backing: .buffered, defer: true)
        let view = MirrorNSView(frame: CGRect(origin: .zero, size: size))
        window.contentView = view
        view.reducesMotion = { false }
        view.foldableModelSource = { model.copy() }
        view.configure(MirrorNSView.Configuration(device: device, orientation: .portrait, hingeAngle: 0))
        view.show(FakeDisplay(pixelSize: CGSize(width: coverScreen.width * 3, height: coverScreen.height * 3), scale: 3))
        for _ in 0..<Self.longestWait where !view.isDrawingModel {
            view.layout()
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(view.isDrawingModel)
        let layer = try #require(view.layer)
        let probe = CGPoint(x: size.width / 2, y: size.height / 2)
        #expect((Self.gray(try #require(Self.render(layer, size: size)), at: probe) ?? 0) > 30)

        // Below the angle the session changes screens at, the device stays closed.
        view.configure(MirrorNSView.Configuration(device: device, orientation: .portrait, hingeAngle: 30, isFolding: true))
        #expect(!view.isPreviewingOpening)
        view.configure(MirrorNSView.Configuration(device: device, orientation: .portrait, hingeAngle: 130, isFolding: true))
        #expect(view.isPreviewingOpening)
        view.layout()
        // Before the model has drawn its next frame, the cover's picture is still where it was.
        #expect((Self.gray(try #require(Self.render(layer, size: size)), at: probe) ?? 0) > 30)
        view.stop()
    }

    /// What a display showed last, as the mirror hands it to the model when the device turns from it.
    private static func lastPicture() -> PictureLayer {
        FramePresenter(showing: FakeDisplay(pixelSize: CGSize(width: 64, height: 64), scale: 1).latestFrame).makeLayer()
    }

    /// The mirror's layout of `display` in a view of `size`, as `MirrorNSView` hands it over.
    private static func layout(_ display: FoldableDisplay, _ screenSize: CGSize, _ shape: DeviceShape, _ orientation: DeviceOrientation,
                               size: CGSize = CGSize(width: 1000, height: 800)) -> FoldableModelLayers.Layout {
        let geometry = MirrorGeometry(displaySize: screenSize, shape: shape, orientation: orientation, bounds: CGRect(origin: .zero, size: size))
        let screen = geometry.screenViewRect
        return FoldableModelLayers.Layout(
            display: display, quarterTurns: orientation.quarterTurnsToUpright, displaySize: screenSize,
            screenInCanvas: geometry.screenInCanvas, canvasSize: geometry.canvasSize, scale: geometry.scale,
            screenCenter: CGPoint(x: screen.midX, y: screen.midY), viewSize: size, pixelsPerPoint: 1)
    }

    /// How many times 10 ms a test waits for the model at most. The first drawing of all takes a virtual Mac
    /// more than two seconds.
    private static let longestWait = 3000

    private func waitUntilDrawn(_ layers: FoldableModelLayers) async throws {
        for _ in 0..<Self.longestWait where !layers.isDrawn {
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(layers.isDrawn)
    }
}

/// The outline a click on one of the model's buttons is tested against.
struct FoldableButtonOutlineTests {
    @Test func theOutlineIsTheHullAndCatchesNearbyClicks() {
        let points = [CGPoint(x: 0, y: 0), CGPoint(x: 10, y: 0), CGPoint(x: 10, y: 4), CGPoint(x: 0, y: 4), CGPoint(x: 5, y: 2)]
        let hull = FoldableButtonOutline.hull(points)
        #expect(hull.count == 4)
        let outline = FoldableButtonOutline(control: .button(.lock), outline: hull, centre: CGPoint(x: 5, y: 2), depth: 1)
        #expect(outline.contains(CGPoint(x: 5, y: 2), slop: 0))
        #expect(outline.contains(CGPoint(x: 12, y: 2), slop: 3))
        #expect(!outline.contains(CGPoint(x: 15, y: 2), slop: 3))
        #expect(!outline.contains(CGPoint(x: 5, y: 9), slop: 3))
    }
}

private extension CGImage {
    static func solid(gray: CGFloat) -> CGImage? {
        guard let context = CGContext(data: nil, width: 8, height: 8, bitsPerComponent: 8, bytesPerRow: 32,
                                      space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return nil }
        context.setFillColor(CGColor(gray: gray, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: 8, height: 8))
        return context.makeImage()
    }
}

private extension NSColor {
    /// The colour's brightness when it is a grey (or black).
    var whiteComponentIfGrey: CGFloat {
        let rgb = usingColorSpace(.sRGB) ?? self
        return max(rgb.redComponent, rgb.greenComponent, rgb.blueComponent)
    }
}
