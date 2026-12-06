import AppKit
import CoreGraphics
import Foundation

@testable import TetherViewInspector

/// A made-up app screen as a device's accessibility tree reports it, with a screenshot drawn to
/// match (390 × 844 points at 2×):
///
///     Application                0,0 390×844      whole screenshot
///       NavigationBar "Notes"     0,0 390×100      containers are outlines
///         Heading "Notes"         16,52 200×36
///         Button "Add"            340,56 32×32
///       ScrollArea                0,100 390×660
///         Group "Release checklist" 16,116 358×128 picture, title and button
///           Image "Release checklist" 16,116 358×80
///           StaticText "Release checklist" 28,204 150×24
///           Button "Open"         270,206 92×30
///         Group "Groceries"        16,260 358×64
///           StaticText "Groceries" 28,270 300×20
///           StaticText "Milk, eggs…" 28,294 300×18
///         Other (no size)         200,400 0×0
///         StaticText "Footer"     16,900 200×20    below the screen
///         StaticText "Edge"       300,740 140×20   cut off by the right edge
///       TabGroup                  0,760 390×84
///         Button "Notes", "Folders", "Settings"    130 wide each
enum ElementSample {
    static let screen = CGSize(width: 390, height: 844)
    static let scale = 2.0

    static func element(_ role: String, _ label: String? = nil, _ frame: CGRect, value: String? = nil,
                        identifier: String? = nil, traits: [String] = [], children: [ScreenElement] = []) -> ScreenElement {
        ScreenElement(role: role, label: label, value: value, identifier: identifier, frame: frame, traits: traits, children: children)
    }

    static let root: ScreenElement = element(
        "Application", "Notes Demo", CGRect(origin: .zero, size: screen),
        children: [
            element(
                "NavigationBar", "Notes", CGRect(x: 0, y: 0, width: 390, height: 100),
                children: [
                    element("Heading", "Notes", CGRect(x: 16, y: 52, width: 200, height: 36), traits: ["header"]),
                    element("Button", "Add", CGRect(x: 340, y: 56, width: 32, height: 32), identifier: "new-note"),
                ]),
            element(
                "ScrollArea", nil, CGRect(x: 0, y: 100, width: 390, height: 660),
                children: [
                    element(
                        "Group", "Release checklist", CGRect(x: 16, y: 116, width: 358, height: 128),
                        children: [
                            element("Image", "Release checklist", CGRect(x: 16, y: 116, width: 358, height: 80)),
                            element("StaticText", "Release checklist", CGRect(x: 28, y: 204, width: 150, height: 24)),
                            element(
                                "Button", "Open", CGRect(x: 270, y: 206, width: 92, height: 30),
                                identifier: "open-note"),
                        ]),
                    element(
                        "Group", nil, CGRect(x: 16, y: 260, width: 358, height: 64), value: "Groceries",
                        children: [
                            element("StaticText", "Groceries", CGRect(x: 28, y: 270, width: 300, height: 20)),
                            element("StaticText", "Milk, eggs, coffee beans", CGRect(x: 28, y: 294, width: 300, height: 18)),
                        ]),
                    element("Other", nil, CGRect(x: 200, y: 400, width: 0, height: 0)),
                    element("StaticText", "Footer", CGRect(x: 16, y: 900, width: 200, height: 20)),
                    element("StaticText", "Edge", CGRect(x: 300, y: 740, width: 140, height: 20)),
                ]),
            element(
                "TabGroup", nil, CGRect(x: 0, y: 760, width: 390, height: 84),
                children: [
                    element("Button", "Notes", CGRect(x: 0, y: 760, width: 130, height: 84), traits: ["selected"]),
                    element("Button", "Folders", CGRect(x: 130, y: 760, width: 130, height: 84)),
                    element("Button", "Settings", CGRect(x: 260, y: 760, width: 130, height: 84)),
                ]),
        ])

