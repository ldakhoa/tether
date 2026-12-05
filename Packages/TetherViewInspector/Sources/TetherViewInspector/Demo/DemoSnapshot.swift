import AppKit
import CoreGraphics
import CoreText
import Foundation
import TetherViewProbe

extension ViewSnapshot {
    /// A made-up trip planner's main screen on an iPhone, drawn in code: navigation bar, a hero
    /// card, a list of bookings, a row of saved places that scrolls sideways, a tab bar and a few
    /// hidden views. For demo mode and snapshot tests.
    @MainActor public static let demo: ViewSnapshot = DemoScreen.make().snapshot

    /// A source showing `demo`, with label, colour and corner details for its nodes.
    @MainActor public static let demoSource: FixedSnapshotSource = {
        let screen = DemoScreen.make()
        return FixedSnapshotSource(snapshot: screen.snapshot, bundleIdentifier: "dev.example.Trips", extraDetails: screen.details)
    }()
}

/// Builds the demo screen. Colours are the light iOS system colours; text uses the Mac's system
/// font, which is the same family.
@MainActor
private final class DemoScreen {
    static func make() -> (snapshot: ViewSnapshot, details: [String: [ViewDetailSection]]) {
        let screen = DemoScreen()
        let window = screen.build()
        let snapshot = ViewSnapshot(
            appName: "Trips", deviceDescription: "iPhone 17 Pro", screenSize: screen.size, scale: 3,
            captureDate: Date(timeIntervalSinceReferenceDate: 786_000_000), roots: [window])
        return (snapshot, screen.details)
    }

    let size = CGSize(width: 402, height: 874)
    /// Images are drawn at this many pixels per point.
    let scale: CGFloat = 2
    private var counter = 0
    var details: [String: [ViewDetailSection]] = [:]

    // System colours (light).
    let blue = CGColor(srgbRed: 0, green: 0.478, blue: 1, alpha: 1)
    let label = CGColor(srgbRed: 0, green: 0, blue: 0, alpha: 1)
    let secondary = CGColor(srgbRed: 0.235, green: 0.235, blue: 0.263, alpha: 0.6)
    let grouped = CGColor(srgbRed: 0.949, green: 0.949, blue: 0.969, alpha: 1)
    let white = CGColor(srgbRed: 1, green: 1, blue: 1, alpha: 1)
    let separator = CGColor(srgbRed: 0.235, green: 0.235, blue: 0.263, alpha: 0.29)
    let bar = CGColor(srgbRed: 0.976, green: 0.976, blue: 0.976, alpha: 0.94)

    // MARK: Nodes

    private func nextID() -> String {
        counter += 1
        return "demo-\(counter)"
    }

    private func node(
        _ className: String, _ kind: ViewNodeKind = .view, frame: CGRect, subtitle: String? = nil,
        boundsOrigin: CGPoint = .zero, hidden: Bool = false, alpha: Double = 1, background: CGColor? = nil,
        cornerRadius: CGFloat = 0, image: CGImage? = nil, children: [ViewSnapshotNode] = []
    ) -> ViewSnapshotNode {
        let id = nextID()
        var drawn = image
        if drawn == nil, let background {
            drawn = draw(frame.size) { context in
                context.setFillColor(background)
                context.addPath(CGPath(roundedRect: CGRect(origin: .zero, size: frame.size), cornerWidth: cornerRadius, cornerHeight: cornerRadius, transform: nil))
                context.fillPath()
            }
        }
        var rows: [ViewDetailRow] = []
        if let background { rows.append(colorRow("background", "Background", background)) }
        if cornerRadius > 0 { rows.append(ViewDetailRow(id: "corner", title: "Corner Radius", value: ViewValueFormat.number(cornerRadius))) }
        if !rows.isEmpty { details[id, default: []].append(ViewDetailSection(id: "appearance", title: "Appearance", rows: rows)) }
        return ViewSnapshotNode(
            id: id, className: className, subtitle: subtitle, kind: kind, address: String(4_096 + counter * 16),
            frame: frame, boundsOrigin: boundsOrigin, isHidden: hidden, alpha: alpha, image: drawn, children: children)
    }

