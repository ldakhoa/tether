// make-icon.swift
//
// Draws Tether's app icon: a white goat peeking over the bottom edge of a blue tile that is ruled
// like a technical drawing (a grid, the circles its horns follow, a dimension between the horn
// tips). Everything is a plain CoreGraphics path: no SF Symbols, no font glyphs, no bitmap inputs.
//
// Usage (from anywhere):
//   swift Tools/make-icon.swift [output-directory]
//       Writes the ten macOS PNGs of AppIcon.appiconset (icon_16x16.png ... icon_512x512@2x.png).
//       With no directory they go into App/Resources/Assets.xcassets/AppIcon.appiconset, the
//       iOS variant (1024, full-bleed, opaque) goes to Design/AppIcon/AppIcon-iOS-1024.png and
//       into the iOS app's asset catalog, and the 64 px icon becomes the browser page's tab icon
//       (Packages/TetherRemote/Web/src/favicon.png).
//   swift Tools/make-icon.swift --nightly
//       Writes the purple macOS variant to AppIconNightly.appiconset.
//   swift Tools/make-icon.swift --empty-state [asset-catalog]
//       Writes the image sets the main window shows when no device is selected (a small agent bot
//       holding a marionette bar over an empty outline, in warm storybook colours) into
//       App/Resources/Assets.xcassets.
//
// macOS geometry: an 824 pt continuous-corner tile centred on a 1024 canvas, soft drop shadow,
// transparent edges. At 32 px and below a simplified drawing is used: no grid or construction
// lines, thicker horns, larger eyes.

import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

// MARK: - Colour helpers

let cs = CGColorSpace(name: CGColorSpace.sRGB)!

func rgb(_ hex: UInt32, _ alpha: CGFloat = 1) -> CGColor {
    CGColor(colorSpace: cs, components: [
        CGFloat((hex >> 16) & 0xFF) / 255,
        CGFloat((hex >> 8) & 0xFF) / 255,
        CGFloat(hex & 0xFF) / 255,
        alpha,
    ])!
}

func makeGradient(_ colors: [CGColor], _ locations: [CGFloat]? = nil) -> CGGradient {
    CGGradient(colorsSpace: cs, colors: colors as CFArray, locations: locations)!
}

func P(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: x, y: y) }

/// Warm cocoa ink (never black), for the empty-state drawing.
let ink = rgb(0x5A3E33)
let stretch: CGGradientDrawingOptions = [.drawsBeforeStartLocation, .drawsAfterEndLocation]

// MARK: - Geometry

/// Rounded rectangle with Apple-style continuous (squircle) corners.
func squircle(_ r: CGRect, radius: CGFloat, smoothing s: CGFloat = 0.6) -> CGPath {
    let R = min(radius, min(r.width, r.height) / 2 / (1 + s))
    let p = (1 + s) * R
    let arcMeasure = (CGFloat.pi / 2) * (1 - s)
    let L = sin(arcMeasure / 2) * R * CGFloat(2).squareRoot()
    let alpha = (CGFloat.pi / 2 - arcMeasure) / 2
    let p3p4 = R * tan(alpha / 2)
    let beta = (CGFloat.pi / 4) * s
    let c = p3p4 * cos(beta)
    let d = c * tan(beta)
    let b = (p - L - c - d) / 3
    let a = 2 * b
    let k = CGFloat(4.0 / 3.0) * tan(arcMeasure / 4)

    let starts = [
        CGPoint(x: r.maxX - p, y: r.minY),
        CGPoint(x: r.maxX, y: r.maxY - p),
        CGPoint(x: r.minX + p, y: r.maxY),
        CGPoint(x: r.minX, y: r.minY + p),
    ]
    func rot(_ x: CGFloat, _ y: CGFloat, _ times: Int) -> CGPoint {
        var v = CGPoint(x: x, y: y)
        for _ in 0..<times { v = CGPoint(x: -v.y, y: v.x) }
        return v
    }
    func add(_ p: CGPoint, _ v: CGPoint, _ f: CGFloat = 1) -> CGPoint {
        CGPoint(x: p.x + v.x * f, y: p.y + v.y * f)
    }
    func unit(_ v: CGPoint) -> CGPoint {
        let l = (v.x * v.x + v.y * v.y).squareRoot()
        return CGPoint(x: v.x / l, y: v.y / l)
    }

    let path = CGMutablePath()
    path.move(to: starts[0])
    for i in 0..<4 {
        let s0 = starts[i]
        path.addLine(to: s0)
        let e1 = add(s0, rot(a + b + c, d, i))
        path.addCurve(to: e1, control1: add(s0, rot(a, 0, i)), control2: add(s0, rot(a + b, 0, i)))
        let e2 = add(e1, rot(L, L, i))
        let t0 = unit(rot(c, d, i))
        let t1 = unit(rot(d, c, i))
        path.addCurve(to: e2, control1: add(e1, t0, k * R), control2: add(e2, t1, -k * R))
        let e3 = add(e2, rot(d, a + b + c, i))
        path.addCurve(to: e3, control1: add(e2, rot(d, c, i)), control2: add(e2, rot(d, b + c, i)))
    }
    path.closeSubpath()
    return path
}

