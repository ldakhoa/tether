import AppKit
import CoreGraphics
import Metal
import QuartzCore
import Testing
import TetherCore
import TetherPresentation
@testable import Tether

struct DeviceFidelityTests {
    static func makeDevice(
        _ name: String, _ identifier: String?, platform: DevicePlatform = .iOS, kind: DeviceKind = .simulator
    ) -> DeviceDescriptor {
        DeviceDescriptor(
            id: DeviceID(identifier ?? name), name: name, kind: kind, platform: platform, osVersion: "26.3",
            modelName: name, modelIdentifier: identifier, state: .booted, backendID: "test"
        )
    }

    // MARK: - Device catalog plausibility & per-model accuracy

    @Test func everyCatalogEntryHasPlausibleGeometryAndButtons() {
        #expect(DeviceCatalogData.entries.count >= 60)
        var seenIDs = Set<String>()
        for entry in DeviceCatalogData.entries {
            #expect(entry.pixelWidth > 0 && entry.pixelHeight > 0, "\(entry.marketingName)")
            #expect(entry.scale == 2 || entry.scale == 3, "\(entry.marketingName)")
            #expect(entry.ppi >= 200 && entry.ppi <= 550, "\(entry.marketingName)")
            #expect(entry.insetLeft > 0 && entry.insetRight > 0 && entry.insetTop > 0 && entry.insetBottom > 0)
            #expect(abs(entry.insetLeft - entry.insetRight) < 0.01, "\(entry.marketingName) horizontal symmetry")
            #expect(abs(entry.insetTop - entry.insetBottom) < 0.01, "\(entry.marketingName) vertical symmetry")
            #expect(entry.bodyCornerRadius >= entry.screenCornerRadius, "\(entry.marketingName)")
            if entry.screenCornerRadius > 0 {
                // Parallel concentric curves: outer radius = screen radius + bezel.
                let expected = entry.screenCornerRadius + min(entry.insetLeft, entry.insetTop)
                #expect(abs(entry.bodyCornerRadius - expected) <= 0.2, "\(entry.marketingName)")
            }
            #expect(entry.bandWidth > 0 && entry.bandWidth < min(entry.insetLeft, entry.insetTop))
            #expect(entry.defaultMetalRGB <= 0xFFFFFF)
            for (_, rgb) in entry.enclosureColors {
                #expect(rgb <= 0xFFFFFF)
            }
            for id in entry.identifiers {
                #expect(seenIDs.insert(id).inserted, "duplicate identifier \(id)")
            }

            let shape = DeviceShape.fromCatalog(entry, screenSize: entry.pointSize)
            let layout = MirrorGeometry.canvasLayout(displaySize: entry.pointSize, shape: shape)
            for button in shape.buttons {
                let extent = button.edge == .top ? layout.body.width : layout.body.height
                #expect(button.length > 15, "\(entry.marketingName) button length")
                #expect(button.center - button.length / 2 > 0, "\(entry.marketingName) button start")
                #expect(button.center + button.length / 2 < extent, "\(entry.marketingName) button end")
            }
            switch shape.cutout {
            case .island(let size, let top):
                #expect(size.width > 80 && size.width < entry.pointSize.width * 0.5)
                #expect(size.height > 20 && top > 0 && top + size.height < 80)
            case .notch(let size):
                #expect(size.width > 100 && size.width < entry.pointSize.width * 0.7)
                #expect(size.height > 20 && size.height < 50)
            case .none, .punchHole:
                break
            }
        }
    }

    /// The widths UIKit keeps clear on each model.
    @Test(arguments: [
        ("iPhone 17 Pro", "iPhone18,1", CGSize(width: 402, height: 874), 125),
        ("iPhone 17 Pro Max", "iPhone18,2", CGSize(width: 440, height: 956), 125),
        ("iPhone 18 Pro", "iPhone19,2", CGSize(width: 402, height: 874), 94.7),
        ("iPhone 18 Pro Max", "iPhone19,3", CGSize(width: 440, height: 956), 94.7),
    ])
    func theDynamicIslandHasTheWidthOfItsModel(name: String, identifier: String, screen: CGSize, width: CGFloat) {
        let shape = DeviceShapeCatalog.shape(for: Self.makeDevice(name, identifier), screenSize: screen)
        #expect(shape.cutout == .island(size: CGSize(width: width, height: 36.7), top: 14))
    }