    private func colorRow(_ id: String, _ title: String, _ color: CGColor) -> ViewDetailRow {
        let c = color.converted(to: CGColorSpace(name: CGColorSpace.sRGB)!, intent: .defaultIntent, options: nil)?.components ?? [0, 0, 0, 1]
        let detail = ViewDetailColor(red: c[0], green: c[1], blue: c[2], alpha: c.count > 3 ? c[3] : 1)
        func byte(_ v: Double) -> String { String(format: "%02X", Int((v * 255).rounded())) }
        let hex = "#" + byte(detail.red) + byte(detail.green) + byte(detail.blue) + (detail.alpha < 1 ? byte(detail.alpha) : "")
        return ViewDetailRow(id: id, title: title, value: hex, color: detail)
    }

    private func text(
        _ string: String, frame: CGRect, size: CGFloat, weight: NSFont.Weight = .regular, color: CGColor? = nil,
        centered: Bool = false, className: String = "UILabel"
    ) -> ViewSnapshotNode {
        let color = color ?? label
        let font = NSFont.systemFont(ofSize: size, weight: weight)
        let image = draw(frame.size) { context in
            let attributes: [NSAttributedString.Key: Any] = [
                .font: font, NSAttributedString.Key(kCTForegroundColorAttributeName as String): color,
            ]
            let line = CTLineCreateWithAttributedString(NSAttributedString(string: string, attributes: attributes))
            let width = CTLineGetTypographicBounds(line, nil, nil, nil)
            let x = centered ? (frame.width - width) / 2 : 0
            let baseline = (frame.height + font.capHeight) / 2
            context.textMatrix = CGAffineTransform(scaleX: 1, y: -1)
            context.textPosition = CGPoint(x: x, y: baseline)
            CTLineDraw(line, context)
        }
        let node = node(className, .label, frame: frame, subtitle: string, image: image)
        details[node.id, default: []].insert(
            ViewDetailSection(
                id: "label", title: "Label",
                rows: [
                    ViewDetailRow(id: "text", title: "Text", value: string),
                    ViewDetailRow(id: "font", title: "Font", value: "System \(weightName(weight)) \(ViewValueFormat.number(size))"),
                    colorRow("color", "Text Color", color),
                    ViewDetailRow(id: "lines", title: "Lines", value: "1"),
                ]), at: 0)
        return node
    }

    private func weightName(_ weight: NSFont.Weight) -> String {
        switch weight {
        case .bold: "Bold"
        case .semibold: "Semibold"
        case .medium: "Medium"
        default: "Regular"
        }
    }

    private func symbol(
        _ name: String, frame: CGRect, color: CGColor, pointSize: CGFloat? = nil, background: CGColor? = nil,
        cornerRadius: CGFloat = 0, className: String = "UIImageView"
    ) -> ViewSnapshotNode {
        let image = draw(frame.size) { context in
            if let background {
                context.setFillColor(background)
                context.addPath(CGPath(roundedRect: CGRect(origin: .zero, size: frame.size), cornerWidth: cornerRadius, cornerHeight: cornerRadius, transform: nil))
                context.fillPath()
            }
            let size = pointSize ?? min(frame.width, frame.height) * 0.8
            let configuration = NSImage.SymbolConfiguration(pointSize: size, weight: .medium)
                .applying(NSImage.SymbolConfiguration(paletteColors: [NSColor(cgColor: color) ?? .black]))
            guard let symbol = NSImage(systemSymbolName: name, accessibilityDescription: nil)?
                .withSymbolConfiguration(configuration)
            else { return }
            let symbolSize = symbol.size
            let rect = CGRect(
                x: (frame.width - symbolSize.width) / 2, y: (frame.height - symbolSize.height) / 2,
                width: symbolSize.width, height: symbolSize.height)
            NSGraphicsContext.saveGraphicsState()
            NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: true)
            symbol.draw(in: rect, from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
            NSGraphicsContext.restoreGraphicsState()
        }
        return node(className, .image, frame: frame, subtitle: name, image: image)
    }

    /// Draws into a transparent bitmap with a top-left origin, in points.
    private func draw(_ size: CGSize, _ body: (CGContext) -> Void) -> CGImage? {
        let width = max(Int((size.width * scale).rounded(.up)), 1)
        let height = max(Int((size.height * scale).rounded(.up)), 1)
        guard
            let context = CGContext(
                data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return nil }
        context.translateBy(x: 0, y: CGFloat(height))
        context.scaleBy(x: scale, y: -scale)
        body(context)
        return context.makeImage()
    }

    // MARK: Pictures