func ellipse(_ cx: CGFloat, _ cy: CGFloat, _ rx: CGFloat, _ ry: CGFloat) -> CGPath {
    CGPath(ellipseIn: CGRect(x: cx - rx, y: cy - ry, width: rx * 2, height: ry * 2), transform: nil)
}

func roundRect(_ r: CGRect, _ radius: CGFloat) -> CGPath {
    let rr = min(radius, min(r.width, r.height) / 2)
    return CGPath(roundedRect: r, cornerWidth: rr, cornerHeight: rr, transform: nil)
}

func heartPath(center: CGPoint, size s: CGFloat) -> CGPath {
    let p = CGMutablePath()
    let x = center.x, y = center.y
    p.move(to: P(x, y + s * 0.46))
    p.addCurve(to: P(x - s * 0.56, y - s * 0.08), control1: P(x - s * 0.14, y + s * 0.34), control2: P(x - s * 0.56, y + s * 0.16))
    p.addCurve(to: P(x, y - s * 0.24), control1: P(x - s * 0.56, y - s * 0.44), control2: P(x - s * 0.14, y - s * 0.50))
    p.addCurve(to: P(x + s * 0.56, y - s * 0.08), control1: P(x + s * 0.14, y - s * 0.50), control2: P(x + s * 0.56, y - s * 0.44))
    p.addCurve(to: P(x, y + s * 0.46), control1: P(x + s * 0.56, y + s * 0.16), control2: P(x + s * 0.14, y + s * 0.34))
    p.closeSubpath()
    return p
}

// MARK: - Painter

/// Wraps a context whose user space is the 1000-unit tile (y down). `px` is device pixels per
/// unit, needed because CoreGraphics shadows ignore the CTM scale.
struct Painter {
    let ctx: CGContext
    let px: CGFloat
    let simple: Bool  // 32 px and below
    let tiny: Bool    // 16 px

    /// Fills `path` with a gradient running from `start` to `end`.
    func linear(_ path: CGPath, _ colors: [UInt32], _ start: CGPoint, _ end: CGPoint, _ locations: [CGFloat]? = nil, alpha: CGFloat = 1) {
        ctx.saveGState()
        ctx.addPath(path)
        ctx.clip()
        ctx.drawLinearGradient(makeGradient(colors.map { rgb($0, alpha) }, locations), start: start, end: end, options: stretch)
        ctx.restoreGState()
    }

    func fill(_ path: CGPath, _ color: CGColor) {
        ctx.saveGState()
        ctx.addPath(path)
        ctx.setFillColor(color)
        ctx.fillPath()
        ctx.restoreGState()
    }

    func radial(_ c: CGPoint, _ r: CGFloat, _ hex: UInt32, _ a: CGFloat) {
        ctx.drawRadialGradient(makeGradient([rgb(hex, a), rgb(hex, 0)]), startCenter: c, startRadius: 0,
                               endCenter: c, endRadius: r, options: [])
    }

    /// Radial wash confined to `path`.
    func wash(_ path: CGPath, _ c: CGPoint, _ r: CGFloat, _ hex: UInt32, _ a: CGFloat) {
        ctx.saveGState()
        ctx.addPath(path)
        ctx.clip()
        radial(c, r, hex, a)
        ctx.restoreGState()
    }

    func stroke(_ path: CGPath, _ width: CGFloat, _ color: CGColor = ink) {
        ctx.saveGState()
        ctx.addPath(path)
        ctx.setStrokeColor(color)
        ctx.setLineWidth(width)
        ctx.setLineCap(.round)
        ctx.setLineJoin(.round)
        ctx.strokePath()
        ctx.restoreGState()
    }

    /// A plump limb or cable: an ink outline around a coloured core, with round caps.
    func tube(_ path: CGPath, core: CGFloat, lw: CGFloat, _ color: UInt32, highlight: UInt32? = nil) {
        stroke(path, core + lw * 2, ink)
        stroke(path, core, rgb(color))
        if let highlight, !simple {
            ctx.saveGState()
            ctx.translateBy(x: -core * 0.12, y: -core * 0.16)
            stroke(path, core * 0.28, rgb(highlight, 0.75))
            ctx.restoreGState()
        }
    }

    /// Runs `body` inside a transparency layer that casts one soft shadow.
    func shadowGroup(dx: CGFloat = 0, dy: CGFloat, blur: CGFloat, _ color: CGColor, _ body: () -> Void) {
        ctx.saveGState()
        ctx.setShadow(offset: CGSize(width: dx * px, height: -dy * px), blur: blur * px, color: color)
        ctx.beginTransparencyLayer(auxiliaryInfo: nil)
        ctx.setShadow(offset: .zero, blur: 0, color: nil)
        body()
        ctx.endTransparencyLayer()
        ctx.restoreGState()
    }