    @Test func distinctModelsGetTheirOwnProportionsAndButtons() {
        let pm17 = DeviceShapeCatalog.shape(
            for: Self.makeDevice("iPhone 17 Pro Max", "iPhone18,2"),
            screenSize: CGSize(width: 440, height: 956)
        )
        let pro15 = DeviceShapeCatalog.shape(
            for: Self.makeDevice("iPhone 15 Pro", "iPhone16,1"),
            screenSize: CGSize(width: 393, height: 852)
        )
        let phone14 = DeviceShapeCatalog.shape(
            for: Self.makeDevice("iPhone 14", "iPhone14,7"),
            screenSize: CGSize(width: 390, height: 844)
        )
        let phone11 = DeviceShapeCatalog.shape(
            for: Self.makeDevice("iPhone 11", "iPhone12,1"),
            screenSize: CGSize(width: 414, height: 896)
        )
        // Distinct screen corner radii per generation
        #expect(pm17.screenCornerRadius == 62)
        #expect(pro15.screenCornerRadius == 55)
        #expect(abs(phone14.screenCornerRadius - 47.3) < 0.1)
        #expect(phone11.screenCornerRadius == 41.5)
        // Published bezels: iPhone 11 LCD bezel is much thicker than iPhone 17 Pro Max
        #expect(phone11.insets.left > 30)
        #expect(pm17.insets.left < 17)
        // Concentric body corner radius
        #expect(abs(pm17.bodyCornerRadius - (pm17.screenCornerRadius + pm17.insets.left)) < 0.2)

        // iPad Pro M4 has 30pt corners; iPad (A16) has 25pt corners; iPad mini has top volume buttons.
        let ipadProM4 = DeviceShapeCatalog.shape(
            for: Self.makeDevice("iPad Pro 13-inch (M4)", "iPad16,5", platform: .iPadOS),
            screenSize: CGSize(width: 1032, height: 1376)
        )
        let ipadA16 = DeviceShapeCatalog.shape(
            for: Self.makeDevice("iPad (A16)", "iPad15,7", platform: .iPadOS),
            screenSize: CGSize(width: 820, height: 1180)
        )
        let ipadMini = DeviceShapeCatalog.shape(
            for: Self.makeDevice("iPad mini (A17 Pro)", "iPad16,1", platform: .iPadOS),
            screenSize: CGSize(width: 744, height: 1133)
        )
        #expect(ipadProM4.screenCornerRadius == 30)
        #expect(ipadA16.screenCornerRadius == 25)
        #expect(ipadA16.insets.left > ipadProM4.insets.left)
        #expect(ipadMini.screenCornerRadius == 21.5)
        #expect(ipadMini.buttons.allSatisfy { $0.edge == .top })
    }

    @Test func modelLookupWorksByNameWithoutIdentifierAndResolvesEnclosureColors() {
        let byName = Self.makeDevice("iPhone XR", nil)
        let shapeXR = DeviceShapeCatalog.shape(for: byName, screenSize: CGSize(width: 414, height: 896))
        #expect(shapeXR.screenCornerRadius == 41.5)
        #expect(shapeXR.insets.left > 30)

        func metal(_ color: String?) -> UInt32? {
            var device = Self.makeDevice("iPhone 17 Pro Max", "iPhone18,2", kind: .physical)
            device.enclosureColor = color
            return DeviceShapeCatalog.shape(for: device, screenSize: CGSize(width: 440, height: 956)).metalRGB
        }
        #expect(metal("8") != metal("9"))
        #expect(metal("9") != metal("2"))
        // A finish the catalogue does not know, and a device that reports none, get the model's own.
        #expect(metal("999") == metal(nil))
        #expect(metal(nil) != nil)
        // Some devices report the colour itself.
        #expect(metal("#336699") == 0x336699)
    }

    // MARK: - Scaling filter

