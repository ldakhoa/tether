import Foundation

/// A colour in the sRGB space with straight (not premultiplied) alpha. Components are 0...1.
///
/// Themes are authored and stored as sRGB hex strings (`#rrggbb`, `#rgb`, or `#rrggbbaa` for derived
/// translucent fills), so this is the interchange type; derivation happens in OKLCH (`OKLCH`).
public struct SRGBColor: Hashable, Sendable {
    public var red: Double
    public var green: Double
    public var blue: Double
    public var alpha: Double

    public init(red: Double, green: Double, blue: Double, alpha: Double = 1) {
        self.red = red.clamped01
        self.green = green.clamped01
        self.blue = blue.clamped01
        self.alpha = alpha.clamped01
    }

    public init(white: Double, alpha: Double = 1) {
        self.init(red: white, green: white, blue: white, alpha: alpha)
    }

    /// Parses `#rgb`, `#rrggbb` or `#rrggbbaa` (the `#` is optional; case is ignored).
    public init?(hex: String) {
        var text = hex.trimmingCharacters(in: .whitespaces)
        if text.hasPrefix("#") { text.removeFirst() }
        guard text.allSatisfy(\.isHexDigit) else { return nil }
        if text.count == 3 {
            text = text.map { "\($0)\($0)" }.joined()
        }
        guard text.count == 6 || text.count == 8, let value = UInt64(text, radix: 16) else { return nil }
        if text.count == 6 {
            self.init(
                red: Double((value >> 16) & 0xFF) / 255,
                green: Double((value >> 8) & 0xFF) / 255,
                blue: Double(value & 0xFF) / 255
            )
        } else {
            self.init(
                red: Double((value >> 24) & 0xFF) / 255,
                green: Double((value >> 16) & 0xFF) / 255,
                blue: Double((value >> 8) & 0xFF) / 255,
                alpha: Double(value & 0xFF) / 255
            )
        }
    }

    /// `#rrggbb`, or `#rrggbbaa` when the colour is not opaque. Lowercase.
    public var hex: String {
        func byte(_ value: Double) -> String {
            let byte = Int((value * 255).rounded())
            return String(byte, radix: 16).leftPadded(to: 2)
        }
        let rgb = "#" + byte(red) + byte(green) + byte(blue)
        return alpha >= 0.9995 ? rgb : rgb + byte(alpha)
    }

    public var isOpaque: Bool { alpha >= 0.9995 }

    public func withAlpha(_ alpha: Double) -> SRGBColor {
        SRGBColor(red: red, green: green, blue: blue, alpha: alpha)
    }

    /// This colour painted over `background` (which is treated as opaque).
    public func composited(over background: SRGBColor) -> SRGBColor {
        guard !isOpaque else { return self }
        return SRGBColor(
            red: red * alpha + background.red * (1 - alpha),
            green: green * alpha + background.green * (1 - alpha),
            blue: blue * alpha + background.blue * (1 - alpha)
        )
    }

    /// WCAG 2 relative luminance.
    public var relativeLuminance: Double {
        0.2126 * red.linearized + 0.7152 * green.linearized + 0.0722 * blue.linearized
    }

    /// WCAG 2 contrast ratio (1...21). A translucent colour is first composited over `other`.
    public func contrastRatio(with other: SRGBColor) -> Double {
        let background = other.isOpaque ? other : other.composited(over: SRGBColor(white: 0.5))
        let foreground = composited(over: background)
        let a = foreground.relativeLuminance
        let b = background.relativeLuminance
        return (max(a, b) + 0.05) / (min(a, b) + 0.05)
    }
}

extension SRGBColor: Codable {
    public init(from decoder: any Decoder) throws {
        let container = try decoder.singleValueContainer()
        let text = try container.decode(String.self)
        guard let color = SRGBColor(hex: text) else {
            throw DecodingError.dataCorruptedError(in: container, debugDescription: "“\(text)” is not a #rrggbb colour.")
        }
        self = color
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(hex)
    }
}

extension SRGBColor: CustomStringConvertible {
    public var description: String { hex }
}

extension Double {
    var clamped01: Double { Swift.min(Swift.max(self, 0), 1) }

    /// sRGB transfer function, encoded to linear.
    var linearized: Double {
        self <= 0.04045 ? self / 12.92 : pow((self + 0.055) / 1.055, 2.4)
    }

    /// sRGB transfer function, linear to encoded.
    var gammaEncoded: Double {
        self <= 0.0031308 ? self * 12.92 : 1.055 * pow(self, 1 / 2.4) - 0.055
    }
}

private extension String {
    func leftPadded(to length: Int) -> String {
        count >= length ? self : String(repeating: "0", count: length - count) + self
    }
}