    /// A coastal town at dusk: sky, sun, hills and sea.
    private func landscape(_ size: CGSize, hue: Int, topCornerRadius radius: CGFloat = 0) -> CGImage? {
        let palettes: [[CGColor]] = [
            [CGColor(srgbRed: 0.42, green: 0.62, blue: 0.93, alpha: 1), CGColor(srgbRed: 0.98, green: 0.74, blue: 0.56, alpha: 1)],
            [CGColor(srgbRed: 0.33, green: 0.71, blue: 0.67, alpha: 1), CGColor(srgbRed: 0.93, green: 0.92, blue: 0.67, alpha: 1)],
            [CGColor(srgbRed: 0.55, green: 0.45, blue: 0.85, alpha: 1), CGColor(srgbRed: 0.98, green: 0.62, blue: 0.70, alpha: 1)],
            [CGColor(srgbRed: 0.20, green: 0.45, blue: 0.70, alpha: 1), CGColor(srgbRed: 0.65, green: 0.85, blue: 0.95, alpha: 1)],
        ]
        let colors = palettes[hue % palettes.count]
        return draw(size) { context in
            if radius > 0 {
                let shape = CGRect(x: 0, y: 0, width: size.width, height: size.height + radius)
                context.addPath(CGPath(roundedRect: shape, cornerWidth: radius, cornerHeight: radius, transform: nil))
                context.clip()
            }
            let gradient = CGGradient(colorsSpace: CGColorSpace(name: CGColorSpace.sRGB), colors: colors as CFArray, locations: [0, 1])!
            context.drawLinearGradient(gradient, start: .zero, end: CGPoint(x: 0, y: size.height), options: [])
            context.setFillColor(CGColor(srgbRed: 1, green: 0.95, blue: 0.8, alpha: 0.9))
            context.fillEllipse(in: CGRect(x: size.width * 0.68, y: size.height * 0.18, width: size.height * 0.26, height: size.height * 0.26))
            func hills(_ base: CGFloat, _ amplitude: CGFloat, _ phase: CGFloat, _ color: CGColor) {
                context.setFillColor(color)
                context.move(to: CGPoint(x: 0, y: size.height))
                for step in 0...40 {
                    let x = size.width * CGFloat(step) / 40
                    let y = size.height * base - amplitude * sin(CGFloat(step) / 40 * .pi * 2.2 + phase) * size.height
                    context.addLine(to: CGPoint(x: x, y: y))
                }
                context.addLine(to: CGPoint(x: size.width, y: size.height))
                context.closePath()
                context.fillPath()
            }
            hills(0.62, 0.08, 0.6, CGColor(srgbRed: 0.36, green: 0.42, blue: 0.55, alpha: 0.75))
            hills(0.72, 0.06, 2.1, CGColor(srgbRed: 0.24, green: 0.33, blue: 0.42, alpha: 0.9))
            context.setFillColor(CGColor(srgbRed: 0.16, green: 0.38, blue: 0.58, alpha: 1))
            context.fill(CGRect(x: 0, y: size.height * 0.82, width: size.width, height: size.height * 0.18))
            // Houses on the shore.
            for index in 0..<7 {
                let x = size.width * (0.06 + CGFloat(index) * 0.075)
                let height = size.height * (0.06 + 0.025 * CGFloat(index % 3))
                context.setFillColor(index % 2 == 0 ? CGColor(srgbRed: 0.98, green: 0.93, blue: 0.86, alpha: 1) : CGColor(srgbRed: 0.93, green: 0.64, blue: 0.48, alpha: 1))
                context.fill(CGRect(x: x, y: size.height * 0.82 - height, width: size.width * 0.06, height: height))
            }
        }
    }

    // MARK: The screen

    func build() -> ViewSnapshotNode {
        let navigationBar = buildNavigationBar()
        let tabBar = buildTabBar()
        let content = node(
            "UIView", .controllerView, frame: CGRect(origin: .zero, size: size), subtitle: "TripsViewController",
            background: grouped, children: [buildCollectionView(), buildHiddenViews()])
        let navigation = node(
            "UILayoutContainerView", frame: CGRect(origin: .zero, size: size), subtitle: "UINavigationController",
            children: [
                node(
                    "UINavigationTransitionView", frame: CGRect(origin: .zero, size: size),
                    children: [node("UIViewControllerWrapperView", frame: CGRect(origin: .zero, size: size), children: [content])]),
                navigationBar,
            ])
        let tabs = node(
            "UILayoutContainerView", frame: CGRect(origin: .zero, size: size), subtitle: "UITabBarController",
            children: [
                node(
                    "UITransitionView", frame: CGRect(origin: .zero, size: size),
                    children: [node("UIViewControllerWrapperView", frame: CGRect(origin: .zero, size: size), children: [navigation])]),
                tabBar,
            ])
        return node(
            "UIWindow", .window, frame: CGRect(origin: .zero, size: size), subtitle: "Key window", background: white,
            children: [
                node(
                    "UITransitionView", frame: CGRect(origin: .zero, size: size),
                    children: [node("UIDropShadowView", frame: CGRect(origin: .zero, size: size), children: [tabs])])
            ])
    }

