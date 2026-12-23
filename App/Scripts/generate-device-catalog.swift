#!/usr/bin/env swift
// Generates per-model device measurements and enclosure metal colours for both the macOS app
// (`App/Sources/DeviceFrame/DeviceCatalog.generated.swift`) and the browser page
// (`Packages/TetherRemote/Web/src/lib/deviceCatalog.generated.ts`).
//
// Sources read on the developer's Mac (only numeric measurements and sRGB triples are written):
// 1. `/Library/Developer/CoreSimulator/Profiles/DeviceTypes/*.simdevicetype`
//    (model identifiers, display pixel sizes, scale, PPI, corner radii, Dynamic Island / notch)
// 2. `/Library/Developer/DeviceKit/Chrome/*.devicechrome`
//    (button anchors, alignments, offsets, lengths, and fallback bezel sizing)
// 3. Published Apple hardware dimensions in millimetres (preferred over Simulator chrome sizing
//    where Simulator pads bezels for its window chrome)
// 4. `/System/Library/CoreServices/CoreTypes.bundle/Contents/Library/MobileDevices.bundle`
//    (enclosure colour codes per model identifier and their metal rim sRGB values)
//
// Usage (from the repository root):
//   swift App/Scripts/generate-device-catalog.swift

import AppKit
import CoreGraphics
import Foundation

let fm = FileManager.default
let repoRoot = fm.currentDirectoryPath
let simDir = "/Library/Developer/CoreSimulator/Profiles/DeviceTypes"
let chromeDir = "/Library/Developer/DeviceKit/Chrome"
let mobileDevicesBundle = "/System/Library/CoreServices/CoreTypes.bundle/Contents/Library/MobileDevices.bundle"

// MARK: - Published Apple body dimensions (width × height in millimetres)
//
// Used to derive true physical bezel thickness in points:
//   bezel_pt = ((body_mm - (pixels / ppi * 25.4)) / 2) / 25.4 * ppi / scale
// Models not yet published fall back to Xcode's DeviceKit chrome sizing.

