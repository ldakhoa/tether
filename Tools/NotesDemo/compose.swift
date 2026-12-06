// Draws the frames of the README's loop GIF for compose.sh: on the left an agent's transcript,
// drawn here as a plain dark text panel, its lines appearing as the timeline says; on the right
// Tether's window as filmed by record.sh (or, for a preview, still screenshots). Long builds play
// faster, with a "×4" marker on the picture while they do.
//
//   compose --timeline <loop-timeline.json> --transcript <loop-transcript.json>
//           (--movie <film.mov> [--approval <panel.mov>] | --stills <folder>)
//           --frames <folder> [--fps 14] [--width 1000] [--speed 4] [--offset 0]
//
// Writes <folder>/00000.png, 00001.png, … (sRGB, no other colour profile) and prints
// "<width> <height> <frame count> <seconds>". compose.sh turns them into the GIF and the MP4.
//
// --movie: the film of Tether's window. --approval: the film of the approval panel (a window of
// its own, so not in the window's film); it is laid over the middle of the window while the
// timeline says the panel was on screen. --offset: seconds to add to the timeline's times when
// reading the film, if the two drift apart.
// --stills: PNGs named after the timeline's steps (launched.png, wait-for.png, …), as the loop
// scene's rehearsal writes them; each shows from the end of its step on, start.png before that.
// The approval panel is then only outlined,
// with its real wording, and marked as a preview.

import AppKit
import AVFoundation
import CoreGraphics
import CoreText
import Foundation
import ImageIO
import UniformTypeIdentifiers

func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data(("compose: " + message + "\n").utf8))
    exit(1)
}

// MARK: - Input

struct Step: Decodable {
    var id: String
    var t: Double
    var end: Double
    var command: String
    var output: String
}

struct TranscriptLine: Decodable {
    var at: String
    var when: String?
    var delay: Double?
    var style: String
    var text: String
    var grep: String?
    var context: Int?
    var max: Int?
    var highlight: String?
    /// A pattern removed from each output line (for example the frame after an element).
    var trim: String?
}

struct Transcript: Decodable {
    var title: String
    var speedUp: [String]
    var lines: [TranscriptLine]
}

struct Options {
    var timeline = ""
    var transcript = ""
    var movie: String?
    var approval: String?
    var stills: String?
    var frames = ""
    var fps = 14.0
    var width = 1000
    var speed = 4.0
    var offset = 0.0

    init(_ arguments: [String]) {
        var index = 0
        func next() -> String {
            index += 1
            guard index < arguments.count else { fail("\(arguments[index - 1]) needs a value") }
            return arguments[index]
        }
        while index < arguments.count {
            switch arguments[index] {
            case "--timeline": timeline = next()
            case "--transcript": transcript = next()
            case "--movie": movie = next()
            case "--approval": approval = next()
            case "--stills": stills = next()
            case "--frames": frames = next()
            case "--fps": fps = Double(next()) ?? fps
            case "--width": width = Int(next()) ?? width
            case "--speed": speed = Double(next()) ?? speed
            case "--offset": offset = Double(next()) ?? offset
            default: fail("unknown argument \(arguments[index])")
            }
            index += 1
        }
        if timeline.isEmpty || transcript.isEmpty || frames.isEmpty || (movie == nil) == (stills == nil) {
            fail("usage: compose --timeline <json> --transcript <json> (--movie <mov> [--approval <mov>] | --stills <folder>) --frames <folder>")
        }
    }
}

func decode<T: Decodable>(_ type: T.Type, from path: String) -> T {
    guard let data = FileManager.default.contents(atPath: path) else { fail("cannot read \(path)") }
    do { return try JSONDecoder().decode(type, from: data) } catch { fail("cannot read \(path): \(error)") }
}

// MARK: - Time: sped-up stretches

/// Maps the output's time to the recording's. Stretches of the builds play `speed` times faster.
struct Clock {
    struct Stretch { var start: Double; var end: Double }
    var stretches: [Stretch]
    var speed: Double
    var length: Double

