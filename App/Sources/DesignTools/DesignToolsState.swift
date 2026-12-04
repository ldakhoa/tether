import AppKit
import Observation
import TetherCore
import UniformTypeIdentifiers

/// One window's design tools: Measure, the design image to compare with, highlighted elements and
/// the tool that holds the pointer. Each window has its own (`WindowState.designTools`). The grid
/// and rulers are app-wide settings in `Preferences`.
///
/// Other features draw on the screen through this object too:
/// - `highlights` outlines rectangles given in upright device points, each with an optional
///   short label, as an accessibility audit would mark the elements it found.
/// - `pointerTool` gives the pointer to a `CanvasPointerTool`; see that protocol. Measure is
///   one such tool.
@MainActor
@Observable
final class DesignToolsState {
    /// Outlined on the screen, in upright device points. Replace the array to update them.
    var highlights: [CanvasHighlight] = []

    /// The tool that gets mouse input instead of the device. Setting another tool, or nil,
    /// takes the pointer from the one before.
    var pointerTool: (any CanvasPointerTool)?

    /// The design laid over the screen, if one was chosen.
    var comparison: DesignComparison?

    /// Why the last image could not be opened, for the design tools panel.
    var loadError: String?

    @ObservationIgnored let measureTool = MeasureTool()
    @ObservationIgnored let magnifierTool = MagnifierTool()

    init() {
        magnifierTool.owner = self
        DesignToolsLaunchState.apply(to: self)
    }

    /// The magnifier and colour picker holds the pointer; the device gets no mouse input.
    var isMagnifying: Bool {
        get { pointerTool === magnifierTool }
        set {
            if newValue {
                pointerTool = magnifierTool
            } else if isMagnifying {
                pointerTool = nil
            }
        }
    }

    /// Measure mode: dragging on the screen measures, and the device gets no mouse input.
    var isMeasuring: Bool {
        get { pointerTool === measureTool }
        set {
            if newValue {
                pointerTool = measureTool
            } else if isMeasuring {
                pointerTool = nil
            }
        }
    }

    // MARK: Comparing with a design

    /// The file types a design image can be: PNG, JPEG, HEIC, PDF and anything else ImageIO
    /// reads.
    static let imageTypes: [UTType] = [.png, .jpeg, .heic, .pdf, .image]

    static func isDesignImage(_ url: URL) -> Bool {
        guard let type = UTType(filenameExtension: url.pathExtension) else { return false }
        return imageTypes.contains { type.conforms(to: $0) }
    }

    /// Opens an image as the design to compare with. Keeps the opacity and blend of the design
    /// it replaces.
    @discardableResult
    func loadComparison(from url: URL) -> Bool {
        guard let image = DesignImageLoader.load(url) else {
            loadError = "\(url.lastPathComponent) could not be opened as an image."
            return false
        }
        loadError = nil
        let previous = comparison
        comparison = DesignComparison(
            url: url,
            image: image.cgImage,
            size: image.size,
            opacity: previous?.opacity ?? 0.5,
            blend: previous?.blend ?? .normal,
            isVisible: true
        )
        return true
    }

    /// Asks for an image with the open panel.
    func chooseComparison() {
        let panel = NSOpenPanel()
        panel.title = "Compare with Design"
        panel.message = "Choose a PNG, JPEG, HEIC or PDF of the screen’s design."
        panel.prompt = "Compare"
        panel.allowedContentTypes = Self.imageTypes
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        guard panel.runModal() == .OK, let url = panel.url else { return }
        loadComparison(from: url)
    }

    func removeComparison() {
        comparison = nil
        loadError = nil
    }
}

/// A rectangle outlined on the screen, such as an element found by an audit.
struct CanvasHighlight: Equatable, Identifiable {
    var id: String
    /// Upright device points, as the device reports its UI elements' frames.
    var frame: CGRect
    /// A short label drawn at the rectangle's top-left corner, or nil for none.
    var label: String?
    var color: NSColor = .systemYellow

    init(id: String, frame: CGRect, label: String? = nil, color: NSColor = .systemYellow) {
        self.id = id
        self.frame = frame
        self.label = label
        self.color = color
    }
}

/// A design image laid over the screen.
struct DesignComparison: Equatable {
    enum Blend: String, CaseIterable, Identifiable {
        case normal
        /// Shows only what differs: matching pixels turn black.
        case difference

        var id: String { rawValue }
        var title: String {
            switch self {
            case .normal: "Normal"
            case .difference: "Difference"
            }
        }
    }

    var url: URL
    var image: CGImage
    /// The image's size in pixels (for a PDF, its page size at the resolution drawn).
    var size: CGSize
    var opacity: Double
    var blend: Blend
    var isVisible: Bool

    var name: String { url.lastPathComponent }

    static func == (a: Self, b: Self) -> Bool {
        a.url == b.url && a.image === b.image && a.size == b.size && a.opacity == b.opacity
            && a.blend == b.blend && a.isVisible == b.isVisible
    }

    /// A sentence for when the design's shape differs from the screen's, or nil when it fits.
    func mismatchWarning(screenSize: CGSize) -> String? {
        guard screenSize.width > 0, !DesignImageFit.aspectMatches(imageSize: size, screenSize: screenSize) else { return nil }
        let image = "\(Int(size.width.rounded())) × \(Int(size.height.rounded()))"
        let screen = "\(CanvasMeasurement.format(screenSize.width)) × \(CanvasMeasurement.format(screenSize.height)) pt"
        return "The design (\(image)) is not the shape of the screen (\(screen)). It is drawn as wide as the screen, from the top."
    }
}

/// Reads a design image into a `CGImage`.
enum DesignImageLoader {
    /// A PDF page or other vector image is drawn at this many pixels per point, enough for a 3×
    /// device screen.
    static let vectorScale: CGFloat = 3

    static func load(_ url: URL) -> (cgImage: CGImage, size: CGSize)? {
        // ImageIO lists PDF as a type it knows but cannot draw a page; AppKit can.
        let isPDF = UTType(filenameExtension: url.pathExtension)?.conforms(to: .pdf) == true
        if !isPDF, let source = CGImageSourceCreateWithURL(url as CFURL, nil),
           CGImageSourceGetCount(source) > 0,
           let image = CGImageSourceCreateImageAtIndex(source, 0, [kCGImageSourceShouldCache: true] as CFDictionary) {
            return (image, CGSize(width: image.width, height: image.height))
        }
        // PDF and other formats ImageIO does not read: draw them through AppKit.
        guard let image = NSImage(contentsOf: url), image.size.width > 0, image.size.height > 0 else { return nil }
        var rect = CGRect(origin: .zero, size: CGSize(width: image.size.width * vectorScale, height: image.size.height * vectorScale))
        guard let cgImage = image.cgImage(forProposedRect: &rect, context: nil, hints: nil) else { return nil }
        // The page's own size keeps its shape; the pixels are only for sharpness.
        return (cgImage, image.size)
    }
}
