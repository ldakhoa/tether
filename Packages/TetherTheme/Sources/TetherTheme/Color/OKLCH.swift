import Foundation

/// A colour in OKLCH (Björn Ottosson's OKLab in polar form): perceptual lightness `l` (0...1),
/// chroma `c` (0...~0.37 inside sRGB) and hue `h` in degrees.
///
/// Theme derivation works here because equal steps in `l` look like equal steps in lightness
/// whatever the hue, so "a little lighter than the window" means the same for a purple and a
/// green palette, and hue survives lightness changes (unlike HSL).
public struct OKLCH: Hashable, Sendable {
    public var l: Double
    public var c: Double
    public var h: Double

    public init(l: Double, c: Double, h: Double) {
        self.l = l
        self.c = c
        self.h = h
    }

    public init(_ color: SRGBColor) {
        self.init(lab: OKLab(color))
    }

    init(lab: OKLab) {
        l = lab.l
        c = (lab.a * lab.a + lab.b * lab.b).squareRoot()
        let degrees = atan2(lab.b, lab.a) * 180 / .pi
        h = degrees < 0 ? degrees + 360 : degrees
    }

    var lab: OKLab {
        let radians = h * .pi / 180
        return OKLab(l: l, a: c * cos(radians), b: c * sin(radians))
    }

    /// The nearest sRGB colour: lightness and hue are kept and chroma is reduced until the colour
    /// fits the sRGB gamut, so a lightness change never shifts the hue.
    public func rgb(alpha: Double = 1) -> SRGBColor {
        let l = l.clamped01
        if let color = OKLCH(l: l, c: c, h: h).lab.rgbIfInGamut {
            return color.withAlpha(alpha)
        }
        var low = 0.0
        var high = c
        for _ in 0..<24 {
            let mid = (low + high) / 2
            if OKLCH(l: l, c: mid, h: h).lab.rgbIfInGamut != nil { low = mid } else { high = mid }
        }
        return OKLCH(l: l, c: low, h: h).lab.rgbClamped.withAlpha(alpha)
    }
}

struct OKLab: Hashable, Sendable {
    var l: Double
    var a: Double
    var b: Double

    init(l: Double, a: Double, b: Double) {
        self.l = l
        self.a = a
        self.b = b
    }

    init(_ color: SRGBColor) {
        let r = color.red.linearized
        let g = color.green.linearized
        let b = color.blue.linearized
        let lms0 = cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b)
        let lms1 = cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b)
        let lms2 = cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b)
        l = 0.2104542553 * lms0 + 0.7936177850 * lms1 - 0.0040720468 * lms2
        a = 1.9779984951 * lms0 - 2.4285922050 * lms1 + 0.4505937099 * lms2
        self.b = 0.0259040371 * lms0 + 0.7827717662 * lms1 - 0.8086757660 * lms2
    }

    private var linearRGB: (Double, Double, Double) {
        let l0 = l + 0.3963377774 * a + 0.2158037573 * b
        let m0 = l - 0.1055613458 * a - 0.0638541728 * b
        let s0 = l - 0.0894841775 * a - 1.2914855480 * b
        let l3 = l0 * l0 * l0
        let m3 = m0 * m0 * m0
        let s3 = s0 * s0 * s0
        return (
            4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3,
            -1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3,
            -0.0041960863 * l3 - 0.7034186147 * m3 + 1.7076147010 * s3
        )
    }

    var rgbIfInGamut: SRGBColor? {
        let (r, g, b) = linearRGB
        let epsilon = 1e-6
        guard [r, g, b].allSatisfy({ $0 >= -epsilon && $0 <= 1 + epsilon }) else { return nil }
        return SRGBColor(red: r.clamped01.gammaEncoded, green: g.clamped01.gammaEncoded, blue: b.clamped01.gammaEncoded)
    }

    var rgbClamped: SRGBColor {
        let (r, g, b) = linearRGB
        return SRGBColor(red: r.clamped01.gammaEncoded, green: g.clamped01.gammaEncoded, blue: b.clamped01.gammaEncoded)
    }
}

extension SRGBColor {
    public var oklch: OKLCH { OKLCH(self) }

    /// Interpolates toward `other` by `amount` (0...1) in OKLab, which keeps mid-points from going
    /// muddy or shifting hue the way an sRGB mix does. Alpha is interpolated linearly.
    public func mixed(with other: SRGBColor, amount: Double) -> SRGBColor {
        let t = amount.clamped01
        let a = OKLab(self)
        let b = OKLab(other)
        let mixed = OKLab(l: a.l + (b.l - a.l) * t, a: a.a + (b.a - a.a) * t, b: a.b + (b.b - a.b) * t)
        let rgb = mixed.rgbIfInGamut ?? OKLCH(lab: mixed).rgb()
        return rgb.withAlpha(alpha + (other.alpha - alpha) * t)
    }

    /// The same hue and chroma at OKLCH lightness `l` (chroma is reduced if needed to stay in sRGB).
    public func withLightness(_ l: Double) -> SRGBColor {
        var lch = oklch
        lch.l = l
        return lch.rgb(alpha: alpha)
    }

    /// Moves OKLCH lightness by `delta`, scaling chroma by `chromaScale`.
    public func shiftingLightness(by delta: Double, chromaScale: Double = 1) -> SRGBColor {
        var lch = oklch
        lch.l = (lch.l + delta).clamped01
        lch.c *= chromaScale
        return lch.rgb(alpha: alpha)
    }
}