    init(steps: [Step], speedUp: [String], speed: Double) {
        self.speed = speed
        var stretches: [Stretch] = []
        for step in steps where speedUp.contains(step.id) {
            // From the moment the approval was answered (or the build started), less a moment at
            // each end so the start and the result play at full speed.
            let approval = steps.first { $0.id.hasPrefix("approval") && $0.t >= step.t - 0.1 && $0.end <= step.end }
            let start = (approval?.end ?? step.t) + 0.6
            let end = step.end - 0.5
            if end - start > 1.5 { stretches.append(Stretch(start: start, end: end)) }
        }
        self.stretches = stretches.sorted { $0.start < $1.start }
        length = steps.map(\.end).max() ?? 0
    }

    /// The output's length in seconds.
    var outputLength: Double {
        length - stretches.reduce(0) { $0 + ($1.end - $1.start) * (1 - 1 / speed) }
    }

    /// The recording's time at output time `t`, and whether it is in a sped-up stretch.
    func source(at t: Double) -> (time: Double, fast: Bool) {
        var output = 0.0, source = 0.0
        for stretch in stretches {
            let plain = stretch.start - source
            if t <= output + plain { return (source + (t - output), false) }
            output += plain
            source = stretch.start
            let fastLength = (stretch.end - stretch.start) / speed
            if t <= output + fastLength { return (source + (t - output) * speed, true) }
            output += fastLength
            source = stretch.end
        }
        return (source + (t - output), false)
    }
}

// MARK: - Drawing helpers

let sRGB = CGColorSpace(name: CGColorSpace.sRGB)!

func color(_ hex: UInt32, _ alpha: CGFloat = 1) -> CGColor {
    CGColor(
        colorSpace: sRGB,
        components: [CGFloat((hex >> 16) & 0xFF) / 255, CGFloat((hex >> 8) & 0xFF) / 255, CGFloat(hex & 0xFF) / 255, alpha]
    )!
}

func font(_ size: CGFloat, weight: NSFont.Weight = .regular, mono: Bool = true) -> CTFont {
    (mono ? NSFont.monospacedSystemFont(ofSize: size, weight: weight) : NSFont.systemFont(ofSize: size, weight: weight)) as CTFont
}

func attributed(_ text: String, font: CTFont, color: CGColor) -> NSAttributedString {
    NSAttributedString(string: text, attributes: [
        NSAttributedString.Key(kCTFontAttributeName as String): font,
        NSAttributedString.Key(kCTForegroundColorAttributeName as String): color,
    ])
}

/// Splits text into lines that fit `width` (CoreText's own line breaking).
func wrap(_ text: NSAttributedString, width: CGFloat) -> [CTLine] {
    let typesetter = CTTypesetterCreateWithAttributedString(text)
    var lines: [CTLine] = []
    var start = 0
    let length = text.length
    while start < length {
        let count = CTTypesetterSuggestLineBreak(typesetter, start, Double(width))
        guard count > 0 else { break }
        lines.append(CTTypesetterCreateLine(typesetter, CFRange(location: start, length: count)))
        start += count
    }
    return lines.isEmpty ? [CTLineCreateWithAttributedString(text)] : lines
}

func roundedRect(_ context: CGContext, _ rect: CGRect, radius: CGFloat, fill: CGColor) {
    context.addPath(CGPath(roundedRect: rect, cornerWidth: radius, cornerHeight: radius, transform: nil))
    context.setFillColor(fill)
    context.fillPath()
}

func loadImage(_ path: String) -> CGImage? {
    guard let source = CGImageSourceCreateWithURL(URL(filePath: path) as CFURL, nil) else { return nil }
    return CGImageSourceCreateImageAtIndex(source, 0, nil)
}

/// Draws `image` into `rect` keeping its shape, centred.
func drawFitted(_ context: CGContext, _ image: CGImage, in rect: CGRect) -> CGRect {
    let scale = min(rect.width / CGFloat(image.width), rect.height / CGFloat(image.height))
    let size = CGSize(width: CGFloat(image.width) * scale, height: CGFloat(image.height) * scale)
    let frame = CGRect(x: rect.midX - size.width / 2, y: rect.midY - size.height / 2, width: size.width, height: size.height)
    context.interpolationQuality = .high
    context.draw(image, in: frame)
    return frame
}

