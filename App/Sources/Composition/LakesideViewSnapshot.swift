import CoreGraphics
import Foundation
import TetherCore
import TetherViewInspector

extension Lakeside {
    /// What the View Inspector shows in the `--demo` app: Lakeside's listing screen on the iPhone,
    /// as Tether's view probe reads a SwiftUI app. Lakeside's window hosts its SwiftUI views,
    /// which draw the photo, the texts and the buttons; each node's picture is its piece of the
    /// screenshot, and the hosting view keeps what is left, the card and the background. Nil when
    /// the screenshot is not bundled.
    @MainActor
    static func viewSnapshotSource(appearance: Appearance, screens: LakesideScreens = .main) -> FixedSnapshotSource? {
        let layout = screens.layout(of: .iPhone)
        guard
            let picture = screens.picture(named: "lakeside-iphone-\(appearance.rawValue)")
                ?? screens.picture(named: "lakeside-iphone-light")
        else { return nil }
        let builder = LakesideSnapshotBuilder(picture: picture, size: layout.pointSize)
        let window = builder.window(elements: layout.elements)
        let snapshot = ViewSnapshot(
            appName: name, deviceDescription: "iPhone 17", screenSize: layout.pointSize, scale: layout.scale,
            captureDate: Date(timeIntervalSinceReferenceDate: 786_000_000), roots: [window])
        return FixedSnapshotSource(snapshot: snapshot, bundleIdentifier: bundleID, extraDetails: builder.details)
    }
}

/// Cuts a screenshot into the views that drew it.
@MainActor
private final class LakesideSnapshotBuilder {
    let picture: CGImage
    let size: CGSize
    /// Screenshot pixels per point.
    let pixelsPerPoint: CGFloat
    private var counter = 0
    var details: [String: [ViewDetailSection]] = [:]

    init(picture: CGImage, size: CGSize) {
        self.picture = picture
        self.size = size
        pixelsPerPoint = CGFloat(picture.width) / size.width
    }

    private func nextID() -> String {
        counter += 1
        return "lakeside-\(counter)"
    }

    private func node(
        _ className: String, _ kind: ViewNodeKind, frame: CGRect, origin: CGPoint = .zero, subtitle: String? = nil,
        image: CGImage? = nil, children: [ViewSnapshotNode] = []
    ) -> ViewSnapshotNode {
        let id = nextID()
        return ViewSnapshotNode(
            id: id, className: className, subtitle: subtitle, kind: kind, address: String(0x1_0A00_0000 + counter * 0x40),
            frame: frame.offsetBy(dx: -origin.x, dy: -origin.y), image: image, children: children)
    }

    /// The part of the screenshot under `rect`, in points of the screen.
    private func crop(_ rect: CGRect) -> CGImage? {
        let pixels = CGRect(
            x: rect.minX * pixelsPerPoint, y: rect.minY * pixelsPerPoint,
            width: rect.width * pixelsPerPoint, height: rect.height * pixelsPerPoint
        ).integral.intersection(CGRect(x: 0, y: 0, width: picture.width, height: picture.height))
        return pixels.isEmpty ? nil : picture.cropping(to: pixels)
    }

    /// The screenshot with `holes` painted over in the colour just left of each, so the views
    /// drawn there are not drawn twice.
    private func background(without holes: [CGRect]) -> CGImage? {
        let width = picture.width
        let height = picture.height
        guard
            let context = CGContext(
                data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
                space: CGColorSpace(name: CGColorSpace.sRGB)!,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return nil }
        context.draw(picture, in: CGRect(x: 0, y: 0, width: width, height: height))
        guard let data = context.data?.assumingMemoryBound(to: UInt8.self) else { return context.makeImage() }
        for hole in holes {
            let pixels = CGRect(
                x: hole.minX * pixelsPerPoint, y: hole.minY * pixelsPerPoint,
                width: hole.width * pixelsPerPoint, height: hole.height * pixelsPerPoint
            ).integral
            // The colour beside the hole, read from the top-down rows of the bitmap.
            let x = max(Int(pixels.minX) - 2, 0)
            let y = min(max(Int(pixels.midY), 0), height - 1)
            let offset = y * width * 4 + x * 4
            let color = CGColor(
                srgbRed: CGFloat(data[offset]) / 255, green: CGFloat(data[offset + 1]) / 255,
                blue: CGFloat(data[offset + 2]) / 255, alpha: 1)
            context.setFillColor(color)
            // CGContext's origin is at the bottom.
            context.fill(CGRect(x: pixels.minX, y: CGFloat(height) - pixels.maxY, width: pixels.width, height: pixels.height))
        }
        return context.makeImage()
    }

    func window(elements: [LakesideScreens.Element]) -> ViewSnapshotNode {
        let screen = CGRect(origin: .zero, size: size)
        let photo = elements.first { $0.role == "Image" }
        let rest = elements.filter { $0 != photo }
        // SwiftUI draws the texts and buttons on the card; the photo pager scrolls sideways.
        var content: [ViewSnapshotNode] = []
        if let photo {
            let pager = node(
                "HostingScrollView", .scrollView, frame: photo.rect, subtitle: photo.label,
                children: [node("_UIGraphicsView", .swiftUI, frame: photo.rect, origin: photo.rect.origin, subtitle: "cabin", image: crop(photo.rect))])
            content.append(pager)
        }
        for element in rest {
            let isButton = element.role == "Button"
            let drawn = node(
                isButton ? "UIKitPlatformViewHost" : "CGDrawingView", isButton ? .button : .swiftUI, frame: element.rect,
                subtitle: element.label ?? element.identifier, image: crop(element.rect))
            var rows = [ViewDetailRow(id: "label", title: "Label", value: element.label ?? "—")]
            if let identifier = element.identifier { rows.append(ViewDetailRow(id: "identifier", title: "Identifier", value: identifier)) }
            if let value = element.value { rows.append(ViewDetailRow(id: "value", title: "Value", value: value)) }
            details[drawn.id] = [ViewDetailSection(id: "accessibility", title: "Accessibility", rows: rows)]
            content.append(drawn)
        }
        let hosting = node(
            "_UIHostingView<RootView>", .swiftUI, frame: screen, subtitle: "RootController",
            image: background(without: elements.map(\.rect)),
            children: content)
        return node(
            "UIWindow", .window, frame: screen, subtitle: "Key window",
            children: [
                node(
                    "UITransitionView", .view, frame: screen,
                    children: [node("UIDropShadowView", .view, frame: screen, children: [hosting])])
            ])
    }
}
