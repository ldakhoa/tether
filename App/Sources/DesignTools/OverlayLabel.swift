import AppKit
import QuartzCore

/// A small rounded tag with one or two lines of text, drawn on the screen by the design tools:
/// measurements, highlight labels and ruler readouts.
final class OverlayLabel: CALayer {
    /// Layers of the overlay move with the screen at once, without Core Animation's fades.
    nonisolated(unsafe) static let noActions: [String: any CAAction] = [
        "position": NSNull(), "bounds": NSNull(), "frame": NSNull(), "path": NSNull(), "hidden": NSNull(),
        "contents": NSNull(), "opacity": NSNull(), "sublayers": NSNull(), "transform": NSNull(),
        "backgroundColor": NSNull(), "borderColor": NSNull(), "fillColor": NSNull(), "strokeColor": NSNull(),
        "lineWidth": NSNull(),
    ]

    private let textLayer = CATextLayer()
    private let detailLayer = CATextLayer()
    private var current: (String, String?, NSColor, CGFloat)?

    static var font: NSFont { .monospacedDigitSystemFont(ofSize: 11, weight: .semibold) }
    static var detailFont: NSFont { .monospacedDigitSystemFont(ofSize: 10, weight: .regular) }

    override init() {
        super.init()
        actions = Self.noActions
        cornerRadius = 5
        for layer in [textLayer, detailLayer] {
            layer.actions = Self.noActions
            layer.alignmentMode = .left
            layer.foregroundColor = NSColor.white.cgColor
            addSublayer(layer)
        }
        textLayer.font = Self.font
        textLayer.fontSize = Self.font.pointSize
        detailLayer.font = Self.detailFont
        detailLayer.fontSize = Self.detailFont.pointSize
        detailLayer.foregroundColor = NSColor.white.withAlphaComponent(0.85).cgColor
    }

    override init(layer: Any) {
        super.init(layer: layer)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("init(coder:) is not supported") }

    /// Sets the text and sizes the tag to fit it; place it by setting `frame.origin` afterwards.
    func set(text: String, detail: String? = nil, color: NSColor, scale: CGFloat) {
        if let current, current.0 == text, current.1 == detail, current.2 == color, current.3 == scale { return }
        current = (text, detail, color, scale)
        backgroundColor = color.withAlphaComponent(0.92).cgColor
        // Dark text on light tags (yellow), white on the rest.
        let light = (color.usingColorSpace(.sRGB)?.brightnessComponent ?? 0) > 0.8
            && (color.usingColorSpace(.sRGB)?.saturationComponent ?? 1) < 0.9
        let ink = light ? NSColor.black : NSColor.white
        textLayer.foregroundColor = ink.cgColor
        detailLayer.foregroundColor = ink.withAlphaComponent(0.85).cgColor
        for layer in [self, textLayer, detailLayer] { layer.contentsScale = scale }

        let padding = CGSize(width: 6, height: 3)
        let textSize = Self.size(of: text, font: Self.font)
        let detailSize = detail.map { Self.size(of: $0, font: Self.detailFont) } ?? .zero
        textLayer.string = text
        detailLayer.string = detail
        detailLayer.isHidden = detail == nil
        textLayer.frame = CGRect(x: padding.width, y: padding.height, width: textSize.width, height: textSize.height)
        detailLayer.frame = CGRect(x: padding.width, y: textLayer.frame.maxY, width: detailSize.width, height: detailSize.height)
        let width = max(textSize.width, detailSize.width) + 2 * padding.width
        let height = textSize.height + detailSize.height + 2 * padding.height
        bounds = CGRect(x: 0, y: 0, width: width.rounded(.up), height: height.rounded(.up))
    }

    private static func size(of text: String, font: NSFont) -> CGSize {
        let size = (text as NSString).size(withAttributes: [.font: font])
        return CGSize(width: size.width.rounded(.up) + 1, height: (font.ascender - font.descender + font.leading).rounded(.up) + 1)
    }
}