    @Test func scalingFilterMatchesMeasuredPolicy() {
        let display = CGSize(width: 440, height: 956)
        let pixels = CGSize(width: 1320, height: 2868)
        // 1:1 on a Retina display (1.5 view points per device point) and on a 1x display (3).
        #expect(MirrorScalingFilter.choose(scale: 1.5, displaySize: display, framebufferPixels: pixels, backingScale: 2) == .pixelExact)
        #expect(MirrorScalingFilter.choose(scale: 3, displaySize: display, framebufferPixels: pixels, backingScale: 1) == .pixelExact)
        #expect(MirrorScalingFilter.pixelExact.minification == .nearest)
        #expect(MirrorScalingFilter.pixelExact.magnification == .nearest)

        // Fit in a window: well below half size takes the stronger bias.
        let fit = MirrorScalingFilter.choose(scale: 0.88, displaySize: display, framebufferPixels: pixels, backingScale: 2)
        #expect(fit == .minifyingLightly)
        let fit1x = MirrorScalingFilter.choose(scale: 0.88, displaySize: display, framebufferPixels: pixels, backingScale: 1)
        #expect(fit1x == .minifyingStrongly)
        #expect(fit1x.minification == .trilinear && fit1x.minificationBias == -0.5)
        #expect(MirrorScalingFilter.minifyingLightly.minificationBias == -0.25)

        // Larger than 1:1.
        let zoomed = MirrorScalingFilter.choose(scale: 2.25, displaySize: display, framebufferPixels: pixels, backingScale: 2)
        #expect(zoomed == .magnifying)
        #expect(zoomed.magnification == .linear)

        // Within half a pixel of 1:1 still counts as 1:1; a pixel off does not.
        #expect(MirrorScalingFilter.choose(scale: 1.5 + 0.4 / 2868, displaySize: display, framebufferPixels: pixels, backingScale: 2).isPixelExact)
        #expect(!MirrorScalingFilter.choose(scale: 1.5 + 2 / 2868, displaySize: display, framebufferPixels: pixels, backingScale: 2).isPixelExact)
    }

    /// Copying the pixels of such a picture would leave out whole rows of it.
    @MainActor @Test func aPictureThatFitsOnlyOneSideIsResampled() {
        let screen = CGSize(width: 1080 / 2.75, height: 2340 / 2.75)
        let video = CGSize(width: 888, height: 1920)
        let layers = DeviceFrameLayers()
        layers.setBackingScale(2)
        layers.setFramebufferPixelSize(video)
        let shape = DeviceShapeCatalog.shape(for: Self.makeDevice("Pixel", "Pixel"), screenSize: screen)
        func filter(where scale: CGFloat) -> MirrorScalingFilter {
            layers.layout(MirrorGeometry(displaySize: screen, shape: shape, bounds: CGRect(x: 0, y: 0, width: 1400, height: 2000), zoom: .scale(scale)))
            return layers.scalingFilter
        }
        // As wide as the video and four rows taller, and as tall and two columns narrower.
        #expect(filter(where: video.width / 2 / screen.width) == .magnifying)
        #expect(filter(where: video.height / 2 / screen.height) == .minifyingLightly)
    }

    @MainActor @Test func applyingTheFilterSetsOnlyWhatChanged() {
        let layer = CALayer()
        MirrorScalingFilter.minifyingStrongly.apply(to: layer)
        #expect(layer.minificationFilter == .trilinear)
        #expect(layer.minificationFilterBias == -0.5)
        MirrorScalingFilter.pixelExact.apply(to: layer)
        #expect(layer.minificationFilter == .nearest && layer.magnificationFilter == .nearest)
        #expect(layer.minificationFilterBias == 0)

        // The frame's choice follows the layout and reaches any picture layer it is given.
        let shape = DeviceShapeCatalog.shape(for: Self.makeDevice("iPhone 17 Pro Max", "iPhone18,2"), screenSize: CGSize(width: 440, height: 956))
        let layers = DeviceFrameLayers()
        layers.setBackingScale(2)
        layers.layout(MirrorGeometry(displaySize: CGSize(width: 440, height: 956), shape: shape,
                                     bounds: CGRect(x: 0, y: 0, width: 1400, height: 1600), zoom: .scale(1.5)))
        #expect(layers.scalingFilter == .pixelExact)
        let picture = CALayer()
        layers.applyScalingFilter(to: picture)
        #expect(picture.minificationFilter == .nearest)
        layers.layout(MirrorGeometry(displaySize: CGSize(width: 440, height: 956), shape: shape,
                                     bounds: CGRect(x: 0, y: 0, width: 600, height: 900)))
        #expect(!layers.scalingFilter.isPixelExact)
        layers.applyScalingFilter(to: picture)
        #expect(picture.minificationFilter == .trilinear)

        // A picture inside the opening fills it and follows a new framebuffer size by itself.
        let inOpening = Self.addPicture(NSColor.red.cgColor, to: layers)
        layers.setFramebufferPixelSize(CGSize(width: 660, height: 1434))
        layers.screenLayer.layoutIfNeeded()
        #expect(inOpening.frame == layers.screenLayer.bounds)
        #expect(inOpening.minificationFilter == layers.scalingFilter.minification)
        #expect(inOpening.minificationFilterBias == layers.scalingFilter.minificationBias)
        // Nothing else under the picture is resampled differently.
        let others = inOpening.superlayer?.sublayers?.filter { $0 !== inOpening } ?? []
        #expect(!others.isEmpty)
        #expect(others.allSatisfy { $0.minificationFilter == .linear && $0.minificationFilterBias == 0 })
    }