    func local(_ origin: CGPoint, rotate deg: CGFloat = 0, scale: CGFloat = 1, _ body: () -> Void) {
        ctx.saveGState()
        ctx.translateBy(x: origin.x, y: origin.y)
        ctx.rotate(by: deg * .pi / 180)
        ctx.scaleBy(x: scale, y: scale)
        body()
        ctx.restoreGState()
    }

    func glint(_ c: CGPoint, _ w: CGFloat, _ h: CGFloat, angle: CGFloat, _ a: CGFloat = 0.85) {
        local(c, rotate: angle) {
            fill(ellipse(0, 0, w / 2, h / 2), rgb(0xFFFFFF, a))
        }
    }
}

// MARK: - The goat (tile space 1000 x 1000, y down)

/// Colours of a soft, smooth solid: its lit side, its body and its shaded side, and the tint of
/// the shadow along its lower right edge.
struct Coat {
    var light: UInt32, mid: UInt32, dark: UInt32, shade: UInt32
}

let whiteCoat = Coat(light: 0xFFFFFF, mid: 0xF1F5FF, dark: 0xC3D2F7, shade: 0x2B4FC0)
let eyeNavy: UInt32 = 0x0A1A5C
/// The shadows parts cast on the blue tile and on the white coat.
let tileShadow = rgb(0x04218F, 0.5)
let coatShadow = rgb(0x2B4FC0, 0.4)

/// Where the middle of the goat's head meets the bottom edge of the tile, and how far the goat
/// leans, in degrees. Everything about the goat is drawn in "goat space": this point is the
/// origin, y still points down, and the lean is already applied.
let goatOrigin = P(585, 1000)
let goatLean: CGFloat = -7.45

/// Fills `path` as a soft solid lit from the upper left: a gradient body, a shaded band inside
/// its lower right edge, a lit band inside its upper left edge and a broad highlight.
func drawSoftSolid(_ p: Painter, _ path: CGPath, _ coat: Coat) {
    let ctx = p.ctx
    let box = path.boundingBoxOfPath
    let k = min(box.width, box.height)
    ctx.saveGState()
    ctx.addPath(path)
    ctx.clip()
    ctx.drawLinearGradient(makeGradient([rgb(coat.light), rgb(coat.mid), rgb(coat.dark)], [0, 0.45, 1]),
                           start: P(box.minX + box.width * 0.25, box.minY), end: P(box.maxX - box.width * 0.2, box.maxY),
                           options: [])
    // Everything outside the shape: filled under the clip it paints nothing itself, but its
    // shadow falls inward across the edge.
    let outside = CGMutablePath()
    outside.addRect(box.insetBy(dx: -300, dy: -300))
    outside.addPath(path)
    let bands: [(dx: CGFloat, dy: CGFloat, blur: CGFloat, color: UInt32, alpha: CGFloat)] = [
        (-0.05, 0.08, 0.16, coat.shade, 0.55),
        (0.03, -0.04, 0.07, 0xFFFFFF, 0.55),
    ]
    for band in bands {
        ctx.saveGState()
        ctx.setShadow(offset: CGSize(width: k * band.dx * p.px, height: k * band.dy * p.px), blur: k * band.blur * p.px,
                      color: rgb(band.color, band.alpha))
        ctx.addPath(outside)
        ctx.setFillColor(rgb(band.color))
        ctx.fillPath(using: .evenOdd)
        ctx.restoreGState()
    }
    p.radial(P(box.minX + box.width * 0.30, box.minY + box.height * 0.22), k * 0.42, 0xFFFFFF, 0.38)
    ctx.restoreGState()
}

/// An egg, a little wider toward the bottom.
func eggPath(cx: CGFloat, top: CGFloat, w: CGFloat, h: CGFloat) -> CGPath {
    let p = CGMutablePath()
    let l = cx - w / 2, r = cx + w / 2, b = top + h
    p.move(to: P(cx, top))
    p.addCurve(to: P(r, top + h * 0.56), control1: P(cx + w * 0.36, top), control2: P(r, top + h * 0.24))
    p.addCurve(to: P(cx, b), control1: P(r, top + h * 0.86), control2: P(cx + w * 0.34, b))
    p.addCurve(to: P(l, top + h * 0.56), control1: P(cx - w * 0.34, b), control2: P(l, top + h * 0.86))
    p.addCurve(to: P(cx, top), control1: P(l, top + h * 0.24), control2: P(cx - w * 0.36, top))
    p.closeSubpath()
    return p
}

typealias Bezier = (CGPoint, CGPoint, CGPoint, CGPoint)

func point(on b: Bezier, at t: CGFloat) -> CGPoint {
    let u = 1 - t
    let c0 = u * u * u, c1 = 3 * u * u * t, c2 = 3 * u * t * t, c3 = t * t * t
    return P(c0 * b.0.x + c1 * b.1.x + c2 * b.2.x + c3 * b.3.x, c0 * b.0.y + c1 * b.1.y + c2 * b.2.y + c3 * b.3.y)
}