    /// The screen the tree describes, drawn with Core Graphics.
    static let screenshot: ScreenImage = {
        let width = Int(screen.width * scale)
        let height = Int(screen.height * scale)
        let context = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
        // Top-left origin in points, as the tree's frames are.
        context.translateBy(x: 0, y: CGFloat(height))
        context.scaleBy(x: scale, y: -scale)
        let graphics = NSGraphicsContext(cgContext: context, flipped: true)
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = graphics

        func fill(_ rect: CGRect, _ color: NSColor, radius: CGFloat = 0) {
            color.setFill()
            NSBezierPath(roundedRect: rect, xRadius: radius, yRadius: radius).fill()
        }
        func text(_ string: String, _ point: CGPoint, size: CGFloat, weight: NSFont.Weight = .regular, color: NSColor = .black) {
            (string as NSString).draw(
                at: point,
                withAttributes: [.font: NSFont.systemFont(ofSize: size, weight: weight), .foregroundColor: color])
        }
        fill(CGRect(origin: .zero, size: screen), NSColor(srgbRed: 0.95, green: 0.95, blue: 0.97, alpha: 1))
        // Navigation bar.
        fill(CGRect(x: 0, y: 0, width: 390, height: 100), NSColor(srgbRed: 0.98, green: 0.98, blue: 0.99, alpha: 1))
        text("9:41", CGPoint(x: 32, y: 14), size: 15, weight: .semibold)
        text("Notes", CGPoint(x: 16, y: 50), size: 30, weight: .bold)
        fill(CGRect(x: 340, y: 56, width: 32, height: 32), NSColor.systemBlue, radius: 16)
        text("+", CGPoint(x: 349, y: 56), size: 24, weight: .medium, color: .white)
        // The pinned note card.
        fill(CGRect(x: 16, y: 116, width: 358, height: 128), .white, radius: 14)
        fill(CGRect(x: 16, y: 116, width: 358, height: 80), NSColor(srgbRed: 0.35, green: 0.5, blue: 0.85, alpha: 1), radius: 14)
        fill(CGRect(x: 300, y: 130, width: 30, height: 30), NSColor(srgbRed: 1, green: 0.93, blue: 0.7, alpha: 1), radius: 15)
        fill(CGRect(x: 16, y: 170, width: 358, height: 26), NSColor(srgbRed: 0.2, green: 0.3, blue: 0.55, alpha: 1))
        text("Release checklist", CGPoint(x: 28, y: 204), size: 18, weight: .semibold)
        fill(CGRect(x: 270, y: 206, width: 92, height: 30), .systemBlue, radius: 8)
        text("Open", CGPoint(x: 301, y: 212), size: 14, weight: .semibold, color: .white)
        // The Groceries row.
        fill(CGRect(x: 16, y: 260, width: 358, height: 64), .white, radius: 14)
        text("Groceries", CGPoint(x: 28, y: 270), size: 15, weight: .medium)
        text("Milk, eggs, coffee beans", CGPoint(x: 28, y: 294), size: 12, color: .gray)
        // The tab bar.
        fill(CGRect(x: 0, y: 760, width: 390, height: 84), NSColor(srgbRed: 0.97, green: 0.97, blue: 0.98, alpha: 1))
        for (index, name) in ["Notes", "Folders", "Settings"].enumerated() {
            let x = CGFloat(index) * 130
            let color: NSColor = index == 0 ? .systemBlue : .gray
            fill(CGRect(x: x + 53, y: 772, width: 24, height: 24), color, radius: 6)
            text(name, CGPoint(x: x + 65 - CGFloat(name.count) * 3.2, y: 800), size: 11, color: color)
        }
        NSGraphicsContext.restoreGraphicsState()
        return ScreenImage(image: context.makeImage()!, pointSize: screen, scale: scale)
    }()

    static func source(
        root: ScreenElement? = root, screenshot: ScreenImage? = screenshot,
        app: ForegroundApp? = ForegroundApp(name: "Notes Demo", bundleIdentifier: "com.example.Notes"), note: ViewSnapshotNote? = nil
    ) -> ElementSnapshotSource {
        ElementSnapshotSource(
            deviceName: "Test iPhone", note: note, elements: { root }, screenshot: { screenshot },
            foregroundApp: { app })
    }

    static func snapshot() -> ViewSnapshot {
        ElementSnapshotSource.snapshot(
            of: root, screenshot: screenshot, appName: "Notes Demo", deviceName: "Test iPhone", date: Date(timeIntervalSince1970: 0)
        ).0
    }
}