let publishedBodyMM: [String: (width: Double, height: Double)] = [
    // Home-button iPhones
    "iPhone8,4": (58.6, 123.8),   // iPhone SE (1st generation)
    "iPhone8,1": (67.1, 138.3),   // iPhone 6s
    "iPhone8,2": (77.9, 158.2),   // iPhone 6s Plus
    "iPhone9,1": (67.1, 138.3),   // iPhone 7
    "iPhone9,2": (77.9, 158.2),   // iPhone 7 Plus
    "iPhone10,4": (67.3, 138.4),  // iPhone 8
    "iPhone10,5": (78.1, 158.4),  // iPhone 8 Plus
    "iPhone12,8": (67.3, 138.4),  // iPhone SE (2nd generation)
    "iPhone14,6": (67.3, 138.4),  // iPhone SE (3rd generation)
    // Notch iPhones
    "iPhone10,6": (70.9, 143.6),  // iPhone X
    "iPhone11,2": (70.9, 143.6),  // iPhone Xs
    "iPhone11,4": (77.4, 157.5),  // iPhone Xs Max
    "iPhone11,8": (75.7, 150.9),  // iPhone Xr
    "iPhone12,1": (75.7, 150.9),  // iPhone 11
    "iPhone12,3": (71.4, 144.0),  // iPhone 11 Pro
    "iPhone12,5": (77.8, 158.0),  // iPhone 11 Pro Max
    "iPhone13,1": (64.2, 131.5),  // iPhone 12 mini
    "iPhone13,2": (71.5, 146.7),  // iPhone 12
    "iPhone13,3": (71.5, 146.7),  // iPhone 12 Pro
    "iPhone13,4": (78.1, 160.8),  // iPhone 12 Pro Max
    "iPhone14,4": (64.2, 131.5),  // iPhone 13 mini
    "iPhone14,5": (71.5, 146.7),  // iPhone 13
    "iPhone14,2": (71.5, 146.7),  // iPhone 13 Pro
    "iPhone14,3": (78.1, 160.8),  // iPhone 13 Pro Max
    "iPhone14,7": (71.5, 146.7),  // iPhone 14
    "iPhone14,8": (78.1, 160.8),  // iPhone 14 Plus
    "iPhone17,5": (71.5, 146.7),  // iPhone 16e
    "iPhone18,5": (71.5, 146.7),  // iPhone 17e
    // Dynamic Island iPhones
    "iPhone15,2": (71.5, 147.5),  // iPhone 14 Pro
    "iPhone15,3": (77.6, 160.7),  // iPhone 14 Pro Max
    "iPhone15,4": (71.6, 147.6),  // iPhone 15
    "iPhone15,5": (77.8, 160.9),  // iPhone 15 Plus
    "iPhone16,1": (70.6, 146.6),  // iPhone 15 Pro
    "iPhone16,2": (76.7, 159.9),  // iPhone 15 Pro Max
    "iPhone17,3": (71.6, 147.6),  // iPhone 16
    "iPhone17,4": (77.8, 160.9),  // iPhone 16 Plus
    "iPhone17,1": (71.5, 149.6),  // iPhone 16 Pro
    "iPhone17,2": (77.6, 163.0),  // iPhone 16 Pro Max
    "iPhone18,3": (71.5, 149.6),  // iPhone 17
    "iPhone18,1": (71.9, 150.0),  // iPhone 17 Pro
    "iPhone18,2": (78.0, 163.4),  // iPhone 17 Pro Max
    "iPhone18,4": (74.7, 156.2),  // iPhone Air
    // Home-button iPads
    "iPad5,1": (134.8, 203.2),    // iPad mini 4
    "iPad11,1": (134.8, 203.2),   // iPad mini (5th generation)
    "iPad5,4": (169.5, 240.0),    // iPad Air 2
    "iPad6,4": (169.5, 240.0),    // iPad Pro (9.7-inch)
    "iPad6,12": (169.5, 240.0),   // iPad (5th generation)
    "iPad7,6": (169.5, 240.0),    // iPad (6th generation)
    "iPad7,3": (174.1, 250.6),    // iPad Pro (10.5-inch)
    "iPad11,3": (174.1, 250.6),   // iPad Air (3rd generation)
    "iPad7,12": (174.1, 250.6),   // iPad (7th generation)
    "iPad11,7": (174.1, 250.6),   // iPad (8th generation)
    "iPad12,2": (174.1, 250.6),   // iPad (9th generation)
    "iPad6,8": (220.6, 305.7),    // iPad Pro (12.9-inch) (1st generation)
    "iPad7,1": (220.6, 305.7),    // iPad Pro (12.9-inch) (2nd generation)
    // Gesture iPads
    "iPad14,1": (134.8, 195.4),   // iPad mini (6th generation)
    "iPad16,2": (134.8, 195.4),   // iPad mini (A17 Pro)
    "iPad13,18": (179.5, 248.6),  // iPad (10th generation)
    "iPad15,7": (179.5, 248.6),   // iPad (A16)
    "iPad13,2": (178.5, 247.6),   // iPad Air (4th generation)
    "iPad13,17": (178.5, 247.6),  // iPad Air (5th generation)
    "iPad14,9": (178.5, 247.6),   // iPad Air 11-inch (M2)
    "iPad15,3": (178.5, 247.6),   // iPad Air 11-inch (M3)
    "iPad16,9": (178.5, 247.6),   // iPad Air 11-inch (M4)
    "iPad14,11": (214.9, 280.6),  // iPad Air 13-inch (M2)
    "iPad15,5": (214.9, 280.6),   // iPad Air 13-inch (M3)
    "iPad16,11": (214.9, 280.6),  // iPad Air 13-inch (M4)
    "iPad8,1": (178.5, 247.6),    // iPad Pro (11-inch) (1st generation)
    "iPad8,9": (178.5, 247.6),    // iPad Pro (11-inch) (2nd generation)
    "iPad13,5": (178.5, 247.6),   // iPad Pro (11-inch) (3rd generation)
    "iPad14,3": (178.5, 247.6),   // iPad Pro (11-inch) (4th generation)
    "iPad8,5": (214.9, 280.6),    // iPad Pro (12.9-inch) (3rd generation)
    "iPad8,12": (214.9, 280.6),   // iPad Pro (12.9-inch) (4th generation)
    "iPad13,10": (214.9, 280.6),  // iPad Pro (12.9-inch) (5th generation)
    "iPad14,5": (214.9, 280.6),   // iPad Pro (12.9-inch) (6th generation)
    "iPad16,4": (177.5, 249.7),   // iPad Pro 11-inch (M4)
    "iPad17,2": (177.5, 249.7),   // iPad Pro 11-inch (M5)
    "iPad16,6": (215.5, 281.6),   // iPad Pro 13-inch (M4)
    "iPad17,4": (215.5, 281.6),   // iPad Pro 13-inch (M5)
]

// Physical PPI override for Plus models that render at 3x virtual (1242x2208) downsampled to
// 1080x1920 at 401 physical PPI; CoreSimulator stores 461 virtual PPI so screen mm = 68.4 × 121.7.
// Using CoreSimulator's `hdpi` directly gives exact virtual-point conversion!

// MARK: - Helpers

func round1(_ value: Double) -> Double {
    (value * 10.0).rounded() / 10.0
}

func pdfMediaBox(_ path: String) -> CGRect? {
    guard let doc = CGPDFDocument(URL(fileURLWithPath: path) as CFURL),
          let page = doc.page(at: 1) else { return nil }
    return page.getBoxRect(.mediaBox)
}