/// A strip along `curve` that narrows from `w0` wide to `w1` wide and ends in a round tip.
func taperedPath(_ curve: Bezier, from w0: CGFloat, to w1: CGFloat) -> CGPath {
    var left: [CGPoint] = [], right: [CGPoint] = []
    let steps = 40
    for i in 0...steps {
        let t = CGFloat(i) / CGFloat(steps)
        let c = point(on: curve, at: t)
        let ahead = point(on: curve, at: min(1, t + 0.01)), behind = point(on: curve, at: max(0, t - 0.01))
        let d = hypot(ahead.x - behind.x, ahead.y - behind.y)
        let nx = -(ahead.y - behind.y) / d, ny = (ahead.x - behind.x) / d
        let half = (w0 + (w1 - w0) * t) / 2
        left.append(P(c.x + nx * half, c.y + ny * half))
        right.append(P(c.x - nx * half, c.y - ny * half))
    }
    // The tip: half a circle from the end of the left edge, round the front, to the right edge.
    let tip = curve.3, before = point(on: curve, at: 0.99)
    let start = atan2(left[steps].y - tip.y, left[steps].x - tip.x)
    var quarter = atan2(tip.y - before.y, tip.x - before.x) - start
    while quarter > .pi { quarter -= 2 * .pi }
    while quarter < -.pi { quarter += 2 * .pi }
    let cap = (1..<12).map { i -> CGPoint in
        let a = start + 2 * quarter * CGFloat(i) / 12
        return P(tip.x + cos(a) * w1 / 2, tip.y + sin(a) * w1 / 2)
    }
    let path = CGMutablePath()
    path.addLines(between: left + cap + right.reversed())
    path.closeSubpath()
    return path
}

/// The circle through three points.
func circumcircle(_ a: CGPoint, _ b: CGPoint, _ c: CGPoint) -> (center: CGPoint, radius: CGFloat) {
    let d = 2 * (a.x * (b.y - c.y) + b.x * (c.y - a.y) + c.x * (a.y - b.y))
    let aa = a.x * a.x + a.y * a.y, bb = b.x * b.x + b.y * b.y, cc = c.x * c.x + c.y * c.y
    let center = P((aa * (b.y - c.y) + bb * (c.y - a.y) + cc * (a.y - b.y)) / d,
                   (aa * (c.x - b.x) + bb * (a.x - c.x) + cc * (b.x - a.x)) / d)
    return (center, hypot(a.x - center.x, a.y - center.y))
}

/// The centre line of a horn in goat space, from the head to the tip; `side` is -1 for the left.
/// The `short` horn is the 16 px drawing's: it is as thick as two pixels there, so it stops sooner
/// to stay clear of the tile's corners.
func hornCurve(_ side: CGFloat, short: Bool = false) -> Bezier {
    short
        ? (P(side * 150, -420), P(side * 160, -600), P(side * 230, -720), P(side * 330, -730))
        : (P(side * 135, -420), P(side * 150, -640), P(side * 255, -800), P(side * 395, -790))
}

/// The circle a horn roughly follows, which the construction lines draw in full.
func hornCircle(_ side: CGFloat) -> (center: CGPoint, radius: CGFloat) {
    let curve = hornCurve(side)
    return circumcircle(point(on: curve, at: 0.05), point(on: curve, at: 0.5), point(on: curve, at: 0.95))
}

func drawHorn(_ p: Painter, side: CGFloat) {
    let curve = hornCurve(side, short: p.tiny)
    let w0: CGFloat = p.tiny ? 200 : p.simple ? 176 : 128
    let w1: CGFloat = p.tiny ? 110 : p.simple ? 66 : 30
    let shape = taperedPath(curve, from: w0, to: w1)
    let box = shape.boundingBoxOfPath
    p.linear(shape, [0xFFF1CF, 0xFFD27F, 0xF0A94B], P(box.minX, box.minY), P(box.maxX, box.maxY), [0, 0.5, 1])
    guard !p.simple else { return }
    // Growth rings, bowed toward the tip.
    let rings = CGMutablePath()
    for t: CGFloat in [0.26, 0.4, 0.54, 0.67, 0.79] {
        let c = point(on: curve, at: t), ahead = point(on: curve, at: t + 0.01)
        let d = hypot(ahead.x - c.x, ahead.y - c.y)
        let tx = (ahead.x - c.x) / d, ty = (ahead.y - c.y) / d
        let half = (w0 + (w1 - w0) * t) / 2 + 6
        rings.move(to: P(c.x - ty * half, c.y + tx * half))
        rings.addQuadCurve(to: P(c.x + ty * half, c.y - tx * half), control: P(c.x + tx * half * 0.5, c.y + ty * half * 0.5))
    }
    p.ctx.saveGState()
    p.ctx.addPath(shape)
    p.ctx.clip()
    p.stroke(rings, 6.4, rgb(0xC97A1E, 0.42))
    p.ctx.restoreGState()
}

func drawEar(_ p: Painter, side: CGFloat) {
    p.local(P(side * 380, -292), rotate: side * 28.6) {
        p.linear(ellipse(0, 0, 138, 62), [0xFFFFFF, 0xE6EDFF, 0xB4C6F5], P(0, -62), P(0, 62))
        if !p.simple { p.fill(ellipse(16.5, 6.2, 83, 31), rgb(0xFFA9C4, 0.8)) }
    }
}