    // MARK: - Backing-pixel snapping across orientations and zoom levels

    @Test(arguments: DeviceOrientation.allCases, [CGFloat(1), CGFloat(2)])
    func snappedLayoutLandsEveryEdgeOnWholeBackingPixels(orientation: DeviceOrientation, backingScale: CGFloat) {
        let device = Self.makeDevice("iPhone 17 Pro Max", "iPhone18,2")
        let screenSize = CGSize(width: 440, height: 956)
        let shape = DeviceShapeCatalog.shape(for: device, screenSize: screenSize)
        let sourcePixels = CGSize(width: 1320, height: 2868)
        let bounds = CGRect(x: 0, y: 0, width: 1137.3, height: 911.7)
        let zooms: [CGFloat] = [0.25, 0.33, 0.41, 0.5, 0.61, 0.73, 0.88, 1.0, 1.25, 1.5, 1.75]

        var prevW: CGFloat = 0
        for z in zooms {
            let geometry = MirrorGeometry(
                displaySize: screenSize, shape: shape, orientation: orientation,
                bounds: bounds, zoom: .scale(z)
            )
            let snapped = geometry.snappedLayout(backingScale: backingScale, sourcePixels: sourcePixels)
            let containerSize = CGSize(width: geometry.canvasSize.width * z, height: geometry.canvasSize.height * z)
            let center = CGPoint(x: geometry.canvasRect.midX, y: geometry.canvasRect.midY)
            let turns = orientation.quarterTurnsToUpright

            func toView(_ local: CGPoint) -> CGPoint {
                let dx = local.x - containerSize.width / 2
                let dy = local.y - containerSize.height / 2
                switch turns {
                case 1: return CGPoint(x: center.x - dy, y: center.y + dx)
                case 2: return CGPoint(x: center.x - dx, y: center.y - dy)
                case 3: return CGPoint(x: center.x + dy, y: center.y - dx)
                default: return CGPoint(x: center.x + dx, y: center.y + dy)
                }
            }

            for rect in [snapped.screenInContainer, snapped.bodyInContainer] {
                let corners = [
                    toView(CGPoint(x: rect.minX, y: rect.minY)),
                    toView(CGPoint(x: rect.maxX, y: rect.minY)),
                    toView(CGPoint(x: rect.maxX, y: rect.maxY)),
                    toView(CGPoint(x: rect.minX, y: rect.maxY)),
                ]
                for pt in corners {
                    let pxX = pt.x * backingScale
                    let pxY = pt.y * backingScale
                    #expect(abs(pxX - pxX.rounded()) < 1e-4, "non-integer X \(pxX) at zoom \(z) orient \(orientation)")
                    #expect(abs(pxY - pxY.rounded()) < 1e-4, "non-integer Y \(pxY) at zoom \(z) orient \(orientation)")
                }
            }
            // Monotonic screen width as zoom grows
            #expect(snapped.screenBackingPixels.width >= prevW)
            prevW = snapped.screenBackingPixels.width
            // Exact 1:1 locks to exact framebuffer pixel size
            if z == ZoomLevels.pixelExactScale(deviceScale: 3, backingScale: backingScale) {
                #expect(snapped.screenBackingPixels == sourcePixels)
            }
        }
    }

