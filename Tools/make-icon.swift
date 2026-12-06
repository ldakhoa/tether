// make-icon.swift
//
// Draws Tether's app icon in the hand-drawn cozy storybook style shared with Tally and Onsite
// (warm cocoa ink, round caps and joins, plump shapes, soft pastel washes, small sparkles).
// Everything is a plain CoreGraphics path: no SF Symbols, no font glyphs, no bitmap inputs.
//
// The subject is "Pip", a chubby mint phone with a face on its screen, being mirrored and
// driven from the Mac. Three concepts:
//   a  Tap Pal     - Pip on a coral tether cable, a plump Mac pointer tapping its screen.
//   b  Mirror      - Pip waving in front of a cosy Mac display that shows its mirrored twin.
//   c  Puppeteer   - a round little agent bot steering Pip on marionette strings.
//
// Usage (from anywhere):
//   swift Tools/make-icon.swift [--concept a|b|c] [output-directory]
//       Writes the ten macOS PNGs of AppIcon.appiconset (icon_16x16.png ... icon_512x512@2x.png).
//       With no directory they go into App/Resources/Assets.xcassets/AppIcon.appiconset and the
//       iOS variant (1024, full-bleed, opaque) goes to Design/AppIcon/AppIcon-iOS-1024.png.
//   swift Tools/make-icon.swift --design
//       Writes Design/AppIcon/concepts/concept-{a,b,c}.png and the contact sheet sheet.png.
//   swift Tools/make-icon.swift --empty-state [asset-catalog]
//       Writes the image sets the main window shows when no device is selected (the icon's bot
//       with its strings hanging loose over an empty outline) into App/Resources/Assets.xcassets.
//
// macOS geometry: an 824 pt continuous-corner tile centred on a 1024 canvas, soft drop shadow,
// transparent edges. At 32 px and below a simplified drawing (fewer details, thicker ink) is used.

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

/// Warm cocoa ink (never black), per the Tally design system.
let ink = rgb(0x5A3E33)
let inkDeep = rgb(0x452D24)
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