/// The goat in goat space: horns and ears behind the head, a tuft of curls between the horns,
/// eyes and blush. The head runs on below the tile's edge, so the goat seems to peek over it.
/// The simplified drawings keep what still reads in a few pixels: at 32 px the horns, the ears,
/// one curl and the eyes; at 16 px only the horns and the eyes.
func drawGoat(_ p: Painter) {
    p.shadowGroup(dy: 12, blur: 24, tileShadow) {
        for side: CGFloat in [-1, 1] {
            drawHorn(p, side: side)
            if !p.tiny { drawEar(p, side: side) }
        }
    }
    p.shadowGroup(dy: 12, blur: 24, tileShadow) {
        drawSoftSolid(p, eggPath(cx: 0, top: -500, w: 740, h: 800), whiteCoat)
    }
    if !p.tiny {
        p.shadowGroup(dx: 2, dy: 7, blur: 12, coatShadow) {
            let curls: [(x: CGFloat, y: CGFloat, rx: CGFloat, ry: CGFloat)] = p.simple
                ? [(0, -498, 86, 62)]
                : [(-50, -472.5, 57.5, 47.5), (47.5, -477.5, 60, 50), (0, -500, 62.5, 52.5)]
            for curl in curls {
                drawSoftSolid(p, ellipse(curl.x, curl.y, curl.rx, curl.ry), whiteCoat)
            }
        }
    }
    let eye: (x: CGFloat, y: CGFloat, rx: CGFloat, ry: CGFloat) =
        p.tiny ? (168, -205, 84, 96) : p.simple ? (158, -186, 62, 74) : (152, -178, 49, 60)
    for side: CGFloat in [-1, 1] {
        let cx = side * eye.x
        if !p.simple { p.radial(P(side * 266, -92), 74, 0xFF7FA8, 0.55) }
        p.fill(ellipse(cx, eye.y, eye.rx, eye.ry), rgb(eyeNavy))
        if !p.simple {
            p.fill(ellipse(cx - eye.rx * 0.26, eye.y - eye.ry * 0.32, eye.rx * 0.38, eye.ry * 0.34), rgb(0xFFFFFF, 0.97))
            p.fill(ellipse(cx + eye.rx * 0.34, eye.y + eye.ry * 0.40, eye.rx * 0.16, eye.ry * 0.15), rgb(0xFFFFFF, 0.85))
        }
    }
}

/// The blue or violet tile, ruled with a drawing grid except at the smallest sizes.
func drawTile(_ p: Painter) {
    let ctx = p.ctx
    ctx.saveGState()
    ctx.clip(to: CGRect(x: 0, y: 0, width: 1000, height: 1000))
    let colors = nightly ? [rgb(0xA36AFD), rgb(0x7034E4), rgb(0x32219F)]
                         : [rgb(0x3F82FF), rgb(0x105BFF), rgb(0x0A3FD2)]
    ctx.drawLinearGradient(makeGradient(colors, [0, 0.5, 1]),
                           start: P(0, 0), end: P(0, 1000), options: [])
    p.radial(P(280, 80), 760, nightly ? 0xE2ADFF : 0x8DB6FF, 0.55)
    if !p.simple {
        let rulings: [(step: Int, alpha: CGFloat, width: CGFloat)] = [(50, 0.11, 2), (250, 0.24, 3)]
        for ruling in rulings {
            let lines = CGMutablePath()
            for v in stride(from: ruling.step, to: 1000, by: ruling.step) {
                lines.move(to: P(CGFloat(v), 0)); lines.addLine(to: P(CGFloat(v), 1000))
                lines.move(to: P(0, CGFloat(v))); lines.addLine(to: P(1000, CGFloat(v)))
            }
            ctx.addPath(lines)
            ctx.setStrokeColor(rgb(0xFFFFFF, ruling.alpha))
            ctx.setLineWidth(ruling.width)
            ctx.strokePath()
        }
    }
    ctx.restoreGState()
}