// MARK: - The transcript

/// One line of the transcript as it will be drawn, and when it appears.
struct ShownLine {
    var time: Double
    var style: String
    var text: String
    var highlighted: Bool
}

func expand(_ line: TranscriptLine, steps: [String: Step]) -> [ShownLine] {
    guard let step = steps[line.at] else {
        FileHandle.standardError.write(Data("compose: no step \(line.at) in the timeline; its line is left out\n".utf8))
        return []
    }
    let time = (line.when == "end" ? step.end : step.t) + (line.delay ?? 0)
    let outputLines = step.output.split(separator: "\n", omittingEmptySubsequences: true).map(String.init)
    var texts: [String]
    if line.text.contains("{output}") {
        var selected = outputLines
        if let pattern = line.grep, let regex = try? NSRegularExpression(pattern: pattern) {
            let context = line.context ?? 0
            var keep = IndexSet()
            for (index, text) in outputLines.enumerated()
            where regex.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)) != nil {
                keep.insert(integersIn: max(0, index - context)...min(outputLines.count - 1, index + context))
            }
            selected = keep.map { outputLines[$0] }
        }
        if let pattern = line.trim, let regex = try? NSRegularExpression(pattern: pattern) {
            selected = selected.map { regex.stringByReplacingMatches(in: $0, range: NSRange($0.startIndex..., in: $0), withTemplate: "") }
        }
        if let max = line.max { selected = Array(selected.prefix(max)) }
        texts = selected.map { line.text.replacingOccurrences(of: "{output}", with: $0.trimmingCharacters(in: .whitespaces)) }
    } else {
        texts = [line.text]
    }
    let seconds = String(format: "%.1f", step.end - step.t)
    texts = texts.map {
        $0.replacingOccurrences(of: "{seconds}", with: seconds)
            .replacingOccurrences(of: "{title}", with: outputLines.first ?? "")
            .replacingOccurrences(of: "{detail}", with: outputLines.dropFirst().first ?? "")
    }
    return texts.enumerated().map { index, text in
        ShownLine(
            time: time + Double(index) * 0.08,
            style: line.style,
            text: text,
            highlighted: line.highlight.map { text.contains($0) } ?? false
        )
    }
}

struct TranscriptPane {
    let lines: [ShownLine]
    let title: String
    let scale: CGFloat

    var body: CTFont { font(12.5 * scale) }
    var bold: CTFont { font(12.5 * scale, weight: .semibold) }

    func style(_ style: String) -> (prefix: String, font: CTFont, color: CGColor) {
        switch style {
        case "user": ("› ", bold, color(0xF2F2F2))
        case "agent": ("● ", body, color(0xD6D9E0))
        case "tool": ("→ ", body, color(0x7CC7FF))
        case "ok": ("✓ ", body, color(0x7BD88F))
        case "note": ("  ", body, color(0xE5C07B))
        case "diff": ("  ", font(11 * scale), color(0xB0B4BC))
        default: ("  ", body, color(0x9AA0AA))
        }
    }