    private func buildNavigationBar() -> ViewSnapshotNode {
        node(
            "UINavigationBar", .navigationBar, frame: CGRect(x: 0, y: 62, width: 402, height: 96),
            children: [
                node(
                    "_UIBarBackground", frame: CGRect(x: 0, y: -62, width: 402, height: 158), background: bar,
                    children: [
                        node("_UIBarBackgroundShadowView", frame: CGRect(x: 0, y: 157.67, width: 402, height: 0.33), background: separator)
                    ]),
                node(
                    "_UINavigationBarContentView", frame: CGRect(x: 0, y: 0, width: 402, height: 44),
                    children: [
                        symbol("person.crop.circle", frame: CGRect(x: 346, y: 4, width: 40, height: 36), color: blue, pointSize: 22, className: "UIButton"),
                        symbol("plus", frame: CGRect(x: 302, y: 4, width: 40, height: 36), color: blue, pointSize: 20, className: "UIButton"),
                    ]),
                node(
                    "_UINavigationBarLargeTitleView", frame: CGRect(x: 0, y: 44, width: 402, height: 52),
                    children: [text("Trips", frame: CGRect(x: 16, y: 4, width: 200, height: 41), size: 34, weight: .bold)]),
            ])
    }

    private func buildCollectionView() -> ViewSnapshotNode {
        // Scrolled 40 points down: the content starts above the collection view's top.
        node(
            "UICollectionView", .collection, frame: CGRect(x: 0, y: 158, width: 402, height: 633),
            subtitle: "tripsCollectionView", boundsOrigin: CGPoint(x: 0, y: 40),
            children: [buildHeroCell(), sectionHeader("Upcoming", y: 308)] + buildBookings() + [sectionHeader("Saved Places", y: 572), buildSavedPlaces()])
    }

    private func buildHeroCell() -> ViewSnapshotNode {
        let image = node("UIImageView", .image, frame: CGRect(x: 0, y: 0, width: 370, height: 150), subtitle: "lisbon-dusk", image: landscape(CGSize(width: 370, height: 150), hue: 0, topCornerRadius: 16))
        let badge = node(
            "UIVisualEffectView", .visualEffect, frame: CGRect(x: 12, y: 12, width: 92, height: 28),
            background: CGColor(srgbRed: 1, green: 1, blue: 1, alpha: 0.72), cornerRadius: 14,
            children: [text("In 3 days", frame: CGRect(x: 0, y: 0, width: 92, height: 28), size: 13, weight: .semibold, centered: true)])
        let city = text("Lisbon", frame: CGRect(x: 16, y: 160, width: 200, height: 28), size: 22, weight: .semibold)
        let dates = text("12 – 16 March · 2 guests", frame: CGRect(x: 16, y: 190, width: 230, height: 20), size: 15, color: secondary)
        let button = node(
            "UIButton", .button, frame: CGRect(x: 252, y: 180, width: 102, height: 36), subtitle: "Check In",
            background: blue, cornerRadius: 18,
            children: [text("Check In", frame: CGRect(x: 0, y: 0, width: 102, height: 36), size: 15, weight: .semibold, color: white, centered: true, className: "UIButtonLabel")])
        let content = node(
            "UIView", frame: CGRect(x: 0, y: 0, width: 370, height: 236), subtitle: "contentView", background: white,
            cornerRadius: 16, children: [image, badge, city, dates, button])
        addHeroConstraints(content: content, image: image, city: city, dates: dates, button: button)
        return node("TripHeroCell", .view, frame: CGRect(x: 16, y: 56, width: 370, height: 236), children: [content])
    }