/// Closed polygon with every corner rounded by `radius`.
func roundedPolygon(_ pts: [CGPoint], radius: CGFloat) -> CGPath {
    let p = CGMutablePath()
    let n = pts.count
    let first = pts[0], last = pts[n - 1]
    p.move(to: P((first.x + last.x) / 2, (first.y + last.y) / 2))
    for i in 0..<n {
        p.addArc(tangent1End: pts[i], tangent2End: pts[(i + 1) % n], radius: radius)
    }
    p.closeSubpath()
    return p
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

func sparklePath(_ c: CGPoint, _ r: CGFloat) -> CGPath {
    let p = CGMutablePath()
    p.move(to: P(c.x, c.y - r))
    p.addQuadCurve(to: P(c.x + r, c.y), control: P(c.x + r * 0.18, c.y - r * 0.18))
    p.addQuadCurve(to: P(c.x, c.y + r), control: P(c.x + r * 0.18, c.y + r * 0.18))
    p.addQuadCurve(to: P(c.x - r, c.y), control: P(c.x - r * 0.18, c.y + r * 0.18))
    p.addQuadCurve(to: P(c.x, c.y - r), control: P(c.x - r * 0.18, c.y - r * 0.18))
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

    func outlined(_ path: CGPath, width: CGFloat) -> CGPath {
        path.copy(strokingWithWidth: width, lineCap: .round, lineJoin: .round, miterLimit: 10)
    }

    /// Runs `body` inside a transparency layer that casts one soft warm shadow.
    func shadowGroup(dy: CGFloat, blur: CGFloat, _ color: CGColor, _ body: () -> Void) {
        ctx.saveGState()
        ctx.setShadow(offset: CGSize(width: 0, height: -dy * px), blur: blur * px, color: color)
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

    func sparkle(_ c: CGPoint, _ r: CGFloat, _ hex: UInt32, _ a: CGFloat = 0.92) {
        fill(sparklePath(c, r), rgb(hex, a))
    }

    func glint(_ c: CGPoint, _ w: CGFloat, _ h: CGFloat, angle: CGFloat, _ a: CGFloat = 0.85) {
        local(c, rotate: angle) {
            fill(ellipse(0, 0, w / 2, h / 2), rgb(0xFFFFFF, a))
        }
    }

    /// Ink width that stays legible: at least `minPx` device pixels.
    func inkWidth(_ base: CGFloat, minPx: CGFloat) -> CGFloat { max(base, minPx / px) }
}

// MARK: - Background (warm storybook paper)

func drawBackground(_ p: Painter, concept: Concept) {
    let ctx = p.ctx
    let tile = CGRect(x: 0, y: 0, width: 1000, height: 1000)
    ctx.saveGState()
    ctx.clip(to: tile)
    ctx.drawLinearGradient(makeGradient([rgb(0xFFE9DB), rgb(0xFFF4E8), rgb(0xF3F8EE)], [0, 0.5, 1]),
                           start: P(0, 0), end: P(1000, 1000), options: [])
    p.radial(P(130, 120), 520, 0xFFD2C4, 0.42)
    p.radial(P(880, 150), 460, 0xFFEAC2, 0.40)
    p.radial(P(860, 880), 540, 0xC9EEDB, 0.46)
    p.radial(P(120, 880), 460, 0xE3DDF7, 0.34)
    p.radial(P(500, 500), 480, 0xFFFFFF, 0.62)

    if !p.simple {
        // Paper speckle, deterministic.
        var seed: UInt64 = 0x5445_5448_4552
        func rnd() -> CGFloat {
            seed = seed &* 6364136223846793005 &+ 1442695040888963407
            return CGFloat((seed >> 33) & 0xFFFF) / 65535
        }
        for _ in 0..<220 {
            let x = rnd() * 1000, y = rnd() * 1000, r = 1.6 + rnd() * 5
            ctx.setFillColor(rnd() > 0.45 ? rgb(0xE09C7E, 0.055) : rgb(0x8AD6AE, 0.06))
            ctx.fillEllipse(in: CGRect(x: x - r, y: y - r, width: r * 2, height: r * 2))
        }
        for _ in 0..<1700 {
            let x = rnd() * 1000, y = rnd() * 1000, r = 0.7 + rnd() * 1.4
            ctx.setFillColor(rnd() > 0.5 ? rgb(0x6B4423, 0.022) : rgb(0xFFFFFF, 0.05))
            ctx.fillEllipse(in: CGRect(x: x, y: y, width: r, height: r))
        }
        // Faint corner motifs: little tap ripples, the Tether echo of Tally's paw prints.
        for (c, a) in [(P(118, 132), CGFloat(0.10)), (P(884, 868), 0.09), (P(112, 872), 0.08), (P(888, 130), 0.08)] {
            for (i, r) in [CGFloat(12), 26, 40].enumerated() {
                p.stroke(ellipse(c.x, c.y, r, r), 6, rgb(0xE67360, a * (1 - CGFloat(i) * 0.28)))
            }
        }
    }
    ctx.restoreGState()
}

// MARK: - Pip, the phone pal

enum ArmPose { case down, up, wave, hug }

struct PipStyle {
    var shellTop: UInt32 = 0xB8EBCB
    var shellBottom: UInt32 = 0x72C798
    var face = true
    var happyEyes = false  // closed ^ ^ eyes instead of boba eyes
}

/// Draws Pip centred at the origin, `w` x `h` units, in the current transform.
func drawPip(_ p: Painter, w: CGFloat, h: CGFloat, lw: CGFloat, pose: ArmPose, style: PipStyle = PipStyle(), simpleArms: Bool = false) {
    let body = squircle(CGRect(x: -w / 2, y: -h / 2, width: w, height: h), radius: w * 0.30)
    let limb = p.simple ? w * 0.13 : w * 0.12
    let shellMid: UInt32 = 0x93DAB0

    // Stubby feet and arms first, so the body overlaps their roots.
    if !p.simple {
        for side: CGFloat in [-1, 1] {
            let foot = ellipse(side * w * 0.2, h / 2 + w * 0.015, w * 0.13, w * 0.085)
            p.linear(foot, [shellMid, style.shellBottom], P(0, h / 2 - 20), P(0, h / 2 + 30))
            p.stroke(foot, lw)
        }
        // Side buttons on the left edge.
        for (y0, len) in [(-h * 0.24, h * 0.07), (-h * 0.12, h * 0.1)] {
            let btn = roundRect(CGRect(x: -w / 2 - w * 0.045, y: y0, width: w * 0.09, height: len), w * 0.04)
            p.fill(btn, rgb(0xFFD966))
            p.stroke(btn, lw * 0.8)
        }
    }
    for side: CGFloat in [-1, 1] where !p.simple || simpleArms {
        let arm = CGMutablePath()
        let shoulder = P(side * w * 0.44, h * 0.06)
        arm.move(to: shoulder)
        let thisPose: ArmPose = (pose == .wave && side < 0) ? .down : pose
        switch thisPose {
        case .down:
            arm.addQuadCurve(to: P(side * w * 0.62, h * 0.24), control: P(side * w * 0.62, h * 0.08))
        case .up:
            arm.addQuadCurve(to: P(side * w * 0.70, -h * 0.20), control: P(side * w * 0.66, h * 0.02))
        case .wave:
            arm.addQuadCurve(to: P(side * w * 0.72, -h * 0.26), control: P(side * w * 0.76, -h * 0.02))
        case .hug:
            arm.addQuadCurve(to: P(side * w * 0.58, h * 0.30), control: P(side * w * 0.66, h * 0.14))
        }
        p.tube(arm, core: limb, lw: lw, style.shellBottom)
    }

    // Shell.
    p.linear(body, [style.shellTop, shellMid, style.shellBottom], P(0, -h / 2), P(0, h / 2), [0, 0.5, 1])
    if !p.simple {
        p.wash(body, P(-w * 0.28, -h * 0.34), w * 0.6, 0xFFFFFF, 0.45)
        p.wash(body, P(0, h * 0.62), w * 0.8, 0x2F8A5E, 0.20)
    }
    p.stroke(body, lw)

    // Screen.
    let inset = p.simple ? w * 0.12 : w * 0.095
    let screenRect = CGRect(x: -w / 2 + inset, y: -h / 2 + inset, width: w - inset * 2, height: h - inset * 2)
    let screen = squircle(screenRect, radius: (w - inset * 2) * 0.24)
    p.linear(screen, [0xFFFFFF, 0xFFF8EE, 0xFFE9DB], P(0, screenRect.minY), P(0, screenRect.maxY), [0, 0.55, 1])
    if !p.simple {
        p.wash(screen, P(0, screenRect.maxY + 20), screenRect.width * 0.8, 0xFFC9B8, 0.30)
        // Diagonal glass sheen.
        let sheen = CGMutablePath()
        sheen.move(to: P(screenRect.minX, screenRect.minY + screenRect.height * 0.30))
        sheen.addLine(to: P(screenRect.minX + screenRect.width * 0.42, screenRect.minY))
        sheen.addLine(to: P(screenRect.minX + screenRect.width * 0.62, screenRect.minY))
        sheen.addLine(to: P(screenRect.minX, screenRect.minY + screenRect.height * 0.44))
        sheen.closeSubpath()
        p.ctx.saveGState()
        p.ctx.addPath(screen)
        p.ctx.clip()
        p.fill(sheen, rgb(0xFFFFFF, 0.55))
        p.ctx.restoreGState()
        // Dynamic island.
        let island = roundRect(CGRect(x: -w * 0.13, y: screenRect.minY + w * 0.05, width: w * 0.26, height: w * 0.075), w * 0.04)
        p.fill(island, inkDeep)
        p.fill(ellipse(w * 0.075, screenRect.minY + w * 0.0875, w * 0.018, w * 0.018), rgb(0x6B8FD8, 0.9))
        // Home bar.
        let bar = CGMutablePath()
        bar.move(to: P(-w * 0.12, screenRect.maxY - w * 0.07))
        bar.addLine(to: P(w * 0.12, screenRect.maxY - w * 0.07))
        p.stroke(bar, lw * 0.75, rgb(0x5A3E33, 0.55))
    }
    p.stroke(screen, lw * (p.simple ? 0.8 : 0.85))

    guard style.face else { return }
    let eyeY = screenRect.minY + screenRect.height * 0.46
    let eyeDX = p.simple ? w * 0.17 : w * 0.19
    if p.simple {
        let r = w * (p.tiny ? 0.075 : 0.06)
        for side: CGFloat in [-1, 1] {
            p.fill(ellipse(side * eyeDX, eyeY, r, r * 1.12), inkDeep)
        }
        return
    }
    // Blush.
    for side: CGFloat in [-1, 1] {
        p.radial(P(side * w * 0.28, eyeY + w * 0.13), w * 0.12, 0xF59B9B, 0.72)
        let lines = CGMutablePath()
        for o: CGFloat in [-1, 0, 1] {
            let x = side * w * 0.28 + o * w * 0.03
            lines.move(to: P(x - w * 0.01, eyeY + w * 0.15))
            lines.addLine(to: P(x + w * 0.01, eyeY + w * 0.11))
        }
        p.stroke(lines, lw * 0.3, rgb(0xE87A82, 0.55))
    }
    if style.happyEyes {
        let eyes = CGMutablePath()
        for side: CGFloat in [-1, 1] {
            eyes.move(to: P(side * eyeDX - w * 0.06, eyeY + w * 0.02))
            eyes.addQuadCurve(to: P(side * eyeDX + w * 0.06, eyeY + w * 0.02), control: P(side * eyeDX, eyeY - w * 0.08))
        }
        p.stroke(eyes, lw * 0.95, inkDeep)
    } else {
        let rx = w * 0.085, ry = w * 0.094
        for side: CGFloat in [-1, 1] {
            let cx = side * eyeDX
            let eye = ellipse(cx, eyeY, rx, ry)
            p.linear(eye, [0x3B231B, 0x523327], P(cx, eyeY - ry), P(cx, eyeY + ry))
            p.wash(eye, P(cx, eyeY + ry * 0.62), rx * 0.95, 0x5BA889, 0.75)
            p.fill(ellipse(cx - rx * 0.2, eyeY - ry * 0.28, rx * 0.34, ry * 0.3), rgb(0xFFFFFF, 0.96))
            p.fill(ellipse(cx + rx * 0.33, eyeY + ry * 0.36, rx * 0.14, ry * 0.13), rgb(0xFFFFFF, 0.88))
        }
    }
    // ":3" smile.
    let my = eyeY + w * 0.12
    let mouth = CGMutablePath()
    mouth.move(to: P(-w * 0.08, my))
    mouth.addQuadCurve(to: P(0, my + w * 0.005), control: P(-w * 0.04, my + w * 0.065))
    mouth.addQuadCurve(to: P(w * 0.08, my), control: P(w * 0.04, my + w * 0.065))
    p.stroke(mouth, lw * 0.75, inkDeep)
}

// MARK: - Props

/// A plump rounded Mac pointer, tip at the origin.
func pointerPath(scale s: CGFloat) -> CGPath {
    let pts = [P(0, 0), P(0, 112), P(27, 88), P(46, 128), P(66, 119), P(48, 80), P(84, 78)]
    return roundedPolygon(pts.map { P($0.x * s, $0.y * s) }, radius: 9 * s)
}

func drawPointer(_ p: Painter, at tip: CGPoint, scale s: CGFloat, lw: CGFloat, rotate: CGFloat = -8) {
    p.local(tip, rotate: rotate) {
        let path = pointerPath(scale: s)
        p.linear(path, [0xFFB4A6, 0xF28B76, 0xE0634F], P(0, 0), P(40 * s, 120 * s), [0, 0.5, 1])
        if !p.simple {
            p.wash(path, P(14 * s, 30 * s), 46 * s, 0xFFFFFF, 0.55)
        }
        p.stroke(path, lw)
        if !p.simple {
            p.glint(P(14 * s, 40 * s), 9 * s, 28 * s, angle: -6, 0.8)
        }
    }
}

func drawTapRipple(_ p: Painter, at c: CGPoint, lw: CGFloat, rings: Int = 2) {
    for i in 0..<rings {
        let r = 30 + CGFloat(i) * 30
        p.stroke(ellipse(c.x, c.y, r, r), lw * (1 - CGFloat(i) * 0.25), rgb(0xF28B76, 0.75 - CGFloat(i) * 0.3))
    }
}

func drawPlug(_ p: Painter, at c: CGPoint, angle: CGFloat, lw: CGFloat) {
    p.local(c, rotate: angle) {
        let prongs = CGMutablePath()
        prongs.move(to: P(-12, -40)); prongs.addLine(to: P(-12, -66))
        prongs.move(to: P(12, -40)); prongs.addLine(to: P(12, -66))
        p.stroke(prongs, 14 + lw * 2, ink)
        p.stroke(prongs, 14, rgb(0xFFE9A8))
        let head = roundRect(CGRect(x: -36, y: -46, width: 72, height: 84), 22)
        p.linear(head, [0xFFF4C2, 0xFFD966, 0xF0B04E], P(0, -46), P(0, 38), [0, 0.5, 1])
        p.stroke(head, lw)
        p.fill(heartPath(center: P(0, -2), size: 30), rgb(0xE67360))
        p.glint(P(-18, -24), 8, 20, angle: 0, 0.8)
    }
}

/// A cosy Mac display: cream bezel, title bar with pastel lights, stand. `screenRect` returned.
@discardableResult
func drawDisplay(_ p: Painter, frame f: CGRect, lw: CGFloat) -> CGRect {
    // Stand.
    if !p.simple {
        let neck = roundRect(CGRect(x: f.midX - 48, y: f.maxY - 20, width: 96, height: 92), 22)
        p.linear(neck, [0xF6E4D2, 0xE7C9AE], P(0, f.maxY), P(0, f.maxY + 90))
        p.stroke(neck, lw)
        let base = roundRect(CGRect(x: f.midX - 130, y: f.maxY + 60, width: 260, height: 40), 20)
        p.linear(base, [0xFFF6EC, 0xEBCDB2], P(0, f.maxY + 60), P(0, f.maxY + 100))
        p.stroke(base, lw)
    }
    let bezel = squircle(f, radius: 74)
    p.linear(bezel, [0xFFFDF8, 0xFBEBDD, 0xF1D6C2], P(0, f.minY), P(0, f.maxY), [0, 0.6, 1])
    if !p.simple { p.wash(bezel, P(f.minX + 90, f.minY + 40), 240, 0xFFFFFF, 0.6) }
    p.stroke(bezel, lw)
    let b: CGFloat = p.simple ? 46 : 34
    let screenRect = CGRect(x: f.minX + b, y: f.minY + b + (p.simple ? 0 : 30), width: f.width - b * 2,
                            height: f.height - b * 2 - (p.simple ? 0 : 30))
    if !p.simple {
        for (i, hex) in [UInt32(0xF28B76), 0xFFD966, 0x8AD6AE].enumerated() {
            let c = P(f.minX + 58 + CGFloat(i) * 34, f.minY + 34)
            p.fill(ellipse(c.x, c.y, 11, 11), rgb(hex))
            p.stroke(ellipse(c.x, c.y, 11, 11), lw * 0.45)
        }
    }
    let screen = squircle(screenRect, radius: 46)
    p.linear(screen, [0xDCE6FB, 0xD3EFE2, 0xFFE3D6], P(screenRect.minX, screenRect.minY), P(screenRect.maxX, screenRect.maxY), [0, 0.55, 1])
    if !p.simple {
        p.wash(screen, P(screenRect.midX, screenRect.midY), screenRect.width * 0.5, 0xFFFFFF, 0.55)
    }
    p.stroke(screen, lw * 0.85)
    return screenRect
}

/// The little agent bot for the puppeteer concept, centred at the origin.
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

// MARK: - Concepts (tile space 1000 x 1000, y down)

enum Concept: String, CaseIterable { case a, b, c }

let warmShadow = rgb(0x6B4423, 0.24)

func drawConceptA(_ p: Painter) {
    let lw = p.simple ? p.inkWidth(10, minPx: p.tiny ? 0.85 : 1.05) : 10
    if p.simple {
        p.shadowGroup(dy: 10, blur: 20, warmShadow) {
            p.local(P(430, 490), rotate: -6) {
                drawPip(p, w: 520, h: 760, lw: lw, pose: .down)
            }
            drawPointer(p, at: P(560, 560), scale: 2.9, lw: lw, rotate: -14)
        }
        return
    }
    // Coral tether cable curling off to the Mac, bottom right.
    p.shadowGroup(dy: 14, blur: 34, warmShadow) {
        let cable = CGMutablePath()
        cable.move(to: P(470, 830))
        cable.addCurve(to: P(640, 860), control1: P(470, 930), control2: P(600, 940))
        cable.addCurve(to: P(720, 760), control1: P(660, 820), control2: P(650, 760))
        cable.addCurve(to: P(820, 860), control1: P(790, 760), control2: P(800, 830))
        p.tube(cable, core: 26, lw: 10, 0xF28B76, highlight: 0xFFD2D8)
        drawPlug(p, at: P(840, 890), angle: 140, lw: 9)
        p.local(P(470, 492), rotate: -5) {
            drawPip(p, w: 400, h: 620, lw: lw, pose: .down)
        }
    }
    // Tap ripple and the pointer driving Pip from the Mac.
    drawTapRipple(p, at: P(560, 560), lw: 9)
    p.shadowGroup(dy: 10, blur: 22, rgb(0x6B4423, 0.26)) {
        drawPointer(p, at: P(566, 566), scale: 1.55, lw: 9.5, rotate: -16)
    }
    p.sparkle(P(196, 236), 22, 0xF6BF58)
    p.sparkle(P(806, 236), 20, 0x8AD6AE)
    p.sparkle(P(222, 760), 15, 0xF6BF58, 0.8)
    p.local(P(780, 380)) {
        let h = heartPath(center: .zero, size: 62)
        p.linear(h, [0xFFA89C, 0xE6705E], P(-20, -24), P(20, 30))
        p.stroke(h, 8)
        p.glint(P(-10, -8), 8, 13, angle: -30, 0.75)
    }
}

func drawConceptB(_ p: Painter) {
    let lw = p.simple ? p.inkWidth(10, minPx: p.tiny ? 0.85 : 1.05) : 10
    if p.simple {
        p.shadowGroup(dy: 10, blur: 20, warmShadow) {
            let sr = drawDisplay(p, frame: CGRect(x: 90, y: 150, width: 640, height: 500), lw: lw)
            p.local(P(sr.midX - 40, sr.midY + 10)) {
                drawPip(p, w: 160, h: 240, lw: lw * 0.9, pose: .down, style: PipStyle(face: false))
            }
            p.local(P(700, 640), rotate: 8) {
                drawPip(p, w: 300, h: 440, lw: lw, pose: .down)
            }
        }
        return
    }
    p.shadowGroup(dy: 14, blur: 34, warmShadow) {
        let sr = drawDisplay(p, frame: CGRect(x: 120, y: 190, width: 560, height: 420), lw: 10)
        // The mirrored twin on the display, mid-wave, with a soft glow behind it.
        p.ctx.saveGState()
        p.ctx.addPath(squircle(sr, radius: 46))
        p.ctx.clip()
        p.radial(P(sr.midX, sr.midY + 20), 190, 0xFFFFFF, 0.7)
        p.local(P(sr.midX - 10, sr.midY + 36), scale: 0.5) {
            drawPip(p, w: 300, h: 450, lw: 16, pose: .wave)
        }
        p.ctx.restoreGState()
    }
    // Mirror beam: dotted sparkle arc from Pip to its twin.
    let beam = CGMutablePath()
    beam.move(to: P(640, 450))
    beam.addQuadCurve(to: P(760, 330), control: P(680, 340))
    p.ctx.saveGState()
    p.ctx.setLineDash(phase: 0, lengths: [0.1, 26])
    p.stroke(beam, 12, rgb(0xF6BF58, 0.95))
    p.ctx.restoreGState()
    p.shadowGroup(dy: 14, blur: 34, warmShadow) {
        p.local(P(700, 650), rotate: 8) {
            drawPip(p, w: 270, h: 410, lw: 10, pose: .wave)
        }
    }
    p.sparkle(P(790, 300), 24, 0xF6BF58)
    p.sparkle(P(860, 210), 15, 0x8AD6AE)
    p.sparkle(P(160, 790), 18, 0xF6BF58, 0.85)
    p.sparkle(P(230, 860), 11, 0x8AD6AE, 0.85)
}

func drawConceptC(_ p: Painter) {
    let lw = p.simple ? p.inkWidth(10, minPx: p.tiny ? 0.85 : 1.05) : 10
    // Control bar geometry shared by both versions.
    let barY: CGFloat = p.simple ? 230 : 330
    let barL: CGFloat = p.simple ? 230 : 300
    let barR: CGFloat = p.simple ? 770 : 700
    let pipC = p.simple ? P(500, 630) : P(500, 660)
    let pipW: CGFloat = p.simple ? 380 : 300
    let pipH: CGFloat = p.simple ? 520 : 420
    // Hand positions for the raised arms (matches drawPip's .up pose).
    let handL = P(pipC.x - pipW * 0.70, pipC.y - pipH * 0.20)
    let handR = P(pipC.x + pipW * 0.70, pipC.y - pipH * 0.20)
    let strings = CGMutablePath()
    strings.move(to: P(barL + 20, barY)); strings.addLine(to: handL)
    strings.move(to: P(barR - 20, barY)); strings.addLine(to: handR)
    if !p.simple {
        strings.move(to: P(500, barY + 30)); strings.addLine(to: P(500, pipC.y - pipH / 2))
    }
    let bar = CGMutablePath()
    bar.move(to: P(barL, barY)); bar.addLine(to: P(barR, barY))

    if p.simple {
        p.shadowGroup(dy: 10, blur: 20, warmShadow) {
            p.stroke(strings, lw * 0.9)
            p.tube(bar, core: 46, lw: lw, 0xF5B959)
            p.local(pipC) { drawPip(p, w: pipW, h: pipH, lw: lw, pose: .up, simpleArms: true) }
        }
        return
    }

    p.shadowGroup(dy: 14, blur: 34, warmShadow) {
        p.stroke(strings, 4.5, rgb(0x8A6A5C))
        p.local(pipC, rotate: 0) {
            drawPip(p, w: pipW, h: pipH, lw: lw, pose: .up, style: PipStyle(happyEyes: false))
        }
        // Little string knots at the hands.
        for h in [handL, handR] {
            p.fill(ellipse(h.x, h.y, 9, 9), rgb(0xF28B76))
            p.stroke(ellipse(h.x, h.y, 9, 9), 4)
        }
    }
    // Wooden marionette cross held by the bot.
    p.shadowGroup(dy: 12, blur: 26, warmShadow) {
        let cross = CGMutablePath()
        cross.move(to: P(500, barY - 40)); cross.addLine(to: P(500, barY + 40))
        p.tube(bar, core: 34, lw: 10, 0xF5B959, highlight: 0xFFF4C2)
        p.tube(cross, core: 30, lw: 10, 0xF0B04E, highlight: 0xFFF4C2)
        for x in [barL, barR] {
            p.fill(ellipse(x, barY, 8, 8), rgb(0x9E5E24, 0.6))
        }
        p.local(P(500, 196), scale: 0.78) {
            // Arms holding the bar.
            for side: CGFloat in [-1, 1] {
                let arm = CGMutablePath()
                arm.move(to: P(side * 110, 60))
                arm.addQuadCurve(to: P(side * 128, 170), control: P(side * 160, 110))
                p.tube(arm, core: 34, lw: 12, 0xF6E4D2)
            }
            drawBot(p, lw: 12)
        }
    }
    p.sparkle(P(180, 250), 22, 0xF6BF58)
    p.sparkle(P(830, 260), 20, 0x8AD6AE)
    p.sparkle(P(190, 800), 15, 0x8AD6AE, 0.85)
    p.sparkle(P(820, 820), 17, 0xF6BF58, 0.85)
}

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
        // Sleeping eyes, so the outline reads as Pip not being here yet.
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

func drawArtwork(_ p: Painter, concept: Concept) {
    drawBackground(p, concept: concept)
    switch concept {
    case .a: drawConceptA(p)
    case .b: drawConceptB(p)
    case .c: drawConceptC(p)
    }
}

// MARK: - Rendering

enum Kind { case mac, ios }

func render(size S: Int, kind: Kind, concept: Concept) -> CGImage {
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
        drawArtwork(Painter(ctx: ctx, px: s * 1.024, simple: S <= 32, tiny: S <= 16), concept: concept)
    case .mac:
        let tileRect = CGRect(x: 100, y: 100, width: 824, height: 824)
        let shape = squircle(tileRect, radius: 185)
        let unit = tileRect.width / 1000
        ctx.saveGState()
        ctx.setShadow(offset: CGSize(width: 0, height: -12 * s), blur: 28 * s, color: rgb(0x452D24, 0.30))
        ctx.beginTransparencyLayer(auxiliaryInfo: nil)
        ctx.setShadow(offset: .zero, blur: 0, color: nil)
        ctx.saveGState()
        ctx.addPath(shape)
        ctx.clip()
        ctx.translateBy(x: tileRect.minX, y: tileRect.minY)
        ctx.scaleBy(x: unit, y: unit)
        drawArtwork(Painter(ctx: ctx, px: s * unit, simple: S <= 32, tiny: S <= 16), concept: concept)
        ctx.restoreGState()
        // Soft white rim, strongest along the top edge.
        ctx.saveGState()
        ctx.addPath(shape)
        ctx.clip()
        ctx.addPath(shape)
        ctx.setLineWidth(max(3, 1.5 / s))
        ctx.replacePathWithStrokedPath()
        ctx.clip()
        ctx.drawLinearGradient(makeGradient([rgb(0xFFFFFF, 0.7), rgb(0xFFFFFF, 0.25)]),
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

func loadPNG(_ url: URL) -> CGImage? {
    guard let src = CGImageSourceCreateWithURL(url as CFURL, nil) else { return nil }
    return CGImageSourceCreateImageAtIndex(src, 0, nil)
}

/// Contact sheet: the three concepts and the two family references at 256 px, then each at 64 and 32 px.
func makeSheet(references: [CGImage]) -> CGImage {
    let cell: CGFloat = 256, gap: CGFloat = 40
    let count = Concept.allCases.count + references.count
    let W = Int(gap + CGFloat(count) * (cell + gap))
    let H = Int(gap + cell + gap + 64 + gap)
    let ctx = CGContext(data: nil, width: W, height: H, bitsPerComponent: 8, bytesPerRow: 0, space: cs,
                        bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
    ctx.interpolationQuality = .high
    ctx.setFillColor(rgb(0xF2EEEA))
    ctx.fill(CGRect(x: 0, y: 0, width: W, height: H))
    // Separator between our concepts and the references.
    let sepX = gap + CGFloat(Concept.allCases.count) * (cell + gap) - gap / 2
    ctx.setFillColor(rgb(0x5A3E33, 0.25))
    ctx.fill(CGRect(x: sepX - 1, y: gap / 2, width: 2, height: CGFloat(H) - gap))

    var big: [CGImage] = Concept.allCases.map { render(size: 256, kind: .mac, concept: $0) }
    var mid: [CGImage] = Concept.allCases.map { render(size: 64, kind: .mac, concept: $0) }
    var small: [CGImage] = Concept.allCases.map { render(size: 32, kind: .mac, concept: $0) }
    for ref in references {
        big.append(ref)
        mid.append(ref)
        small.append(ref)
    }
    let topY = CGFloat(H) - gap - cell  // CG origin is bottom-left
    let rowY = gap
    for i in 0..<count {
        let x = gap + CGFloat(i) * (cell + gap)
        ctx.draw(big[i], in: CGRect(x: x, y: topY, width: cell, height: cell))
        ctx.draw(mid[i], in: CGRect(x: x + 40, y: rowY, width: 64, height: 64))
        ctx.draw(small[i], in: CGRect(x: x + 40 + 64 + 36, y: rowY + 16, width: 32, height: 32))
    }
    return ctx.makeImage()!
}

// MARK: - Main

let toolsDir = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
let repoRoot = toolsDir.deletingLastPathComponent()
let defaultConcept = Concept.c

var concept = defaultConcept
var outputArg: String?
var designMode = false
var emptyStateMode = false
var arguments = CommandLine.arguments.dropFirst()
while let arg = arguments.popFirst() {
    if arg == "--concept" || arg.hasPrefix("--concept=") {
        let value = arg == "--concept" ? arguments.popFirst() : String(arg.dropFirst("--concept=".count))
        guard let value, let chosen = Concept(rawValue: value.lowercased()) else {
            fatalError("--concept expects a, b or c")
        }
        concept = chosen
    } else if arg == "--design" {
        designMode = true
    } else if arg == "--empty-state" {
        emptyStateMode = true
    } else {
        outputArg = arg
    }
}

if designMode {
    let dir = repoRoot.appendingPathComponent("Design/AppIcon/concepts")
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    for c in Concept.allCases {
        writePNG(render(size: 1024, kind: .mac, concept: c), to: dir.appendingPathComponent("concept-\(c.rawValue).png"))
    }
    let refDir = repoRoot.appendingPathComponent(".reference/icons")
    let refs = ["tally-AppIcon-mac-1024.png", "onsite-AppIcon-mac-1024.png"].compactMap {
        loadPNG(refDir.appendingPathComponent($0))
    }
    writePNG(makeSheet(references: refs), to: dir.appendingPathComponent("sheet.png"))
    print("Wrote concepts and sheet to \(dir.path)")
    exit(0)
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

let catalogDir = repoRoot.appendingPathComponent("App/Resources/Assets.xcassets/AppIcon.appiconset")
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
    writePNG(render(size: size, kind: .mac, concept: concept), to: target.appendingPathComponent(name))
}
print("Wrote concept \(concept.rawValue) macOS icons to \(target.path)")

if outputArg == nil {
    let iosDir = repoRoot.appendingPathComponent("Design/AppIcon")
    try FileManager.default.createDirectory(at: iosDir, withIntermediateDirectories: true)
    writePNG(render(size: 1024, kind: .ios, concept: concept), to: iosDir.appendingPathComponent("AppIcon-iOS-1024.png"))
    print("Wrote iOS variant to \(iosDir.path)/AppIcon-iOS-1024.png")
}