/// The lines a draughtsman would leave, in goat space behind the goat: the circles the horns and
/// the head follow, the head's centre line, and a dimension between the horn tips.
func drawConstructionLines(_ p: Painter) {
    let ctx = p.ctx
    let line = rgb(0xE3EEFF, 0.62)
    ctx.saveGState()
    ctx.setStrokeColor(line)
    ctx.setFillColor(line)
    ctx.setLineWidth(4)
    ctx.setLineCap(.round)

    ctx.setLineDash(phase: 0, lengths: [18, 14])
    for side: CGFloat in [-1, 1] {
        let circle = hornCircle(side)
        ctx.addPath(ellipse(circle.center.x, circle.center.y, circle.radius, circle.radius))
    }
    ctx.addPath(ellipse(0, -120, 430, 430))
    ctx.strokePath()

    ctx.setLineDash(phase: 0, lengths: [40, 12, 6, 12])
    ctx.move(to: P(0, -1100)); ctx.addLine(to: P(0, -560))
    ctx.strokePath()

    ctx.setLineDash(phase: 0, lengths: [])
    let tipX = hornCurve(1).3.x, tipY = hornCurve(1).3.y
    let dimensionY = tipY - 78
    for side: CGFloat in [-1, 1] {
        // Extension line up from the tip, the arrowhead on the dimension line, and a cross at
        // the centre of the horn's circle.
        ctx.move(to: P(side * tipX, tipY - 22)); ctx.addLine(to: P(side * tipX, dimensionY - 22))
        let center = hornCircle(side).center
        ctx.move(to: P(center.x - 16, center.y)); ctx.addLine(to: P(center.x + 16, center.y))
        ctx.move(to: P(center.x, center.y - 16)); ctx.addLine(to: P(center.x, center.y + 16))
    }
    ctx.move(to: P(-tipX + 15, dimensionY)); ctx.addLine(to: P(tipX - 15, dimensionY))
    ctx.strokePath()
    for side: CGFloat in [-1, 1] {
        ctx.move(to: P(side * tipX, dimensionY))
        ctx.addLine(to: P(side * (tipX - 28), dimensionY - 12))
        ctx.addLine(to: P(side * (tipX - 28), dimensionY + 12))
        ctx.closePath()
    }
    ctx.fillPath()
    ctx.restoreGState()
}

func drawArtwork(_ p: Painter) {
    drawTile(p)
    // The simplified drawings also enlarge the goat, and the 16 px one moves it toward the
    // middle, so its eyes and horns each cover whole pixels.
    let origin = p.tiny ? P(goatOrigin.x - 25, goatOrigin.y) : goatOrigin
    p.local(origin, rotate: goatLean, scale: p.tiny ? 1.12 : p.simple ? 1.04 : 1) {
        if !p.simple { drawConstructionLines(p) }
        drawGoat(p)
    }
}

// MARK: - The agent bot (empty state)

/// The little agent bot, centred at the origin.
func drawBot(_ p: Painter, lw: CGFloat) {
    // Antenna with a heart bulb.
    let stalk = CGMutablePath()
    stalk.move(to: P(0, -96))
    stalk.addQuadCurve(to: P(10, -150), control: P(-8, -124))
    p.tube(stalk, core: 10, lw: lw * 0.8, 0xF6E4D2)
    let bulb = heartPath(center: P(12, -164), size: 50)
    p.linear(bulb, [0xFFA89C, 0xE6705E], P(0, -190), P(0, -140))
    p.stroke(bulb, lw * 0.9)
    p.glint(P(2, -172), 7, 12, angle: -30, 0.8)
    // Ear bolts.
    for side: CGFloat in [-1, 1] {
        let bolt = roundRect(CGRect(x: side * 150 - 22, y: -32, width: 44, height: 64), 20)
        p.linear(bolt, [0xFFF4C2, 0xF0B04E], P(0, -32), P(0, 32))
        p.stroke(bolt, lw)
    }
    // Head.
    let head = squircle(CGRect(x: -142, y: -102, width: 284, height: 200), radius: 92)
    p.linear(head, [0xFFFFFF, 0xFFF5EA, 0xEED8C6], P(0, -102), P(0, 98), [0, 0.55, 1])
    p.wash(head, P(-60, -70), 140, 0xFFFFFF, 0.6)
    p.wash(head, P(0, 140), 180, 0xC08A68, 0.18)
    p.stroke(head, lw)
    // Visor.
    let visor = squircle(CGRect(x: -102, y: -62, width: 204, height: 122), radius: 54)
    p.linear(visor, [0x7E92C9, 0x5C6FA8, 0x4E5E93], P(0, -62), P(0, 60), [0, 0.6, 1])
    p.wash(visor, P(-40, -40), 110, 0xB9C8F2, 0.55)
    p.stroke(visor, lw * 0.85)
    // Happy glowing eyes.
    let eyes = CGMutablePath()
    for side: CGFloat in [-1, 1] {
        eyes.move(to: P(side * 44 - 22, 4))
        eyes.addQuadCurve(to: P(side * 44 + 22, 4), control: P(side * 44, -28))
    }
    p.stroke(eyes, 12, rgb(0x9DF0C4))
    let smile = CGMutablePath()
    smile.move(to: P(-14, 26)); smile.addQuadCurve(to: P(14, 26), control: P(0, 40))
    p.stroke(smile, 8, rgb(0x9DF0C4, 0.9))
    p.glint(P(-62, -36), 14, 30, angle: 40, 0.55)
    for side: CGFloat in [-1, 1] {
        p.radial(P(side * 112, 62), 30, 0xF59B9B, 0.65)
    }
}

let warmShadow = rgb(0x6B4423, 0.24)

// MARK: - Empty state (the puppeteer waiting for a device)