    /// Made-up Auto Layout for the hero card's button and city label, in the form Tether's view
    /// probe reports it, so the Constraints sections and their drawing on the canvas show.
    private func addHeroConstraints(
        content: ViewSnapshotNode, image: ViewSnapshotNode, city: ViewSnapshotNode, dates: ViewSnapshotNode,
        button: ViewSnapshotNode
    ) {
        func number(_ node: ViewSnapshotNode) -> UInt64 { UInt64(node.id.dropFirst("demo-".count)) ?? 0 }
        func item(_ node: ViewSnapshotNode) -> ViewProbeLayoutItem {
            ViewProbeLayoutItem(kind: .view, id: number(node), className: node.className)
        }
        func add(_ node: ViewSnapshotNode, _ layout: ViewProbeLayout) {
            details[node.id, default: []] += ProbeDetailFormatter.constraintSections(
                layout, viewID: number(node), superviewID: number(content), nodeID: { "demo-\($0)" })
        }
        var id: UInt64 = 9_000
        func constraint(
            _ first: ViewSnapshotNode, _ firstAttribute: ViewProbeLayoutAttribute, _ relation: ViewProbeConstraint.Relation = .equal,
            _ second: ViewSnapshotNode? = nil, _ secondAttribute: ViewProbeLayoutAttribute = .notAnAttribute,
            constant: Double = 0, priority: Float = 1000, axis: ViewProbeAxis, affectsLayout: Bool = true
        ) -> ViewProbeConstraint {
            id += 1
            return ViewProbeConstraint(
                id: id, firstItem: item(first), firstAttribute: firstAttribute, relation: relation,
                secondItem: second.map(item), secondAttribute: secondAttribute, constant: constant, priority: priority,
                axes: [axis], affectsLayout: affectsLayout)
        }
        add(
            button,
            ViewProbeLayout(
                translatesAutoresizingMaskIntoConstraints: false, intrinsicWidth: 86, intrinsicHeight: 36,
                contentHugging: .init(horizontal: 251, vertical: 250),
                constraints: [
                    constraint(content, .trailing, .equal, button, .trailing, constant: 16, axis: .horizontal),
                    constraint(button, .leading, .greaterThanOrEqual, dates, .trailing, constant: 6, axis: .horizontal),
                    constraint(content, .bottom, .equal, button, .bottom, constant: 20, axis: .vertical),
                    constraint(button, .height, constant: 36, axis: .vertical),
                    constraint(button, .width, .greaterThanOrEqual, constant: 88, axis: .horizontal, affectsLayout: false),
                ]))
        add(
            city,
            ViewProbeLayout(
                translatesAutoresizingMaskIntoConstraints: false, hasAmbiguousLayout: true, intrinsicWidth: 72,
                intrinsicHeight: 28,
                constraints: [
                    constraint(city, .leading, .equal, content, .leading, constant: 16, axis: .horizontal),
                    constraint(city, .top, .equal, image, .bottom, constant: 10, axis: .vertical),
                    constraint(dates, .top, .equal, city, .bottom, constant: 2, axis: .vertical),
                ]))
    }

    private func sectionHeader(_ title: String, y: CGFloat) -> ViewSnapshotNode {
        node(
            "UICollectionReusableView", frame: CGRect(x: 16, y: y, width: 370, height: 32), subtitle: "sectionHeader",
            children: [text(title, frame: CGRect(x: 0, y: 4, width: 240, height: 26), size: 20, weight: .bold)])
    }

    private func buildBookings() -> [ViewSnapshotNode] {
        let bookings: [(String, String, String, CGColor)] = [
            ("airplane", "Flight to Lisbon", "Thu 12 Mar · 07:45 · Gate B14", CGColor(srgbRed: 0, green: 0.478, blue: 1, alpha: 1)),
            ("bed.double.fill", "Casa do Rio", "4 nights · Check-in 15:00", CGColor(srgbRed: 0.69, green: 0.32, blue: 0.87, alpha: 1)),
            ("tram.fill", "Tram 28 day pass", "Fri 13 Mar · All day", CGColor(srgbRed: 1, green: 0.58, blue: 0, alpha: 1)),
        ]
        return bookings.enumerated().map { index, booking in
            let y = 348 + CGFloat(index) * 72
            var content: [ViewSnapshotNode] = [
                symbol(booking.0, frame: CGRect(x: 16, y: 12, width: 40, height: 40), color: white, pointSize: 18, background: booking.3, cornerRadius: 10),
                text(booking.1, frame: CGRect(x: 68, y: 12, width: 250, height: 21), size: 17),
                text(booking.2, frame: CGRect(x: 68, y: 34, width: 250, height: 18), size: 13, color: secondary),
                symbol("chevron.right", frame: CGRect(x: 344, y: 24, width: 10, height: 16), color: CGColor(srgbRed: 0.24, green: 0.24, blue: 0.26, alpha: 0.3), pointSize: 13),
            ]
            if index < bookings.count - 1 {
                content.append(node("_UISystemBackgroundSeparatorView", frame: CGRect(x: 68, y: 71.67, width: 302, height: 0.33), background: separator))
            }
            let top = index == 0
            let bottom = index == bookings.count - 1
            return node(
                "UICollectionViewListCell", frame: CGRect(x: 16, y: y, width: 370, height: 72), subtitle: booking.1,
                children: [
                    node(
                        "_UISystemBackgroundView", frame: CGRect(x: 0, y: 0, width: 370, height: 72),
                        image: draw(CGSize(width: 370, height: 72)) { context in
                            // Only the group's outer corners are round: the rest of the shape
                            // runs past the image's edges.
                            let rect = CGRect(x: 0, y: top ? 0 : -12, width: 370, height: 84 + (top || bottom ? 0 : 12))
                            context.setFillColor(self.white)
                            context.addPath(CGPath(roundedRect: rect, cornerWidth: 12, cornerHeight: 12, transform: nil))
                            context.fillPath()
                        }),
                    node("UIView", frame: CGRect(x: 0, y: 0, width: 370, height: 72), subtitle: "contentView", children: content),
                ])
        }
    }