    func draw(in context: CGContext, rect: CGRect, at time: Double) {
        roundedRect(context, rect, radius: 10 * scale, fill: color(0x15171C))
        // A plain header: the pane's name, nothing more.
        let header = CGRect(x: rect.minX, y: rect.maxY - 30 * scale, width: rect.width, height: 30 * scale)
        context.saveGState()
        context.clip(to: header)
        roundedRect(context, rect, radius: 10 * scale, fill: color(0x1E2128))
        context.restoreGState()
        let titleLine = CTLineCreateWithAttributedString(attributed(title, font: font(11.5 * scale, weight: .medium), color: color(0x8A909C)))
        context.textPosition = CGPoint(x: rect.minX + 14 * scale, y: header.minY + 10 * scale)
        CTLineDraw(titleLine, context)

        let inset = 14 * scale
        let textRect = CGRect(x: rect.minX + inset, y: rect.minY + inset, width: rect.width - inset * 2, height: header.minY - rect.minY - inset * 1.6)
        let lineHeight = 17.5 * scale
        let gap = 7 * scale

        // Lay out every line shown so far, then keep the newest that fit.
        struct Laid { var lines: [CTLine]; var prefix: CTLine; var highlighted: Bool; var alpha: CGFloat; var gapBefore: CGFloat }
        var laid: [Laid] = []
        var previousStyle: String?
        for line in lines where line.time <= time {
            var (prefix, lineFont, lineColor) = style(line.style)
            var textColor = lineColor
            var text = line.text
            if line.style == "diff" {
                if text.hasPrefix("+") { textColor = color(0x7BD88F) } else if text.hasPrefix("-") { textColor = color(0xF07178) }
            }
            // The sign of a diff line and the indentation of any line belong to the prefix, so a
            // wrapped line continues under the text, not under the sign.
            if line.style == "diff", let sign = text.first, sign == "+" || sign == "-" {
                prefix += String(sign) + " "
                text = String(text.dropFirst(2))
            }
            let indentation = text.prefix(while: { $0 == " " })
            prefix += indentation
            text.removeFirst(indentation.count)
            let alpha = CGFloat(min(1, (time - line.time) / 0.25))
            // The request types itself out.
            if line.style == "user" {
                let shown = Int(Double(text.count) * min(1, (time - line.time) / 1.0))
                text = String(text.prefix(shown))
            }
            let prefixWidth = CTLineGetTypographicBounds(CTLineCreateWithAttributedString(attributed(prefix, font: lineFont, color: textColor)), nil, nil, nil)
            let wrapped = wrap(attributed(text.isEmpty ? " " : text, font: lineFont, color: textColor), width: textRect.width - CGFloat(prefixWidth))
            let prefixColor = line.style == "agent" ? color(0xC792EA) : textColor
            let grouped = previousStyle != nil && (line.style == previousStyle || ["output", "diff", "note", "ok"].contains(line.style))
            laid.append(Laid(
                lines: wrapped,
                prefix: CTLineCreateWithAttributedString(attributed(prefix, font: lineFont, color: prefixColor)),
                highlighted: line.highlighted,
                alpha: alpha,
                gapBefore: previousStyle == nil ? 0 : (grouped ? 0 : gap)
            ))
            previousStyle = line.style
        }
        // Newest at the bottom once the pane is full: drop the oldest until the rest fit.
        let heights = laid.map { CGFloat($0.lines.count) * lineHeight + $0.gapBefore }
        var first = 0
        while heights[first...].reduce(0, +) > textRect.height, first < laid.count - 1 { first += 1 }

        context.saveGState()
        context.clip(to: textRect)
        var y = textRect.maxY
        for item in laid[first...] {
            y -= item.gapBefore
            context.setAlpha(item.alpha)
            let blockHeight = CGFloat(item.lines.count) * lineHeight
            if item.highlighted {
                roundedRect(context, CGRect(x: textRect.minX - 6 * scale, y: y - blockHeight - 1 * scale, width: textRect.width + 12 * scale, height: blockHeight + 2 * scale), radius: 4 * scale, fill: color(0xF07178, 0.22))
            }
            let prefixWidth = CGFloat(CTLineGetTypographicBounds(item.prefix, nil, nil, nil))
            for (index, line) in item.lines.enumerated() {
                let baseline = y - lineHeight * CGFloat(index + 1) + 4.5 * scale
                if index == 0 {
                    context.textPosition = CGPoint(x: textRect.minX, y: baseline)
                    CTLineDraw(item.prefix, context)
                }
                context.textPosition = CGPoint(x: textRect.minX + prefixWidth, y: baseline)
                CTLineDraw(line, context)
            }
            y -= blockHeight
            context.setAlpha(1)
        }
        context.restoreGState()
    }
}

// MARK: - The picture

protocol Picture {
    /// Tether's window (or a still) at the recording's time `t`.
    func image(at t: Double) -> CGImage?
}

final class MoviePicture: Picture {
    let generator: AVAssetImageGenerator
    let duration: Double
    var last: CGImage?