/// The two images the main window stacks when no device is selected. `rig` is the agent bot
/// holding the marionette bar; `slot` is the dashed outline where a phone would hang, in a warm
/// grey that reads on light and dark windows alike. The loose strings and the sparkles are not
/// in either image: the app draws them itself so they can move (`ConnectIllustration`, which
/// repeats the bar and sparkle positions used here).
enum EmptyStateLayer: String, CaseIterable {
    case rig = "EmptyStateRig"
    case slot = "EmptyStateSlot"
}

/// The part of the 1000-unit tile the empty state occupies, and its size in points.
let emptyStateBounds = CGRect(x: 150, y: 20, width: 700, height: 880)
let emptyStatePoints = CGSize(width: 240, height: 302)

func drawEmptyState(_ p: Painter, layer: EmptyStateLayer) {
    let barY: CGFloat = 330, barL: CGFloat = 300, barR: CGFloat = 700
    let slotC = P(500, 672), slotW: CGFloat = 300, slotH: CGFloat = 420
    let slotGrey: UInt32 = 0xA39389

    switch layer {
    case .slot:
        let body = squircle(CGRect(x: slotC.x - slotW / 2, y: slotC.y - slotH / 2, width: slotW, height: slotH),
                            radius: slotW * 0.30)
        p.fill(body, rgb(slotGrey, 0.07))
        p.ctx.saveGState()
        p.ctx.setLineDash(phase: 0, lengths: [20, 22])
        p.stroke(body, 9, rgb(slotGrey, 0.9))
        p.ctx.restoreGState()
        // Sleeping eyes, so the outline reads as a phone that is not here yet.
        let eyes = CGMutablePath()
        for side: CGFloat in [-1, 1] {
            eyes.move(to: P(slotC.x + side * 56 - 20, slotC.y + 6))
            eyes.addQuadCurve(to: P(slotC.x + side * 56 + 20, slotC.y + 6), control: P(slotC.x + side * 56, slotC.y + 26))
        }
        p.stroke(eyes, 8, rgb(slotGrey, 0.9))

    case .rig:
        p.shadowGroup(dy: 12, blur: 26, warmShadow) {
            let bar = CGMutablePath()
            bar.move(to: P(barL, barY)); bar.addLine(to: P(barR, barY))
            let cross = CGMutablePath()
            cross.move(to: P(500, barY - 40)); cross.addLine(to: P(500, barY + 40))
            p.tube(bar, core: 34, lw: 10, 0xF5B959, highlight: 0xFFF4C2)
            p.tube(cross, core: 30, lw: 10, 0xF0B04E, highlight: 0xFFF4C2)
            for x in [barL, barR] {
                p.fill(ellipse(x, barY, 8, 8), rgb(0x9E5E24, 0.6))
            }
            p.local(P(500, 196), scale: 0.78) {
                for side: CGFloat in [-1, 1] {
                    let arm = CGMutablePath()
                    arm.move(to: P(side * 110, 60))
                    arm.addQuadCurve(to: P(side * 128, 170), control: P(side * 160, 110))
                    p.tube(arm, core: 34, lw: 12, 0xF6E4D2)
                }
                drawBot(p, lw: 12)
            }
        }
    }
}

func renderEmptyState(layer: EmptyStateLayer, scale: Int) -> CGImage {
    let W = Int(emptyStatePoints.width) * scale, H = Int(emptyStatePoints.height) * scale
    let ctx = CGContext(data: nil, width: W, height: H, bitsPerComponent: 8, bytesPerRow: 0, space: cs,
                        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    ctx.interpolationQuality = .high
    let unit = CGFloat(W) / emptyStateBounds.width
    ctx.translateBy(x: 0, y: CGFloat(H))
    ctx.scaleBy(x: unit, y: -unit)
    ctx.translateBy(x: -emptyStateBounds.minX, y: -emptyStateBounds.minY)
    drawEmptyState(Painter(ctx: ctx, px: unit, simple: false, tiny: false), layer: layer)
    return ctx.makeImage()!
}

// MARK: - Rendering

enum Kind { case mac, ios }

func render(size S: Int, kind: Kind) -> CGImage {
    let opaque = kind == .ios
    let info = opaque ? CGImageAlphaInfo.noneSkipLast.rawValue : CGImageAlphaInfo.premultipliedLast.rawValue
    let ctx = CGContext(data: nil, width: S, height: S, bitsPerComponent: 8, bytesPerRow: 0, space: cs, bitmapInfo: info)!
    ctx.interpolationQuality = .high
    ctx.setAllowsAntialiasing(true)
    ctx.setShouldAntialias(true)

    let s = CGFloat(S) / 1024
    ctx.translateBy(x: 0, y: CGFloat(S))
    ctx.scaleBy(x: s, y: -s)

    switch kind {
    case .ios:
        ctx.scaleBy(x: 1.024, y: 1.024)
        drawArtwork(Painter(ctx: ctx, px: s * 1.024, simple: S <= 32, tiny: S <= 16))
    case .mac:
        let tileRect = CGRect(x: 100, y: 100, width: 824, height: 824)
        let shape = squircle(tileRect, radius: 185)
        let unit = tileRect.width / 1000
        ctx.saveGState()
        ctx.setShadow(offset: CGSize(width: 0, height: -12 * s), blur: 28 * s, color: rgb(0x0A1A40, 0.32))
        ctx.beginTransparencyLayer(auxiliaryInfo: nil)
        ctx.setShadow(offset: .zero, blur: 0, color: nil)
        ctx.saveGState()
        ctx.addPath(shape)
        ctx.clip()
        ctx.translateBy(x: tileRect.minX, y: tileRect.minY)
        ctx.scaleBy(x: unit, y: unit)
        drawArtwork(Painter(ctx: ctx, px: s * unit, simple: S <= 32, tiny: S <= 16))
        ctx.restoreGState()
        // Soft light rim, strongest along the top edge.
        ctx.saveGState()
        ctx.addPath(shape)
        ctx.clip()
        ctx.addPath(shape)
        ctx.setLineWidth(max(3, 1.5 / s))
        ctx.replacePathWithStrokedPath()
        ctx.clip()
        ctx.drawLinearGradient(makeGradient([rgb(0xFFFFFF, 0.42), rgb(0xFFFFFF, 0.08)]),
                               start: P(0, tileRect.minY), end: P(0, tileRect.maxY), options: [])
        ctx.restoreGState()
        ctx.endTransparencyLayer()
        ctx.restoreGState()
    }
    return ctx.makeImage()!
}

func writePNG(_ image: CGImage, to url: URL) {
    guard let dest = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil) else {
        fatalError("cannot create \(url.path)")
    }
    CGImageDestinationAddImage(dest, image, nil)
    guard CGImageDestinationFinalize(dest) else { fatalError("cannot write \(url.path)") }
}