    private func buildSavedPlaces() -> ViewSnapshotNode {
        let places = ["Porto", "Sintra", "Cascais"]
        return node(
            "_UICollectionViewOrthogonalScrollerEmbeddedScrollView", .scrollView,
            frame: CGRect(x: 0, y: 612, width: 402, height: 150),
            children: places.enumerated().map { index, place in
                node(
                    "PlaceCardCell", frame: CGRect(x: 16 + CGFloat(index) * 126, y: 0, width: 114, height: 150), subtitle: place,
                    children: [
                        node(
                            "UIView", frame: CGRect(x: 0, y: 0, width: 114, height: 150), subtitle: "contentView", background: white,
                            cornerRadius: 14,
                            children: [
                                node("UIImageView", .image, frame: CGRect(x: 0, y: 0, width: 114, height: 104), subtitle: place.lowercased(), image: landscape(CGSize(width: 114, height: 104), hue: index + 1, topCornerRadius: 14)),
                                text(place, frame: CGRect(x: 12, y: 112, width: 90, height: 20), size: 15, weight: .semibold),
                                text("Saved", frame: CGRect(x: 12, y: 131, width: 90, height: 14), size: 11, color: secondary),
                            ]),
                    ])
            })
    }

    private func buildTabBar() -> ViewSnapshotNode {
        let tabs: [(String, String)] = [("airplane", "Trips"), ("map", "Explore"), ("heart", "Saved"), ("person.crop.circle", "Profile")]
        let gray = CGColor(srgbRed: 0.6, green: 0.6, blue: 0.6, alpha: 1)
        return node(
            "UITabBar", .tabBar, frame: CGRect(x: 0, y: 791, width: 402, height: 83),
            children: [
                node(
                    "_UIBarBackground", frame: CGRect(x: 0, y: 0, width: 402, height: 83), background: bar,
                    children: [node("_UIBarBackgroundShadowView", frame: CGRect(x: 0, y: 0, width: 402, height: 0.33), background: separator)]),
            ]
                + tabs.enumerated().map { index, tab in
                    let color = index == 0 ? blue : gray
                    return node(
                        "UITabBarButton", .control, frame: CGRect(x: 2 + CGFloat(index) * 99.5, y: 1, width: 99.5, height: 48), subtitle: tab.1,
                        children: [
                            symbol(tab.0, frame: CGRect(x: 34.75, y: 4, width: 30, height: 26), color: color, pointSize: 20, className: "UITabBarSwappableImageView"),
                            text(tab.1, frame: CGRect(x: 0, y: 32, width: 99.5, height: 13), size: 10, weight: .medium, color: color, centered: true, className: "UITabBarButtonLabel"),
                        ])
                })
    }

    private func buildHiddenViews() -> ViewSnapshotNode {
        node(
            "UIView", frame: CGRect(x: 0, y: 260, width: 402, height: 300), subtitle: "emptyStateView", hidden: true,
            children: [
                symbol("suitcase", frame: CGRect(x: 171, y: 40, width: 60, height: 60), color: secondary, pointSize: 44),
                text("No Trips Yet", frame: CGRect(x: 0, y: 116, width: 402, height: 28), size: 22, weight: .bold, centered: true),
                node("UIActivityIndicatorView", .control, frame: CGRect(x: 189, y: 170, width: 24, height: 24), subtitle: "spinner"),
            ])
    }
}
