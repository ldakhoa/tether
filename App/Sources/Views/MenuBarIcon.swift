import AppKit

/// The menu bar item's glyph: a puppeteer (an agent bot above a marionette bar, a phone hanging
/// from its strings with raised arms) as a one-colour line drawing. It is a template image, so
/// the menu bar tints it for light and dark menu bars and when the menu is open.
enum MenuBarIcon {
    /// The glyph's size in points, about the height of the system's menu bar items.
    static let size = NSSize(width: 20, height: 18)

    /// The glyph, crossed out with a slash when `slashed` (the MCP server failed to start).
    static func image(slashed: Bool, nightly: Bool = false) -> NSImage {
        let canvas = nightly ? NSSize(width: 26, height: size.height) : size
        let image = NSImage(size: canvas, flipped: true) { rect in
            guard let context = NSGraphicsContext.current?.cgContext else { return false }
            draw(in: context, rect: CGRect(origin: rect.origin, size: size), slashed: slashed)
            if nightly {
                context.saveGState()
                context.setFillColor(.black)
                context.fillEllipse(in: CGRect(x: 19, y: 0.5, width: 6.5, height: 6.5))
                clearing(context) {
                    context.fillEllipse(in: CGRect(x: 21.2, y: -0.5, width: 5.7, height: 5.7))
                }
                context.restoreGState()
            }
            return true
        }
        image.isTemplate = true
        return image
    }

    /// Draws the glyph in black, filling `rect` of a context whose y axis points down.
    static func draw(in context: CGContext, rect: CGRect, slashed: Bool) {
        context.saveGState()
        defer { context.restoreGState() }
        context.translateBy(x: rect.minX, y: rect.minY)
        context.scaleBy(x: rect.width / size.width, y: rect.height / size.height)
        // The cut-outs (the bot's eyes, the gap around the slash) clear only this layer, never
        // what the image is drawn over.
        context.beginTransparencyLayer(auxiliaryInfo: nil)
        defer { context.endTransparencyLayer() }
        context.setLineCap(.round)
        context.setLineJoin(.round)
        context.setStrokeColor(.black)
        context.setFillColor(.black)
        drawPuppeteer(context)
        if slashed { drawSlash(context) }
    }

    // MARK: - Drawing (points, y down, on the 20 x 18 canvas)

    private static let centreX: CGFloat = 10
    private static let barY: CGFloat = 5.7
    private static let barEnds: (left: CGFloat, right: CGFloat) = (2.6, 17.4)
    private static let pip = CGRect(x: 6.3, y: 8.1, width: 7.4, height: 9.3)

    private static func drawPuppeteer(_ context: CGContext) {
        // The bot's head with happy closed eyes cut out of it.
        let head = CGRect(x: centreX - 3.6, y: 0.3, width: 7.2, height: 4.3)
        context.addPath(CGPath(roundedRect: head, cornerWidth: 1.6, cornerHeight: 1.6, transform: nil))
        context.fillPath()
        clearing(context) {
            context.setLineWidth(0.85)
            for side: CGFloat in [-1, 1] {
                let x = centreX + side * 1.5
                context.move(to: CGPoint(x: x - 0.75, y: 2.85))
                context.addQuadCurve(to: CGPoint(x: x + 0.75, y: 2.85), control: CGPoint(x: x, y: 1.6))
            }
            context.strokePath()
        }

        // The marionette bar it holds.
        context.setLineWidth(1.5)
        context.move(to: CGPoint(x: barEnds.left, y: barY))
        context.addLine(to: CGPoint(x: barEnds.right, y: barY))
        context.strokePath()

        // Strings from the bar's ends to Pip's hands and from its middle to Pip's head.
        let hands = [CGPoint(x: barEnds.left + 0.9, y: pip.minY + 0.6), CGPoint(x: barEnds.right - 0.9, y: pip.minY + 0.6)]
        context.setLineWidth(0.6)
        context.move(to: CGPoint(x: barEnds.left + 0.7, y: barY + 0.75))
        context.addLine(to: hands[0])
        context.move(to: CGPoint(x: barEnds.right - 0.7, y: barY + 0.75))
        context.addLine(to: hands[1])
        context.move(to: CGPoint(x: centreX, y: barY + 0.75))
        context.addLine(to: CGPoint(x: centreX, y: pip.minY))
        context.strokePath()

        // Raised arms, from the middle of Pip's sides up to the strings, with a knot at each hand.
        context.setLineWidth(1.25)
        for (side, hand) in zip([CGFloat(-1), 1], hands) {
            let shoulder = CGPoint(x: centreX + side * (pip.width / 2 - 0.4), y: pip.minY + pip.height * 0.46)
            context.move(to: shoulder)
            context.addQuadCurve(to: hand, control: CGPoint(x: hand.x + side * 0.2, y: shoulder.y + 0.3))
        }
        context.strokePath()
        for hand in hands {
            context.fillEllipse(in: CGRect(x: hand.x - 0.85, y: hand.y - 0.85, width: 1.7, height: 1.7))
        }

        // Pip: an empty screen over the arms' roots, its outline and its face.
        clearing(context) {
            context.addPath(CGPath(roundedRect: pip, cornerWidth: 2.2, cornerHeight: 2.2, transform: nil))
            context.fillPath()
        }
        context.setLineWidth(1.25)
        let outline = pip.insetBy(dx: 0.625, dy: 0.625)
        context.addPath(CGPath(roundedRect: outline, cornerWidth: 1.9, cornerHeight: 1.9, transform: nil))
        context.strokePath()
        let faceY = pip.minY + pip.height * 0.44
        for side: CGFloat in [-1, 1] {
            context.fillEllipse(in: CGRect(x: centreX + side * 1.45 - 0.8, y: faceY - 0.8, width: 1.6, height: 1.6))
        }
        let mouthY = faceY + 1.75
        context.setLineWidth(0.8)
        context.move(to: CGPoint(x: centreX - 0.85, y: mouthY))
        context.addQuadCurve(to: CGPoint(x: centreX + 0.85, y: mouthY), control: CGPoint(x: centreX, y: mouthY + 1))
        context.strokePath()
    }

    /// A slash from the top left to the bottom right, with a gap cut along its upper side, as in
    /// the system's crossed-out symbols.
    private static func drawSlash(_ context: CGContext) {
        let start = CGPoint(x: 2.5, y: 1), end = CGPoint(x: 17.5, y: 17)
        // The unit normal pointing up and to the right of the slash.
        let length = hypot(end.x - start.x, end.y - start.y)
        let normal = CGPoint(x: (end.y - start.y) / length, y: -(end.x - start.x) / length)
        let shift: CGFloat = 0.8
        clearing(context) {
            context.setLineWidth(2.4)
            context.move(to: CGPoint(x: start.x + normal.x * shift, y: start.y + normal.y * shift))
            context.addLine(to: CGPoint(x: end.x + normal.x * shift, y: end.y + normal.y * shift))
            context.strokePath()
        }
        context.setLineWidth(1.4)
        context.move(to: start)
        context.addLine(to: end)
        context.strokePath()
    }

    private static func clearing(_ context: CGContext, _ draw: () -> Void) {
        context.setBlendMode(.clear)
        draw()
        context.setBlendMode(.normal)
    }
}