// MARK: - Main

let toolsDir = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
let repoRoot = toolsDir.deletingLastPathComponent()
var outputArg: String?
var nightly = false
var emptyStateMode = false
var arguments = CommandLine.arguments.dropFirst()
while let arg = arguments.popFirst() {
    if arg == "--nightly" {
        nightly = true
    } else if arg == "--empty-state" {
        emptyStateMode = true
    } else {
        outputArg = arg
    }
}

if emptyStateMode {
    let assets = outputArg.map { URL(fileURLWithPath: $0) }
        ?? repoRoot.appendingPathComponent("App/Resources/Assets.xcassets")
    for layer in EmptyStateLayer.allCases {
        let dir = assets.appendingPathComponent("\(layer.rawValue).imageset")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let images = [1, 2].map { scale -> String in
            let name = scale == 1 ? "\(layer.rawValue).png" : "\(layer.rawValue)@\(scale)x.png"
            writePNG(renderEmptyState(layer: layer, scale: scale), to: dir.appendingPathComponent(name))
            return "    { \"filename\" : \"\(name)\", \"idiom\" : \"mac\", \"scale\" : \"\(scale)x\" }"
        }
        let contents = "{\n  \"images\" : [\n\(images.joined(separator: ",\n"))\n  ],\n"
            + "  \"info\" : { \"author\" : \"xcode\", \"version\" : 1 }\n}\n"
        try contents.write(to: dir.appendingPathComponent("Contents.json"), atomically: true, encoding: .utf8)
    }
    print("Wrote the empty-state images to \(assets.path)")
    exit(0)
}

let assets = repoRoot.appendingPathComponent("App/Resources/Assets.xcassets")
let catalogDir = assets.appendingPathComponent(nightly ? "AppIconNightly.appiconset" : "AppIcon.appiconset")
let target = outputArg.map { URL(fileURLWithPath: $0) } ?? catalogDir
try FileManager.default.createDirectory(at: target, withIntermediateDirectories: true)

let catalogFiles: [(String, Int)] = [
    ("icon_16x16.png", 16), ("icon_16x16@2x.png", 32),
    ("icon_32x32.png", 32), ("icon_32x32@2x.png", 64),
    ("icon_128x128.png", 128), ("icon_128x128@2x.png", 256),
    ("icon_256x256.png", 256), ("icon_256x256@2x.png", 512),
    ("icon_512x512.png", 512), ("icon_512x512@2x.png", 1024),
]
for (name, size) in catalogFiles {
    writePNG(render(size: size, kind: .mac), to: target.appendingPathComponent(name))
}
print("Wrote the macOS icons to \(target.path)")

if nightly {
    let manifest = try Data(contentsOf: assets.appendingPathComponent("AppIcon.appiconset/Contents.json"))
    try manifest.write(to: target.appendingPathComponent("Contents.json"))
} else if outputArg == nil {
    let ios = render(size: 1024, kind: .ios)
    for path in ["Design/AppIcon/AppIcon-iOS-1024.png", "iOS/Resources/Assets.xcassets/AppIcon.appiconset/AppIcon-1024.png"] {
        let url = repoRoot.appendingPathComponent(path)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        writePNG(ios, to: url)
        print("Wrote the iOS variant to \(url.path)")
    }
    let favicon = repoRoot.appendingPathComponent("Packages/TetherRemote/Web/src/favicon.png")
    writePNG(render(size: 64, kind: .mac), to: favicon)
    print("Wrote the browser page's tab icon to \(favicon.path)")
}