    init(path: String) {
        let asset = AVURLAsset(url: URL(filePath: path))
        generator = AVAssetImageGenerator(asset: asset)
        generator.requestedTimeToleranceBefore = CMTime(value: 1, timescale: 30)
        generator.requestedTimeToleranceAfter = CMTime(value: 1, timescale: 30)
        generator.appliesPreferredTrackTransform = true
        let semaphore = DispatchSemaphore(value: 0)
        nonisolated(unsafe) var seconds = 0.0
        Task {
            seconds = (try? await asset.load(.duration).seconds) ?? 0
            semaphore.signal()
        }
        semaphore.wait()
        duration = seconds
        if duration <= 0 { fail("\(path) has no video") }
    }

    func image(at t: Double) -> CGImage? {
        let time = CMTime(seconds: min(max(0, t), duration - 0.05), preferredTimescale: 600)
        let semaphore = DispatchSemaphore(value: 0)
        nonisolated(unsafe) var image: CGImage?
        generator.generateCGImageAsynchronously(for: time) { result, _, _ in
            image = result
            semaphore.signal()
        }
        semaphore.wait()
        if let image { last = image }
        return last
    }
}

final class StillsPicture: Picture {
    let stills: [(time: Double, image: CGImage)]

    init(folder: String, steps: [Step]) {
        var stills: [(Double, CGImage)] = []
        // start.png: before the first step.
        if let image = loadImage((folder as NSString).appendingPathComponent("start.png")) { stills.append((0, image)) }
        for step in steps {
            let path = (folder as NSString).appendingPathComponent("\(step.id).png")
            if let image = loadImage(path) { stills.append((step.end, image)) }
        }
        if stills.isEmpty { fail("no stills named after the timeline's steps in \(folder)") }
        self.stills = stills.sorted { $0.0 < $1.0 }
    }

    func image(at t: Double) -> CGImage? {
        stills.last { $0.time <= t }?.image ?? stills.first?.image
    }
}

// MARK: - Main