func measureNotchFromSensorBar(_ pdfPath: String) -> (width: Double, height: Double)? {
    guard let doc = CGPDFDocument(URL(fileURLWithPath: pdfPath) as CFURL),
          let page = doc.page(at: 1) else { return nil }
    let box = page.getBoxRect(.mediaBox)
    let scale: CGFloat = 2
    let w = Int(ceil(box.width * scale))
    let h = Int(ceil(box.height * scale))
    guard w > 0, h > 0 else { return nil }
    var data = [UInt8](repeating: 0, count: w * h * 4)
    guard let ctx = CGContext(data: &data, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4,
                              space: CGColorSpaceCreateDeviceRGB(),
                              bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
    ctx.scaleBy(x: scale, y: scale)
    ctx.drawPDFPage(page)
    var minX = w, maxX = -1, minY = h, maxY = -1
    for y in 0..<h {
        for x in 0..<w where data[(y * w + x) * 4 + 3] > 64 {
            if x < minX { minX = x }
            if x > maxX { maxX = x }
            if y < minY { minY = y }
            if y > maxY { maxY = y }
        }
    }
    guard maxX > minX, maxY > minY else { return nil }
    let fullWidth = Double(maxX - minX + 1) / Double(scale)
    let fullHeight = Double(maxY - minY + 1) / Double(scale)
    // Subtract the 6pt outer flare curves on each side (drawn by detailPath around notch width).
    return (round1(max(40, fullWidth - 12.0)), round1(fullHeight))
}

// MARK: - Load DeviceKit chromes

struct ChromeButton {
    let name: String
    let anchor: String
    let align: String
    let offsetX: Double
    let offsetY: Double
    let width: Double
    let height: Double
}

struct ChromeSpec {
    let id: String
    let left: Double
    let right: Double
    let top: Double
    let bottom: Double
    let cornerRadius: Double
    let buttons: [ChromeButton]
}

var chromes: [String: ChromeSpec] = [:]
for item in (try! fm.contentsOfDirectory(atPath: chromeDir)).sorted()
where item.hasPrefix("phone") || item.hasPrefix("tablet") {
    let res = "\(chromeDir)/\(item)/Contents/Resources"
    guard let data = fm.contents(atPath: "\(res)/chrome.json"),
          let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
          let images = json["images"] as? [String: Any],
          let sizing = images["sizing"] as? [String: Any] else { continue }
    let id = item.replacingOccurrences(of: ".devicechrome", with: "")
    let paths = json["paths"] as? [String: Any]
    let border = paths?["simpleOutsideBorder"] as? [String: Any]
    let cornerR = (border?["cornerRadiusX"] as? NSNumber)?.doubleValue ?? 0
    var buttons: [ChromeButton] = []
    for inp in (json["inputs"] as? [[String: Any]] ?? []) {
        guard let name = inp["name"] as? String,
              let anchor = inp["anchor"] as? String,
              let align = inp["align"] as? String,
              let offsets = inp["offsets"] as? [String: Any],
              let normal = offsets["normal"] as? [String: Any] else { continue }
        let ox = (normal["x"] as? NSNumber)?.doubleValue ?? 0
        let oy = (normal["y"] as? NSNumber)?.doubleValue ?? 0
        let img = inp["image"] as? String ?? ""
        let box = pdfMediaBox("\(res)/\(img).pdf") ?? .zero
        buttons.append(ChromeButton(
            name: name, anchor: anchor, align: align, offsetX: ox, offsetY: oy,
            width: Double(box.width), height: Double(box.height)
        ))
    }
    chromes[id] = ChromeSpec(
        id: id,
        left: (sizing["leftWidth"] as? NSNumber)?.doubleValue ?? 0,
        right: (sizing["rightWidth"] as? NSNumber)?.doubleValue ?? 0,
        top: (sizing["topHeight"] as? NSNumber)?.doubleValue ?? 0,
        bottom: (sizing["bottomHeight"] as? NSNumber)?.doubleValue ?? 0,
        cornerRadius: cornerR,
        buttons: buttons
    )
}

// MARK: - Sample enclosure colours from MobileDevices.bundle

func sampleIconMetalHex(_ icnsName: String) -> UInt32? {
    let path = "\(mobileDevicesBundle)/Contents/Resources/\(icnsName)"
    guard let img = NSImage(contentsOfFile: path) else { return nil }
    // Render at 512x512 so the outermost fully-opaque pixel (dx=0) lands directly on the
    // anodized metal rim for both iPhones and iPads, without specular glare or black bezel glass.
    let size = 512
    var buf = [UInt8](repeating: 0, count: size * size * 4)
    guard let ctx = CGContext(data: &buf, width: size, height: size, bitsPerComponent: 8, bytesPerRow: size * 4,
                              space: CGColorSpace(name: CGColorSpace.sRGB)!,
                              bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(cgContext: ctx, flipped: false)
    img.draw(in: CGRect(x: 0, y: 0, width: size, height: size))
    NSGraphicsContext.restoreGraphicsState()

    var minY = size, maxY = -1
    for y in 0..<size {
        for x in 0..<size where buf[(y * size + x) * 4 + 3] > 230 {
            if y < minY { minY = y }
            if y > maxY { maxY = y }
        }
    }
    guard maxY > minY + 60 else { return nil }
    let y0 = minY + Int(Double(maxY - minY) * 0.25)
    let y1 = minY + Int(Double(maxY - minY) * 0.75)

    var rs: [Int] = [], gs: [Int] = [], bs: [Int] = []
    for y in stride(from: y0, through: y1, by: 4) {
        var lx = -1, rx = -1
        for x in 0..<size where buf[(y * size + x) * 4 + 3] > 240 { lx = x; break }
        for x in stride(from: size - 1, through: 0, by: -1) where buf[(y * size + x) * 4 + 3] > 240 { rx = x; break }
        guard lx >= 0, rx > lx + 24 else { continue }
        for x in [lx, rx] {
            let i = (y * size + x) * 4
            let r = Int(buf[i]), g = Int(buf[i + 1]), b = Int(buf[i + 2])
            if r + g + b >= 18 {
                rs.append(r); gs.append(g); bs.append(b)
            }
        }
    }
    guard !rs.isEmpty else { return nil }
    rs.sort(); gs.sort(); bs.sort()
    let m = rs.count / 2
    // Cap specular pure-white highlights at soft metallic silver/starlight so white finishes
    // still read as anodized metal on light backgrounds.
    var r = rs[m], g = gs[m], b = bs[m]
    let peak = max(r, g, b)
    if peak > 232 {
        let scale = 232.0 / Double(peak)
        r = Int((Double(r) * scale).rounded())
        g = Int((Double(g) * scale).rounded())
        b = Int((Double(b) * scale).rounded())
    }
    return (UInt32(r) << 16) | (UInt32(g) << 8) | UInt32(b)
}

// Parse MobileDevices.bundle Info.plist for (modelIdentifier -> [colorCode: hex])
var iconHexCache: [String: UInt32] = [:]
var modelColorMap: [String: [String: UInt32]] = [:]

if let plist = NSDictionary(contentsOfFile: "\(mobileDevicesBundle)/Contents/Info.plist") as? [String: Any],
   let utis = plist["UTExportedTypeDeclarations"] as? [[String: Any]] {
    let suffixRegex = try! NSRegularExpression(pattern: #"-([0-9]+|[0-9a-f]{6})$"#)
    for u in utis {
        guard let ident = u["UTTypeIdentifier"] as? String,
              let icon = u["UTTypeIconFile"] as? String,
              let spec = u["UTTypeTagSpecification"] as? [String: Any] else { continue }
        let rawCodes = spec["com.apple.device-model-code"]
        let codes: [String] = (rawCodes as? [String]) ?? (rawCodes as? String).map { [$0] } ?? []
        let mids = codes.filter { ($0.hasPrefix("iPhone") || $0.hasPrefix("iPad")) && $0.contains(",") }
        guard !mids.isEmpty else { continue }
        let nsIdent = ident as NSString
        let range = NSRange(location: 0, length: nsIdent.length)
        guard let match = suffixRegex.firstMatch(in: ident, range: range) else { continue }
        let code = nsIdent.substring(with: match.range(at: 1)).lowercased()
        let hex: UInt32?
        if let cached = iconHexCache[icon] {
            hex = cached
        } else if let sampled = sampleIconMetalHex(icon) {
            iconHexCache[icon] = sampled
            hex = sampled
        } else {
            hex = nil
        }
        guard let hex else { continue }
        for mid in mids {
            if modelColorMap[mid] == nil { modelColorMap[mid] = [:] }
            if modelColorMap[mid]?[code] == nil {
                modelColorMap[mid]?[code] = hex
            }
        }
    }
}

/// Neutral, model-appropriate default metal colour for simulators (when no colour code is known).
/// Picks the model's Space Gray / Graphite / Black / Natural Titanium / Silver finish rather than
/// a bright chromatic variant so simulators look restrained and faithful.
func chooseDefaultHex(for mid: String, colors: [String: UInt32]) -> UInt32 {
    // Prefer neutral dark/graphite/titanium/silver codes (1=Black/SpaceGray, 5=NaturalTitanium, 2=Silver)
    let preferredOrder = ["1", "5", "2"]
    for code in preferredOrder {
        if let hex = colors[code] {
            let r = Int((hex >> 16) & 0xFF), g = Int((hex >> 8) & 0xFF), b = Int(hex & 0xFF)
            let sat = max(r, g, b) - min(r, g, b)
            // Accept if genuinely neutral (saturation < 24) and mid-tone metallic
            if sat < 24 && (r + g + b) < 680 && (r + g + b) > 120 {
                return hex
            }
        }
    }
    // Fallback: pick the most neutral color in the model's palette. The codes are sorted so that a
    // tie goes to the same colour on every run.
    var bestHex: UInt32?
    var bestScore = Int.max
    for (_, hex) in colors.sorted(by: { $0.key < $1.key }) {
        let r = Int((hex >> 16) & 0xFF), g = Int((hex >> 8) & 0xFF), b = Int(hex & 0xFF)
        let sat = max(r, g, b) - min(r, g, b)
        let lum = (r + g + b) / 3
        let score = sat * 3 + abs(lum - 128)
        if score < bestScore {
            bestScore = score
            bestHex = hex
        }
    }
    return bestHex ?? 0x7A7A80
}

// MARK: - Build catalog entries from CoreSimulator

struct ButtonEntry {
    let edge: String      // left, right, top
    let center: Double    // along edge from body top (left/right) or body left (top)
    let length: Double
    let control: String   // mute, volumeUp, volumeDown, lock
    let holds: Bool
}

struct CutoutEntry {
    let kind: String      // none, island, notch
    let width: Double
    let height: Double
    let top: Double
}

struct ModelEntry {
    let primaryID: String
    let aliases: [String]
    let name: String
    let platform: String  // iOS, iPadOS
    let family: String    // phoneWithIsland, phoneWithNotch, phoneWithHomeButton, tablet, tabletWithHomeButton
    let pixelWidth: Int
    let pixelHeight: Int
    let scale: Double
    let ppi: Double
    let wideColor: Bool
    let screenCornerRadius: Double
    let bodyCornerRadius: Double
    let insetTop: Double
    let insetLeft: Double
    let insetBottom: Double
    let insetRight: Double
    let bandWidth: Double
    let cutout: CutoutEntry
    let homeButtonDiameter: Double?
    let buttons: [ButtonEntry]
    let defaultColorHex: UInt32
    let colors: [(code: String, hex: UInt32)]
    let bezelSource: String
}

var entries: [ModelEntry] = []
var seenPrimary = Set<String>()

let deviceTypePaths = (try! fm.contentsOfDirectory(atPath: simDir))
    .filter { ($0.hasPrefix("iPhone") || $0.hasPrefix("iPad")) && $0.hasSuffix(".simdevicetype") }
    .sorted()

for item in deviceTypePaths {
    let name = item.replacingOccurrences(of: ".simdevicetype", with: "")
    if name.contains("(16GB)") { continue }
    let res = "\(simDir)/\(item)/Contents/Resources"
    guard let prof = NSDictionary(contentsOfFile: "\(res)/profile.plist") as? [String: Any],
          let capRoot = NSDictionary(contentsOfFile: "\(res)/capabilities.plist") as? [String: Any],
          let caps = capRoot["capabilities"] as? [String: Any],
          let mid = prof["modelIdentifier"] as? String else { continue }
    // iPhone Duo uses its own foldableCover / foldableInner / 3D model path.
    if mid == "iPhone19,4" { continue }
    if !seenPrimary.insert(mid).inserted { continue }

    let displays = caps["displays"] as? [[String: Any]] ?? []
    guard let d0 = displays.first,
          let pxW = (d0["width"] as? NSNumber)?.intValue,
          let pxH = (d0["height"] as? NSNumber)?.intValue,
          let sc = (d0["scale"] as? NSNumber)?.doubleValue,
          pxW > 0, pxH > 0, sc > 0 else { continue }

    let ppi = (d0["hdpi"] as? NSNumber)?.doubleValue ?? (sc == 3 ? 460 : 264)
    let colorSpace = (d0["colorspace"] as? String) ?? (caps["displayGamut"] as? String) ?? "sRGB"
    let wideColor = colorSpace.uppercased() == "P3"

    let hasMask = prof["framebufferMask"] != nil
    let rawCorner = (d0["cornerRadiusUL"] as? NSNumber)?.doubleValue ?? 0
    let screenCornerR = hasMask ? round1(rawCorner) : 0.0
    let isIPad = mid.hasPrefix("iPad")
    let hasDI = (caps["DeviceSupportsDynamicIsland"] as? Bool) == true
    let homeButtonType = (caps["HomeButtonType"] as? NSNumber)?.intValue ?? 2
    let hasHomeButton = homeButtonType != 2

    let family: String
    if isIPad {
        family = hasHomeButton ? "tabletWithHomeButton" : "tablet"
    } else if hasHomeButton {
        family = "phoneWithHomeButton"
    } else if hasDI {
        family = "phoneWithIsland"
    } else {
        family = "phoneWithNotch"
    }

    let ptW = Double(pxW) / sc
    let ptH = Double(pxH) / sc
    let chromeID = ((d0["chromeIdentifier"] as? String) ?? (prof["chromeIdentifier"] as? String) ?? "")
        .components(separatedBy: ".").last ?? ""
    guard let chrome = chromes[chromeID] else { continue }

    // Bezels: prefer Apple's published physical dimensions (mm) when available; fall back to
    // Xcode's DeviceKit chrome sizing for unpublished hardware.
    var insetL = chrome.left
    var insetR = chrome.right
    var insetT = chrome.top
    var insetB = chrome.bottom
    var bezelSource = "xcode-chrome"

    if let mm = publishedBodyMM[mid], ppi > 0 {
        let screenWMM = Double(pxW) / ppi * 25.4
        let screenHMM = Double(pxH) / ppi * 25.4
        let lrMM = max(1.0, (mm.width - screenWMM) / 2.0)
        let tbMM = max(1.0, (mm.height - screenHMM) / 2.0)
        let lrPt = round1(lrMM / 25.4 * ppi / sc)
        let tbPt = round1(tbMM / 25.4 * ppi / sc)
        // Modern all-screen phones and tablets have symmetric bezels on all four sides; averaging
        // the tiny (<0.5 pt) rounding difference between axes keeps corners perfectly concentric.
        if !hasHomeButton && abs(lrPt - tbPt) <= 1.2 {
            let avg = round1((lrPt + tbPt) / 2.0)
            insetL = avg; insetR = avg; insetT = avg; insetB = avg
        } else {
            insetL = lrPt; insetR = lrPt; insetT = tbPt; insetB = tbPt
        }
        bezelSource = "published-mm"
    }

    // Body corner radius: concentric continuous curve (screenRadius + bezel) for rounded screens,
    // or chrome outer corner radius scaled cleanly for Home-button devices.
    let bodyCornerR: Double
    if screenCornerR > 0 {
        bodyCornerR = round1(screenCornerR + min(insetL, insetT))
    } else {
        bodyCornerR = round1(chrome.cornerRadius)
    }

    // Metal band thickness: crisp, realistic outer rail visible from the front.
    let bandWidth: Double = isIPad ? 4.5 : round1(max(3.5, min(4.5, insetL * 0.24)))

    // Cutout: Dynamic Island or measured notch from sensorBarImage PDF.
    var cutout = CutoutEntry(kind: "none", width: 0, height: 0, top: 0)
    if hasDI {
        // Resting Dynamic Island pill: 125 × 36.7 pt, and 94.7 pt wide on iPhone 18 Pro and
        // 18 Pro Max. The profiles do not hold it; it is the area UIKit keeps clear on a simulator
        // of each model.
        // Top offset: 11.0 pt on 14 Pro / 15 / 16 (59 pt safe area), 14.0 pt on 16 Pro / 17 /
        // 17 Pro / 18 Pro (62 pt safe area), 20.0 pt on iPhone Air (68 pt safe area).
        let islandTop: Double
        if mid == "iPhone18,4" {
            islandTop = 20.0
        } else if screenCornerR >= 60 {
            islandTop = 14.0
        } else {
            islandTop = 11.0
        }
        let islandWidth = ["iPhone19,2", "iPhone19,3"].contains(mid) ? 94.7 : 125.0
        cutout = CutoutEntry(kind: "island", width: islandWidth, height: 36.7, top: islandTop)
    } else if !isIPad && !hasHomeButton {
        if let barName = prof["sensorBarImage"] as? String,
           let measured = measureNotchFromSensorBar("\(res)/\(barName).pdf") {
            cutout = CutoutEntry(kind: "notch", width: measured.width, height: measured.height, top: 0)
        } else {
            cutout = CutoutEntry(kind: "notch", width: 162.0, height: 33.7, top: 0)
        }
    }

    // Home button diameter (only for Home-button devices).
    let homeDiameter: Double?
    if hasHomeButton {
        if let homeBtn = chrome.buttons.first(where: { $0.name == "home" }), homeBtn.width > 0 {
            homeDiameter = round1(isIPad ? max(homeBtn.width, 52.0) : homeBtn.width)
        } else {
            homeDiameter = isIPad ? 58.0 : 62.0
        }
    } else {
        homeDiameter = nil
    }

    // Side buttons from DeviceKit chrome, adjusted for published bezel delta and clamped strictly
    // inside the straight edge between corner curves.
    let bodyW = ptW + insetL + insetR
    let bodyH = ptH + insetT + insetB
    let deltaTop = insetT - chrome.top
    let deltaLeft = insetL - chrome.left
    let deltaRight = insetR - chrome.right

    var buttons: [ButtonEntry] = []
    for btn in chrome.buttons {
        let control: String
        let holds: Bool
        switch btn.name {
        case "mute", "action":
            control = "mute"; holds = false
        case "volume-up":
            control = "volumeUp"; holds = false
        case "volume-down":
            control = "volumeDown"; holds = false
        case "power":
            control = "lock"; holds = true
        default:
            continue // home button is handled separately
        }

        let edge: String
        let length: Double
        var center: Double
        let edgeExtent: Double
        switch btn.anchor {
        case "left", "right":
            edge = btn.anchor
            length = round1(max(btn.height, 24))
            edgeExtent = bodyH
            if btn.align == "trailing" {
                center = bodyH + btn.offsetY - length / 2.0 - deltaTop
            } else {
                center = btn.offsetY + length / 2.0 + deltaTop
            }
        case "top":
            edge = "top"
            length = round1(max(btn.width, 32))
            edgeExtent = bodyW
            if btn.align == "trailing" {
                center = bodyW + btn.offsetX - length / 2.0 - deltaRight
            } else {
                center = btn.offsetX + length / 2.0 + deltaLeft
            }
        default:
            continue
        }

        // Clamp strictly inside the body's straight edge past corner curves
        let minCenter = max(bodyCornerR + length / 2.0 + 4.0, length / 2.0 + 8.0)
        let maxCenter = min(edgeExtent - bodyCornerR - length / 2.0 - 4.0, edgeExtent - length / 2.0 - 8.0)
        if minCenter <= maxCenter {
            center = min(max(center, minCenter), maxCenter)
        }
        buttons.append(ButtonEntry(
            edge: edge, center: round1(center), length: length, control: control, holds: holds
        ))
    }

    // Aliases: all representedModelIdentifiers plus Wi-Fi/Cellular siblings
    var aliasSet = Set<String>()
    aliasSet.insert(mid)
    for rep in (prof["representedModelIdentifiers"] as? [String] ?? []) {
        aliasSet.insert(rep)
    }
    let aliases = aliasSet.sorted()

    // Merge enclosure colours across all aliases of this model
    var mergedColors: [String: UInt32] = [:]
    for a in aliases {
        if let map = modelColorMap[a] {
            for (k, v) in map where mergedColors[k] == nil {
                mergedColors[k] = v
            }
        }
    }
    let defaultHex = chooseDefaultHex(for: mid, colors: mergedColors)
    let sortedColors = mergedColors.keys.sorted { a, b in
        if let ai = Int(a), let bi = Int(b) { return ai < bi }
        return a < b
    }.map { (code: $0, hex: mergedColors[$0]!) }

    entries.append(ModelEntry(
        primaryID: mid,
        aliases: aliases,
        name: name,
        platform: isIPad ? "iPadOS" : "iOS",
        family: family,
        pixelWidth: pxW,
        pixelHeight: pxH,
        scale: sc,
        ppi: ppi,
        wideColor: wideColor,
        screenCornerRadius: screenCornerR,
        bodyCornerRadius: bodyCornerR,
        insetTop: insetT,
        insetLeft: insetL,
        insetBottom: insetB,
        insetRight: insetR,
        bandWidth: bandWidth,
        cutout: cutout,
        homeButtonDiameter: homeDiameter,
        buttons: buttons,
        defaultColorHex: defaultHex,
        colors: sortedColors,
        bezelSource: bezelSource
    ))
}

// Sort deterministically: iPhones then iPads, by name
entries.sort { a, b in
    if a.platform != b.platform { return a.platform < b.platform }
    return a.name.localizedStandardCompare(b.name) == .orderedAscending
}

// MARK: - Emit Swift catalog

func fmt(_ d: Double) -> String {
    if d == d.rounded() { return String(Int(d)) }
    return String(format: "%.1f", d)
}

func hexLiteral(_ v: UInt32) -> String {
    String(format: "0x%06X", v)
}

var swiftOut = """
// Generated by App/Scripts/generate-device-catalog.swift. Do not edit by hand.
//
// Per-model display proportions, button placements and metal enclosure colours for iPhone and iPad
// models. Bezel thicknesses come from Apple's published physical body and display dimensions where
// available, and from Xcode's DeviceKit chrome definitions otherwise; screen resolutions, scales,
// corner radii and sensor cutouts come from CoreSimulator device profiles; metal rim colours are
// sRGB triples per model and enclosure colour code.

import CoreGraphics
import TetherCore

struct DeviceCatalogEntry: Equatable, Sendable {
    struct Button: Equatable, Sendable {
        enum Edge: Sendable { case left, right, top }
        enum Control: Sendable { case mute, volumeUp, volumeDown, lock }

        let edge: Edge
        let center: CGFloat
        let length: CGFloat
        let control: Control
        let holds: Bool
    }

    enum Cutout: Equatable, Sendable {
        case none
        case island(width: CGFloat, height: CGFloat, top: CGFloat)
        case notch(width: CGFloat, height: CGFloat)
    }

    let primaryIdentifier: String
    let identifiers: [String]
    let marketingName: String
    let platform: DevicePlatform
    let family: DeviceShape.Family
    let pixelWidth: Int
    let pixelHeight: Int
    let scale: CGFloat
    let ppi: CGFloat
    let wideColor: Bool
    let screenCornerRadius: CGFloat
    let bodyCornerRadius: CGFloat
    let insetTop: CGFloat
    let insetLeft: CGFloat
    let insetBottom: CGFloat
    let insetRight: CGFloat
    let bandWidth: CGFloat
    let cutout: Cutout
    let homeButtonDiameter: CGFloat?
    let buttons: [Button]
    /// Default sRGB metal band midtone (0xRRGGBB) used for simulators or unknown enclosure colours.
    let defaultMetalRGB: UInt32
    /// Known enclosure colour codes (Apple's numeric or hex codes) -> sRGB metal midtone (0xRRGGBB).
    let enclosureColors: [String: UInt32]

    var pointSize: CGSize {
        CGSize(width: CGFloat(pixelWidth) / scale, height: CGFloat(pixelHeight) / scale)
    }
}

enum DeviceCatalogData {
    static let entries: [DeviceCatalogEntry] = [

"""

for e in entries {
    let ids = e.aliases.map { "\"\($0)\"" }.joined(separator: ", ")
    let cutoutStr: String
    switch e.cutout.kind {
    case "island":
        cutoutStr = ".island(width: \(fmt(e.cutout.width)), height: \(fmt(e.cutout.height)), top: \(fmt(e.cutout.top)))"
    case "notch":
        cutoutStr = ".notch(width: \(fmt(e.cutout.width)), height: \(fmt(e.cutout.height)))"
    default:
        cutoutStr = ".none"
    }
    let homeStr = e.homeButtonDiameter.map(fmt) ?? "nil"
    let btns = e.buttons.map { b in
        ".init(edge: .\(b.edge), center: \(fmt(b.center)), length: \(fmt(b.length)), control: .\(b.control), holds: \(b.holds))"
    }.joined(separator: ", ")
    let cols = e.colors.isEmpty
        ? "[:]"
        : "[" + e.colors.map { "\"\($0.code)\": \(hexLiteral($0.hex))" }.joined(separator: ", ") + "]"
    swiftOut += """
        // \(e.name) (\(e.bezelSource))
        DeviceCatalogEntry(
            primaryIdentifier: "\(e.primaryID)", identifiers: [\(ids)], marketingName: "\(e.name)",
            platform: .\(e.platform), family: .\(e.family),
            pixelWidth: \(e.pixelWidth), pixelHeight: \(e.pixelHeight), scale: \(fmt(e.scale)), ppi: \(fmt(e.ppi)), wideColor: \(e.wideColor),
            screenCornerRadius: \(fmt(e.screenCornerRadius)), bodyCornerRadius: \(fmt(e.bodyCornerRadius)),
            insetTop: \(fmt(e.insetTop)), insetLeft: \(fmt(e.insetLeft)), insetBottom: \(fmt(e.insetBottom)), insetRight: \(fmt(e.insetRight)),
            bandWidth: \(fmt(e.bandWidth)), cutout: \(cutoutStr), homeButtonDiameter: \(homeStr),
            buttons: [\(btns)],
            defaultMetalRGB: \(hexLiteral(e.defaultColorHex)), enclosureColors: \(cols)
        ),

    """
}

swiftOut += """
    ]
}

"""

let swiftPath = "\(repoRoot)/App/Sources/DeviceFrame/DeviceCatalog.generated.swift"
try swiftOut.write(toFile: swiftPath, atomically: true, encoding: .utf8)

// MARK: - Emit TypeScript catalog

var tsOut = """
// Generated by App/Scripts/generate-device-catalog.swift. Do not edit by hand.
//
// Per-model iPhone and iPad proportions, buttons and metal enclosure colours matching
// `App/Sources/DeviceFrame/DeviceCatalog.generated.swift`.

export interface CatalogButton {
  readonly edge: 'left' | 'right' | 'top';
  readonly center: number;
  readonly length: number;
  readonly control: 'mute' | 'volumeUp' | 'volumeDown' | 'lock';
  readonly holds: boolean;
}

export type CatalogCutout =
  | { readonly kind: 'island'; readonly width: number; readonly height: number; readonly top: number }
  | { readonly kind: 'notch'; readonly width: number; readonly height: number }
  | null;

export interface DeviceCatalogEntry {
  readonly id: string;
  readonly ids: readonly string[];
  readonly name: string;
  readonly platform: 'ios' | 'ipadOs';
  readonly family: 'phoneWithIsland' | 'phoneWithNotch' | 'phoneWithHomeButton' | 'tablet' | 'tabletWithHomeButton';
  readonly pixelWidth: number;
  readonly pixelHeight: number;
  readonly scale: number;
  readonly screenRadius: number;
  readonly bodyRadius: number;
  readonly insets: readonly [number, number, number, number]; // top, right, bottom, left
  readonly band: number;
  readonly cutout: CatalogCutout;
  readonly homeButton: number | null;
  readonly buttons: readonly CatalogButton[];
  readonly defaultMetal: string;
  readonly colors: Readonly<Record<string, string>>;
}

export const DEVICE_CATALOG: readonly DeviceCatalogEntry[] = [

"""

func cssHex(_ v: UInt32) -> String {
    String(format: "#%06x", v)
}

for e in entries {
    let ids = e.aliases.map { "'\($0)'" }.joined(separator: ", ")
    let plat = e.platform == "iPadOS" ? "ipadOs" : "ios"
    let cutoutStr: String
    switch e.cutout.kind {
    case "island":
        cutoutStr = "{ kind: 'island', width: \(fmt(e.cutout.width)), height: \(fmt(e.cutout.height)), top: \(fmt(e.cutout.top)) }"
    case "notch":
        cutoutStr = "{ kind: 'notch', width: \(fmt(e.cutout.width)), height: \(fmt(e.cutout.height)) }"
    default:
        cutoutStr = "null"
    }
    let homeStr = e.homeButtonDiameter.map(fmt) ?? "null"
    let btns = e.buttons.map { b in
        "{ edge: '\(b.edge)', center: \(fmt(b.center)), length: \(fmt(b.length)), control: '\(b.control)', holds: \(b.holds) }"
    }.joined(separator: ", ")
    let cols = "{" + e.colors.map { " '\($0.code)': '\(cssHex($0.hex))'" }.joined(separator: ",") + (e.colors.isEmpty ? "" : " ") + "}"
    let escapedName = e.name.replacingOccurrences(of: "'", with: "\\'")
    tsOut += """
      {
        id: '\(e.primaryID)', ids: [\(ids)], name: '\(escapedName)', platform: '\(plat)', family: '\(e.family)',
        pixelWidth: \(e.pixelWidth), pixelHeight: \(e.pixelHeight), scale: \(fmt(e.scale)),
        screenRadius: \(fmt(e.screenCornerRadius)), bodyRadius: \(fmt(e.bodyCornerRadius)),
        insets: [\(fmt(e.insetTop)), \(fmt(e.insetRight)), \(fmt(e.insetBottom)), \(fmt(e.insetLeft))],
        band: \(fmt(e.bandWidth)), cutout: \(cutoutStr), homeButton: \(homeStr),
        buttons: [\(btns)],
        defaultMetal: '\(cssHex(e.defaultColorHex))', colors: \(cols),
      },

    """
}

tsOut += "];\n"

let tsPath = "\(repoRoot)/Packages/TetherRemote/Web/src/lib/deviceCatalog.generated.ts"
try tsOut.write(toFile: tsPath, atomically: true, encoding: .utf8)

let publishedCount = entries.filter { $0.bezelSource == "published-mm" }.count
let chromeCount = entries.filter { $0.bezelSource == "xcode-chrome" }.count
let colorCount = entries.reduce(0) { $0 + $1.colors.count }
print("Generated \(entries.count) models (\(publishedCount) published-mm, \(chromeCount) xcode-chrome), \(colorCount) enclosure color entries.")
print("  Swift: \(swiftPath)")
print("  TS:    \(tsPath)")
