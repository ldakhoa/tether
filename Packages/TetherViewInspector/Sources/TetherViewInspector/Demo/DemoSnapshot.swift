import AppKit
import CoreGraphics
import CoreText
import Foundation
import TetherViewProbe

extension ViewSnapshot {
    /// A made-up notes app's main screen on an iPhone, drawn in code: navigation bar, a pinned
    /// note card, a list of recent notes, a row of folders that scrolls sideways, a tab bar and a
    /// few hidden views. For demo mode and snapshot tests.
    @MainActor public static let demo: ViewSnapshot = DemoScreen.make().snapshot

    /// A source showing `demo`, with label, colour and corner details for its nodes.
    @MainActor public static let demoSource: FixedSnapshotSource = {
        let screen = DemoScreen.make()
        return FixedSnapshotSource(snapshot: screen.snapshot, bundleIdentifier: "com.example.Notes", extraDetails: screen.details)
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
            appName: "Notes Demo", deviceDescription: "iPhone 17 Pro", screenSize: screen.size, scale: 3,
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
        centered: Bool = false, lines: Int = 1, className: String = "UILabel"
    ) -> ViewSnapshotNode {
        let color = color ?? label
        let font = NSFont.systemFont(ofSize: size, weight: weight)
        let image = draw(frame.size) { context in
            let attributes: [NSAttributedString.Key: Any] = [
                .font: font, NSAttributedString.Key(kCTForegroundColorAttributeName as String): color,
            ]
            context.textMatrix = CGAffineTransform(scaleX: 1, y: -1)
            let attributed = NSAttributedString(string: string, attributes: attributes)
            if lines > 1 {
                // Wrapped text: each line gets an equal share of the frame's height.
                let typesetter = CTTypesetterCreateWithAttributedString(attributed)
                let lineHeight = frame.height / CGFloat(lines)
                var start = 0
                for index in 0..<lines where start < attributed.length {
                    let count = CTTypesetterSuggestLineBreak(typesetter, start, frame.width)
                    let line = CTTypesetterCreateLine(typesetter, CFRange(location: start, length: count))
                    context.textPosition = CGPoint(x: 0, y: CGFloat(index) * lineHeight + (lineHeight + font.capHeight) / 2)
                    CTLineDraw(line, context)
                    start += count
                }
                return
            }
            let line = CTLineCreateWithAttributedString(attributed)
            let width = CTLineGetTypographicBounds(line, nil, nil, nil)
            let x = centered ? (frame.width - width) / 2 : 0
            let baseline = (frame.height + font.capHeight) / 2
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
                    ViewDetailRow(id: "lines", title: "Lines", value: "\(lines)"),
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

    /// An abstract header picture: a gradient with overlapping circles, a rounded square and a
    /// diagonal band.
    private func abstractArt(_ size: CGSize, hue: Int, topCornerRadius radius: CGFloat = 0) -> CGImage? {
        let palettes: [[CGColor]] = [
            [CGColor(srgbRed: 0.35, green: 0.34, blue: 0.84, alpha: 1), CGColor(srgbRed: 0.35, green: 0.78, blue: 0.98, alpha: 1)],
            [CGColor(srgbRed: 0.20, green: 0.68, blue: 0.78, alpha: 1), CGColor(srgbRed: 0.69, green: 0.90, blue: 0.80, alpha: 1)],
            [CGColor(srgbRed: 0.55, green: 0.45, blue: 0.85, alpha: 1), CGColor(srgbRed: 0.96, green: 0.70, blue: 0.82, alpha: 1)],
            [CGColor(srgbRed: 0.10, green: 0.44, blue: 0.86, alpha: 1), CGColor(srgbRed: 0.65, green: 0.85, blue: 0.95, alpha: 1)],
        ]
        let colors = palettes[hue % palettes.count]
        return draw(size) { context in
            if radius > 0 {
                let shape = CGRect(x: 0, y: 0, width: size.width, height: size.height + radius)
                context.addPath(CGPath(roundedRect: shape, cornerWidth: radius, cornerHeight: radius, transform: nil))
                context.clip()
            }
            let gradient = CGGradient(colorsSpace: CGColorSpace(name: CGColorSpace.sRGB), colors: colors as CFArray, locations: [0, 1])!
            context.drawLinearGradient(gradient, start: .zero, end: CGPoint(x: size.width, y: size.height), options: [])
            let shift = CGFloat(hue % 3) * 0.04
            context.setFillColor(CGColor(srgbRed: 1, green: 1, blue: 1, alpha: 0.22))
            context.fillEllipse(in: CGRect(x: size.width * (0.58 + shift), y: -size.height * 0.25, width: size.height * 1.1, height: size.height * 1.1))
            context.setFillColor(CGColor(srgbRed: 1, green: 1, blue: 1, alpha: 0.16))
            context.fillEllipse(in: CGRect(x: size.width * (0.08 - shift), y: size.height * 0.45, width: size.height * 0.8, height: size.height * 0.8))
            // A tilted rounded square.
            context.saveGState()
            context.translateBy(x: size.width * 0.3, y: size.height * 0.4)
            context.rotate(by: .pi / 9)
            let side = size.height * 0.34
            context.setFillColor(CGColor(srgbRed: 1, green: 1, blue: 1, alpha: 0.35))
            context.addPath(CGPath(roundedRect: CGRect(x: -side / 2, y: -side / 2, width: side, height: side), cornerWidth: side * 0.22, cornerHeight: side * 0.22, transform: nil))
            context.fillPath()
            context.restoreGState()
            // A diagonal band.
            context.setFillColor(CGColor(srgbRed: 1, green: 1, blue: 1, alpha: 0.12))
            context.move(to: CGPoint(x: size.width * 0.5, y: size.height))
            context.addLine(to: CGPoint(x: size.width * 0.72, y: size.height))
            context.addLine(to: CGPoint(x: size.width * 0.9, y: 0))
            context.addLine(to: CGPoint(x: size.width * 0.68, y: 0))
            context.closePath()
            context.fillPath()
        }
    }

    // MARK: The screen

    func build() -> ViewSnapshotNode {
        let navigationBar = buildNavigationBar()
        let tabBar = buildTabBar()
        let content = node(
            "UIView", .controllerView, frame: CGRect(origin: .zero, size: size), subtitle: "NotesViewController",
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
                        symbol("ellipsis.circle", frame: CGRect(x: 346, y: 4, width: 40, height: 36), color: blue, pointSize: 22, className: "UIButton"),
                        symbol("square.and.pencil", frame: CGRect(x: 302, y: 4, width: 40, height: 36), color: blue, pointSize: 20, className: "UIButton"),
                    ]),
                node(
                    "_UINavigationBarLargeTitleView", frame: CGRect(x: 0, y: 44, width: 402, height: 52),
                    children: [text("Notes", frame: CGRect(x: 16, y: 4, width: 200, height: 41), size: 34, weight: .bold)]),
            ])
    }

    private func buildCollectionView() -> ViewSnapshotNode {
        // Scrolled 40 points down: the content starts above the collection view's top.
        node(
            "UICollectionView", .collection, frame: CGRect(x: 0, y: 158, width: 402, height: 633),
            subtitle: "notesCollectionView", boundsOrigin: CGPoint(x: 0, y: 40),
            children: [buildPinnedNoteCell(), sectionHeader("Recent", y: 308)] + buildRecentNotes() + [sectionHeader("Folders", y: 572), buildFolders()])
    }

    private func buildPinnedNoteCell() -> ViewSnapshotNode {
        let image = node("UIImageView", .image, frame: CGRect(x: 0, y: 0, width: 370, height: 110), subtitle: "pinned-header", image: abstractArt(CGSize(width: 370, height: 110), hue: 0, topCornerRadius: 16))
        let badge = node(
            "UIVisualEffectView", .visualEffect, frame: CGRect(x: 12, y: 12, width: 76, height: 28),
            background: CGColor(srgbRed: 1, green: 1, blue: 1, alpha: 0.72), cornerRadius: 14,
            children: [text("Pinned", frame: CGRect(x: 0, y: 0, width: 76, height: 28), size: 13, weight: .semibold, centered: true)])
        let title = text("Release checklist", frame: CGRect(x: 16, y: 120, width: 230, height: 28), size: 22, weight: .semibold)
        let preview = text("Bump the version, update the changelog.", frame: CGRect(x: 16, y: 150, width: 230, height: 40), size: 15, color: secondary, lines: 2)
        let meta = text("Edited 09:41 · 6 items", frame: CGRect(x: 16, y: 200, width: 230, height: 20), size: 13, color: secondary)
        let button = node(
            "UIButton", .button, frame: CGRect(x: 252, y: 180, width: 102, height: 36), subtitle: "Open",
            background: blue, cornerRadius: 18,
            children: [text("Open", frame: CGRect(x: 0, y: 0, width: 102, height: 36), size: 15, weight: .semibold, color: white, centered: true, className: "UIButtonLabel")])
        let content = node(
            "UIView", frame: CGRect(x: 0, y: 0, width: 370, height: 236), subtitle: "contentView", background: white,
            cornerRadius: 16, children: [image, badge, title, preview, meta, button])
        addPinnedNoteConstraints(content: content, image: image, title: title, preview: preview, button: button)
        return node("PinnedNoteCell", .view, frame: CGRect(x: 16, y: 56, width: 370, height: 236), children: [content])
    }

    /// Made-up Auto Layout for the pinned note's button and title label, in the form Tether's view
    /// probe reports it, so the Constraints sections and their drawing on the canvas show.
    private func addPinnedNoteConstraints(
        content: ViewSnapshotNode, image: ViewSnapshotNode, title: ViewSnapshotNode, preview: ViewSnapshotNode,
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
                    constraint(button, .leading, .greaterThanOrEqual, preview, .trailing, constant: 6, axis: .horizontal),
                    constraint(content, .bottom, .equal, button, .bottom, constant: 20, axis: .vertical),
                    constraint(button, .height, constant: 36, axis: .vertical),
                    constraint(button, .width, .greaterThanOrEqual, constant: 88, axis: .horizontal, affectsLayout: false),
                ]))
        add(
            title,
            ViewProbeLayout(
                translatesAutoresizingMaskIntoConstraints: false, hasAmbiguousLayout: true, intrinsicWidth: 150,
                intrinsicHeight: 28,
                constraints: [
                    constraint(title, .leading, .equal, content, .leading, constant: 16, axis: .horizontal),
                    constraint(title, .top, .equal, image, .bottom, constant: 10, axis: .vertical),
                    constraint(preview, .top, .equal, title, .bottom, constant: 2, axis: .vertical),
                ]))
    }

    private func sectionHeader(_ title: String, y: CGFloat) -> ViewSnapshotNode {
        node(
            "UICollectionReusableView", frame: CGRect(x: 16, y: y, width: 370, height: 32), subtitle: "sectionHeader",
            children: [text(title, frame: CGRect(x: 0, y: 4, width: 240, height: 26), size: 20, weight: .bold)])
    }

    private func buildRecentNotes() -> [ViewSnapshotNode] {
        let notes: [(String, String, String, CGColor)] = [
            ("checklist", "Groceries", "Milk, eggs, coffee beans", CGColor(srgbRed: 0, green: 0.478, blue: 1, alpha: 1)),
            ("lightbulb", "App ideas", "A widget for the pinned note", CGColor(srgbRed: 0.345, green: 0.337, blue: 0.839, alpha: 1)),
            ("calendar", "Team meeting", "Thu 12 Mar · 10:00", CGColor(srgbRed: 0.188, green: 0.690, blue: 0.780, alpha: 1)),
        ]
        return notes.enumerated().map { index, note in
            let y = 348 + CGFloat(index) * 72
            var content: [ViewSnapshotNode] = [
                symbol(note.0, frame: CGRect(x: 16, y: 12, width: 40, height: 40), color: white, pointSize: 18, background: note.3, cornerRadius: 10),
                text(note.1, frame: CGRect(x: 68, y: 12, width: 250, height: 21), size: 17),
                text(note.2, frame: CGRect(x: 68, y: 34, width: 250, height: 18), size: 13, color: secondary),
                symbol("chevron.right", frame: CGRect(x: 344, y: 24, width: 10, height: 16), color: CGColor(srgbRed: 0.24, green: 0.24, blue: 0.26, alpha: 0.3), pointSize: 13),
            ]
            if index < notes.count - 1 {
                content.append(node("_UISystemBackgroundSeparatorView", frame: CGRect(x: 68, y: 71.67, width: 302, height: 0.33), background: separator))
            }
            let top = index == 0
            let bottom = index == notes.count - 1
            return node(
                "UICollectionViewListCell", frame: CGRect(x: 16, y: y, width: 370, height: 72), subtitle: note.1,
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

    private func buildFolders() -> ViewSnapshotNode {
        let folders: [(String, String)] = [("Personal", "24 notes"), ("Work", "18 notes"), ("Travel", "7 notes"), ("Recipes", "12 notes")]
        return node(
            "_UICollectionViewOrthogonalScrollerEmbeddedScrollView", .scrollView,
            frame: CGRect(x: 0, y: 612, width: 402, height: 150),
            children: folders.enumerated().map { index, folder in
                node(
                    "FolderTileCell", frame: CGRect(x: 16 + CGFloat(index) * 96, y: 0, width: 82, height: 130), subtitle: folder.0,
                    children: [
                        node(
                            "UIView", frame: CGRect(x: 0, y: 0, width: 82, height: 130), subtitle: "contentView", background: white,
                            cornerRadius: 14,
                            children: [
                                node("UIImageView", .image, frame: CGRect(x: 0, y: 0, width: 82, height: 84), subtitle: folder.0.lowercased(), image: abstractArt(CGSize(width: 82, height: 84), hue: index + 1, topCornerRadius: 14)),
                                text(folder.0, frame: CGRect(x: 10, y: 90, width: 66, height: 20), size: 15, weight: .semibold),
                                text(folder.1, frame: CGRect(x: 10, y: 110, width: 66, height: 14), size: 11, color: secondary),
                            ]),
                    ])
            })
    }

    private func buildTabBar() -> ViewSnapshotNode {
        let tabs: [(String, String)] = [("note.text", "Notes"), ("folder", "Folders"), ("magnifyingglass", "Search"), ("gearshape", "Settings")]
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
                symbol("note.text", frame: CGRect(x: 171, y: 40, width: 60, height: 60), color: secondary, pointSize: 44),
                text("No Notes Yet", frame: CGRect(x: 0, y: 116, width: 402, height: 28), size: 22, weight: .bold, centered: true),
                node("UIActivityIndicatorView", .control, frame: CGRect(x: 189, y: 170, width: 24, height: 24), subtitle: "spinner"),
            ])
    }
}