let options = Options(Array(CommandLine.arguments.dropFirst()))
let steps = decode([Step].self, from: options.timeline)
let transcript = decode(Transcript.self, from: options.transcript)
let stepsByID = Dictionary(steps.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
let clock = Clock(steps: steps, speedUp: transcript.speedUp, speed: options.speed)
let shownLines = transcript.lines.flatMap { expand($0, steps: stepsByID) }

let picture: Picture = options.movie.map { MoviePicture(path: $0) as Picture }
    ?? StillsPicture(folder: options.stills!, steps: steps)
let approvalImage: CGImage? = options.approval.flatMap { path in
    FileManager.default.fileExists(atPath: path) ? MoviePicture(path: path).image(at: 0.3) : nil
}
let approvals = steps.filter { $0.id.hasPrefix("approval") }

// Layout, in output pixels: the picture keeps the window's shape at the right; the transcript
// takes the rest. The canvas is drawn at twice the size and scaled down for sharper text.
guard let sample = picture.image(at: 0) else { fail("no picture to start from") }
let width = options.width
let margin = 16
let isMovie = options.movie != nil
let pictureWidth = Int(Double(width) * 0.58) - margin
let pictureHeight = isMovie ? Int(Double(pictureWidth) * Double(sample.height) / Double(sample.width)) : 560
let height = (pictureHeight + margin * 2 + 1) / 2 * 2
let paneWidth = width - pictureWidth - margin * 3
let factor: CGFloat = 2
let pane = TranscriptPane(lines: shownLines, title: transcript.title, scale: factor)

try? FileManager.default.createDirectory(atPath: options.frames, withIntermediateDirectories: true)
let frameCount = Int((clock.outputLength * options.fps).rounded(.up))

for index in 0..<frameCount {
    let outputTime = Double(index) / options.fps
    let (sourceTime, fast) = clock.source(at: outputTime)
    guard let context = CGContext(
        data: nil, width: Int(CGFloat(width) * factor), height: Int(CGFloat(height) * factor), bitsPerComponent: 8,
        bytesPerRow: 0, space: sRGB, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
    ) else { fail("cannot draw") }
    context.setFillColor(color(0x0B0C0F))
    context.fill(CGRect(x: 0, y: 0, width: CGFloat(width) * factor, height: CGFloat(height) * factor))
    let m = CGFloat(margin) * factor

    let paneRect = CGRect(x: m, y: m, width: CGFloat(paneWidth) * factor, height: CGFloat(height) * factor - m * 2)
    pane.draw(in: context, rect: paneRect, at: sourceTime)

    let pictureRect = CGRect(x: paneRect.maxX + m, y: m, width: CGFloat(pictureWidth) * factor, height: CGFloat(height) * factor - m * 2)
    if !isMovie { roundedRect(context, pictureRect, radius: 10 * factor, fill: color(0x1A1C21)) }
    var frame = pictureRect
    if let image = picture.image(at: sourceTime + options.offset) {
        frame = drawFitted(context, image, in: isMovie ? pictureRect : pictureRect.insetBy(dx: 12 * factor, dy: 12 * factor))
    }

    // The approval panel, while it was on screen.
    if let approval = approvals.first(where: { sourceTime >= $0.t && sourceTime < $0.end }) {
        if let panel = approvalImage, isMovie {
            // Filmed at the same scale as the window: the same factor brings it to the picture's.
            let scale = frame.width / CGFloat(sample.width)
            let size = CGSize(width: CGFloat(panel.width) * scale, height: CGFloat(panel.height) * scale)
            let rect = CGRect(x: frame.midX - size.width / 2, y: frame.midY - size.height / 2, width: size.width, height: size.height)
            context.setShadow(offset: CGSize(width: 0, height: -6 * factor), blur: 24 * factor, color: color(0x000000, 0.5))
            context.draw(panel, in: rect)
            context.setShadow(offset: .zero, blur: 0)
        } else {
            // A preview without the panel's film: an outline with its real wording.
            let lines = approval.output.split(separator: "\n").map(String.init)
            let card = CGRect(x: pictureRect.midX - 190 * factor, y: pictureRect.midY - 50 * factor, width: 380 * factor, height: 100 * factor)
            roundedRect(context, card, radius: 12 * factor, fill: color(0x2A2D34, 0.96))
            var y = card.maxY - 26 * factor
            for (index, text) in (lines.prefix(2) + ["(approval panel: preview only, filmed in the real recording)"]).enumerated() {
                let lineFont = index == 0 ? font(12 * factor, weight: .semibold, mono: false) : font(10.5 * factor, mono: false)
                for line in wrap(attributed(text, font: lineFont, color: color(index == 2 ? 0xE5C07B : 0xE8E8E8)), width: card.width - 28 * factor).prefix(2) {
                    context.textPosition = CGPoint(x: card.minX + 14 * factor, y: y)
                    CTLineDraw(line, context)
                    y -= 15 * factor
                }
            }
        }
    }

    // While a build plays faster, say so.
    if fast {
        let label = CTLineCreateWithAttributedString(attributed("▶▶ ×\(Int(options.speed))", font: font(12 * factor, weight: .bold), color: color(0xFFFFFF)))
        let bounds = CTLineGetBoundsWithOptions(label, [])
        let pill = CGRect(x: frame.maxX - bounds.width - 30 * factor, y: frame.maxY - 34 * factor, width: bounds.width + 18 * factor, height: 22 * factor)
        roundedRect(context, pill, radius: 11 * factor, fill: color(0x000000, 0.62))
        context.textPosition = CGPoint(x: pill.minX + 9 * factor, y: pill.minY + 6.5 * factor)
        CTLineDraw(label, context)
    }

    guard let big = context.makeImage(),
        let small = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: sRGB,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        )
    else { fail("cannot draw") }
    small.interpolationQuality = .high
    small.draw(big, in: CGRect(x: 0, y: 0, width: width, height: height))
    guard let image = small.makeImage() else { fail("cannot draw") }
    let url = URL(filePath: (options.frames as NSString).appendingPathComponent(String(format: "%05d.png", index)))
    guard let destination = CGImageDestinationCreateWithURL(url as CFURL, UTType.png.identifier as CFString, 1, nil) else {
        fail("cannot write \(url.path)")
    }
    CGImageDestinationAddImage(destination, image, nil)
    guard CGImageDestinationFinalize(destination) else { fail("cannot write \(url.path)") }
}

print(width, height, frameCount, String(format: "%.1f", clock.outputLength))