    // MARK: - Offscreen Metal CARenderer pixel tests (zero windows)

    /// Shows `contents` as the mirror shows a device's picture, and returns the layer that has it.
    @MainActor
    static func addPicture(_ contents: Any, to layers: DeviceFrameLayers) -> CALayer {
        let layer = FramePresenter().makeLayer()
        layer.picture.contents = contents
        layers.setPicture(layer)
        return layer.picture
    }

    @MainActor
    static func renderOffscreen(
        layers: DeviceFrameLayers,
        geometry: MirrorGeometry,
        backingScale: CGFloat,
        background: CGColor
    ) throws -> (rgba: [UInt8], width: Int, height: Int) {
        let device = try #require(MTLCreateSystemDefaultDevice())
        let queue = try #require(device.makeCommandQueue())
        // A real view always covers whole backing pixels; a fractional size would shift the
        // rendered picture against the texture and smear its last row.
        let backingW = geometry.bounds.width * backingScale
        let backingH = geometry.bounds.height * backingScale
        try #require(backingW == backingW.rounded() && backingH == backingH.rounded(),
                     "view bounds must cover whole backing pixels")
        let pxW = max(1, Int(backingW))
        let pxH = max(1, Int(backingH))
        let desc = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .bgra8Unorm, width: pxW, height: pxH, mipmapped: false)
        desc.usage = [.renderTarget, .shaderRead]
        desc.storageMode = .shared
        let tex = try #require(device.makeTexture(descriptor: desc))

        let root = CALayer()
        root.frame = CGRect(x: 0, y: 0, width: geometry.bounds.width, height: geometry.bounds.height)
        root.isGeometryFlipped = true
        root.backgroundColor = background
        root.contentsScale = backingScale

        CATransaction.begin()
        CATransaction.setDisableActions(true)
        layers.setBackingScale(backingScale)
        layers.layout(geometry)
        layers.container.position = CGPoint(x: geometry.canvasRect.midX, y: geometry.canvasRect.midY)
        let angle = CGFloat(geometry.orientation.quarterTurnsToUpright) * .pi / 2
        layers.container.transform = CATransform3DMakeRotation(angle, 0, 0, 1)
        root.addSublayer(layers.container)
        CATransaction.commit()

        // Scale the root layer by backingScale into pixel-sized CARenderer bounds.
        let host = CALayer()
        host.frame = CGRect(x: 0, y: 0, width: CGFloat(pxW), height: CGFloat(pxH))
        host.isGeometryFlipped = false
        root.anchorPoint = .zero
        root.position = CGPoint(x: 0, y: CGFloat(pxH))
        root.transform = CATransform3DMakeScale(backingScale, -backingScale, 1)
        host.addSublayer(root)

        let renderer = CARenderer(mtlTexture: tex, options: [
            kCARendererColorSpace: CGColorSpace(name: CGColorSpace.sRGB)!,
            kCARendererMetalCommandQueue: queue,
        ])
        renderer.layer = host
        renderer.bounds = host.bounds
        CATransaction.flush()
        renderer.beginFrame(atTime: 0, timeStamp: nil)
        renderer.addUpdate(host.bounds)
        renderer.render()
        renderer.endFrame()

        let fence = try #require(queue.makeCommandBuffer())
        fence.commit()
        fence.waitUntilCompleted()

        var bgra = [UInt8](repeating: 0, count: pxW * pxH * 4)
        tex.getBytes(&bgra, bytesPerRow: pxW * 4, from: MTLRegionMake2D(0, 0, pxW, pxH), mipmapLevel: 0)
        var rgba = [UInt8](repeating: 255, count: pxW * pxH * 4)
        // Metal's row 0 is the top of the picture, as in the view.
        for y in 0..<pxH {
            let srcY = y
            for x in 0..<pxW {
                let si = (srcY * pxW + x) * 4
                let di = (y * pxW + x) * 4
                rgba[di] = bgra[si + 2]
                rgba[di + 1] = bgra[si + 1]
                rgba[di + 2] = bgra[si]
                rgba[di + 3] = bgra[si + 3]
            }
        }
        return (rgba, pxW, pxH)
    }

    @MainActor @Test func oneToOneRenderingIsBitExact() throws {
        // 120×200 pt @2x (240×400 px) rendered at 1:1 (scale = 1.0 on 2x Retina).
        let ptSize = CGSize(width: 120, height: 200)
        let pxW = 240, pxH = 400
        var src = [UInt8](repeating: 255, count: pxW * pxH * 4)
        for y in 0..<pxH {
            for x in 0..<pxW {
                let i = (y * pxW + x) * 4
                // High-frequency 1px checkerboard + unique colour gradient
                let check: UInt8 = ((x + y) % 2 == 0) ? 240 : 20
                src[i] = check
                src[i + 1] = UInt8((x * 255) / pxW)
                src[i + 2] = UInt8((y * 255) / pxH)
                src[i + 3] = 255
            }
        }
        let provider = try #require(CGDataProvider(data: Data(src) as CFData))
        let cgImage = try #require(CGImage(
            width: pxW, height: pxH, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: pxW * 4,
            space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue),
            provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent
        ))

        let shape = DeviceShape.screenOnly(cornerRadius: 0)
        // Bounds whose centre falls on a half pixel, so an unsnapped screen would start on one.
        let bounds = CGRect(x: 0, y: 0, width: 181.5, height: 261.5)
        let geometry = MirrorGeometry(displaySize: ptSize, shape: shape, bounds: bounds, zoom: .scale(1.0))

        let layers = DeviceFrameLayers()
        layers.setFramebufferPixelSize(CGSize(width: pxW, height: pxH))
        let picture = Self.addPicture(cgImage, to: layers)
        let rendered = try Self.renderOffscreen(
            layers: layers, geometry: geometry, backingScale: 2.0,
            background: CGColor(srgbRed: 0, green: 0, blue: 0, alpha: 1)
        )
        #expect(layers.scalingFilter.isPixelExact)
        #expect(picture.minificationFilter == .nearest)

        // Locate the screen origin in backing pixels from the snapped layout.
        let snapped = geometry.snappedLayout(backingScale: 2.0, sourcePixels: CGSize(width: pxW, height: pxH))
        let containerOriginX = geometry.canvasRect.midX - geometry.canvasSize.width / 2
        let containerOriginY = geometry.canvasRect.midY - geometry.canvasSize.height / 2
        let ox = Int(((containerOriginX + snapped.screenInContainer.minX) * 2.0).rounded())
        let oy = Int(((containerOriginY + snapped.screenInContainer.minY) * 2.0).rounded())

        func difference(dx: Int, dy: Int) -> Int {
            var worst = 0
            for y in 0..<pxH {
                for x in 0..<pxW {
                    let si = (y * pxW + x) * 4
                    let di = ((oy + dy + y) * rendered.width + (ox + dx + x)) * 4
                    worst = max(worst, abs(Int(rendered.rgba[di]) - Int(src[si])),
                                abs(Int(rendered.rgba[di + 1]) - Int(src[si + 1])),
                                abs(Int(rendered.rgba[di + 2]) - Int(src[si + 2])))
                }
            }
            return worst
        }
        // Every pixel, edges included, where the layout says the screen is.
        let maxDiff = difference(dx: 0, dy: 0)
        if maxDiff != 0 {
            let near = [(0, -1), (0, 1), (-1, 0), (1, 0)].map { "\($0): \(difference(dx: $0.0, dy: $0.1))" }
            Issue.record("1:1 picture differs in place; one pixel off: \(near)")
        }
        #expect(maxDiff == 0, "1:1 pixel presentation must be bit-exact (maxDiff=\(maxDiff))")
    }

    @MainActor @Test func screenOpeningHasNoGapOrBleedAcrossTwentyZoomLevels() throws {
        let device = Self.makeDevice("iPhone 17 Pro", "iPhone18,1")
        let ptSize = CGSize(width: 402, height: 874)
        let shape = DeviceShapeCatalog.shape(for: device, screenSize: ptSize)
        // Bright magenta test screen (so any bleed outside the screen is immediately detectable).
        let srcW = 402, srcH = 874
        let sCtx = try #require(CGContext(
            data: nil, width: srcW, height: srcH, bitsPerComponent: 8, bytesPerRow: srcW * 4,
            space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        sCtx.setFillColor(CGColor(srgbRed: 1, green: 0, blue: 1, alpha: 1))
        sCtx.fill(CGRect(x: 0, y: 0, width: srcW, height: srcH))
        let magentaScreen = try #require(sCtx.makeImage())

        let zooms: [CGFloat] = (0..<20).map { 0.25 + CGFloat($0) * 0.04 }
        for z in zooms {
            let layers = DeviceFrameLayers()
            _ = Self.addPicture(magentaScreen, to: layers)
            let bounds = CGRect(x: 0, y: 0, width: 520, height: 1020)
            let geometry = MirrorGeometry(displaySize: ptSize, shape: shape, bounds: bounds, zoom: .scale(z))
            let rendered = try Self.renderOffscreen(
                layers: layers, geometry: geometry, backingScale: 2.0,
                background: CGColor(srgbRed: 0, green: 1, blue: 1, alpha: 1) // bright cyan background
            )
            let snapped = geometry.snappedLayout(backingScale: 2.0)
            let originX = geometry.canvasRect.midX - geometry.canvasSize.width * z / 2
            let originY = geometry.canvasRect.midY - geometry.canvasSize.height * z / 2
            let sMinX = Int(((originX + snapped.screenInContainer.minX) * 2).rounded())
            let sMinY = Int(((originY + snapped.screenInContainer.minY) * 2).rounded())
            let sMaxX = Int(((originX + snapped.screenInContainer.maxX) * 2).rounded())
            let sMaxY = Int(((originY + snapped.screenInContainer.maxY) * 2).rounded())

            // 1. No magenta screen pixel bleeds onto the bezel outside the screen rectangle (mid-height).
            let midY = (sMinY + sMaxY) / 2
            let bezelLeftPx = (midY * rendered.width + max(0, sMinX - 2)) * 4
            #expect(rendered.rgba[bezelLeftPx] < 30 && rendered.rgba[bezelLeftPx + 2] < 30,
                    "no magenta bleed left of screen at zoom \(z)")
            let bezelRightPx = (midY * rendered.width + min(rendered.width - 1, sMaxX + 1)) * 4
            #expect(rendered.rgba[bezelRightPx] < 30 && rendered.rgba[bezelRightPx + 2] < 30,
                    "no magenta bleed right of screen at zoom \(z)")

            // 2. Each pixel near the top-left corner that lies clearly outside the rounded opening
            // is never the picture, and each one clearly inside it is. With concentric corners
            // the rectangle's corner itself lies outside the body, so the background shows there.
            let radiusPx = shape.screenCornerRadius * z * 2
            let opening = DeviceFrameLayers.roundedPath(
                in: CGRect(x: sMinX, y: sMinY, width: sMaxX - sMinX, height: sMaxY - sMinY),
                radius: radiusPx, corners: nil
            )
            let reach = Int(radiusPx) + 4
            for y in (sMinY - 2)..<(sMinY + reach) {
                for x in (sMinX - 2)..<(sMinX + reach) {
                    let centre = CGPoint(x: CGFloat(x) + 0.5, y: CGFloat(y) + 0.5)
                    let around = [(-1.5, -1.5), (1.5, -1.5), (-1.5, 1.5), (1.5, 1.5)].map {
                        opening.contains(CGPoint(x: centre.x + $0.0, y: centre.y + $0.1))
                    }
                    let i = (y * rendered.width + x) * 4
                    let r = Int(rendered.rgba[i]), g = Int(rendered.rgba[i + 1]), b = Int(rendered.rgba[i + 2])
                    let magenta = r > 230 && g < 20 && b > 230
                    if around.allSatisfy({ $0 }) {
                        #expect(magenta, "expected the picture inside the corner at (\(x), \(y)) zoom \(z), got (\(r),\(g),\(b))")
                    } else if around.allSatisfy({ !$0 }) {
                        #expect(r < 200 || g > 60, "picture bled past the corner at (\(x), \(y)) zoom \(z)")
                    }
                }
            }

            // 3. No gap: walking out of the picture along the diagonal, the glass comes before
            // any background.
            var d = reach
            while d > -4 {
                let i = ((sMinY + d) * rendered.width + (sMinX + d)) * 4
                let r = Int(rendered.rgba[i]), g = Int(rendered.rgba[i + 1]), b = Int(rendered.rgba[i + 2])
                if r < 40 && g < 40 && b < 40 { break } // the glass
                #expect(!(r < 40 && g > 200 && b > 200), "background between the picture and the glass at d=\(d) zoom \(z)")
                d -= 1
            }
            #expect(d > -4, "no glass found outside the corner at zoom \(z)")
        }
    }

    @Test func framedScreenshotCornerHasNoTransparentSeam() throws {
        var device = Self.makeDevice("iPhone 17 Pro Max", "iPhone18,2")
        device.enclosureColor = "8"
        let ptSize = CGSize(width: 440, height: 956)
        let shape = DeviceShapeCatalog.shape(for: device, screenSize: ptSize)
        let pxW = 1320, pxH = 2868
        let sRGB = CGColorSpace(name: CGColorSpace.sRGB)!
        let ctx = try #require(CGContext(
            data: nil, width: pxW, height: pxH, bitsPerComponent: 8, bytesPerRow: 0, space: sRGB,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        ctx.setFillColor(CGColor(srgbRed: 1, green: 1, blue: 1, alpha: 1))
        ctx.fill(CGRect(x: 0, y: 0, width: pxW, height: pxH))
        let whiteShot = Screenshot(image: try #require(ctx.makeImage()), scale: 3)
        let framed = try #require(DeviceFrameRenderer.framed(whiteShot, shape: shape, orientation: .portrait, dark: false))
        let artwork = try #require(DeviceFrameRenderer.artwork(
            shape: shape, displaySize: ptSize, screenPixelSize: CGSize(width: pxW, height: pxH), dark: false, colorSpace: sRGB
        ))
        let pixels = try ImagePixels(framed.image)
        let ox = artwork.screenOrigin.x
        let oy = artwork.screenOrigin.y
        // Walk out of the white picture along the top-left diagonal: every pixel from the
        // picture to the black glass around it is opaque. (Further out, past the body's own
        // rounded corner, the capture is transparent, as it should be.)
        var sawTransition = false
        var reachedGlass = false
        for d in stride(from: 150, through: 0, by: -1) {
            let p = pixels[ox + d, oy + d]
            if p.red < 20 && p.alpha == 255 { reachedGlass = true; break }
            if p.red < 235 { sawTransition = true }
            // Two anti-aliased edges composited over each other may round to 254; a seam shows
            // the background through, far below that.
            #expect(p.alpha >= 250, "pixel between the picture and the glass at d=\(d) must be opaque, got alpha=\(p.alpha)")
        }
        #expect(sawTransition, "the diagonal should cross the rounded corner")
        #expect(reachedGlass, "the diagonal should reach the glass")
    }

    @MainActor @Test func updatingScreenContentsDoesNotRedrawFrameLayers() {
        let device = Self.makeDevice("iPhone 17 Pro", "iPhone18,1")
        let ptSize = CGSize(width: 402, height: 874)
        let shape = DeviceShapeCatalog.shape(for: device, screenSize: ptSize)
        let geometry = MirrorGeometry(
            displaySize: ptSize, shape: shape, bounds: CGRect(x: 0, y: 0, width: 500, height: 900)
        )
        let layers = DeviceFrameLayers()
        layers.setBackingScale(2)
        layers.layout(geometry)

        let picture = Self.addPicture(NSColor.red.cgColor, to: layers)
        let sublayersBefore = layers.container.sublayers?.map { ObjectIdentifier($0) }
        let screenFrameBefore = layers.screenLayer.frame
        let filterBefore = layers.scalingFilter

        // Presenting new frames only changes the picture layer's contents.
        for _ in 0..<10 {
            picture.contents = nil
            picture.contents = NSColor.blue.cgColor
        }
        #expect(layers.container.sublayers?.map { ObjectIdentifier($0) } == sublayersBefore)
        #expect(layers.screenLayer.frame == screenFrameBefore)
        #expect(layers.screenLayer.contents == nil)
        #expect(layers.scalingFilter == filterBefore)
    }
}
