import CoreGraphics
import CoreText
import Foundation
import ImageIO
import TetherCore
import TetherRemoteHost
import UniformTypeIdentifiers

/// The demo host's answers to the `lookin_` tools: a made-up app, "Notes Demo", whose views
/// match the fake devices' test pattern (a gradient, a light band at the top, three rounded
/// rows), in the JSON shapes the core writes for `format: "json"`. Its views are drawn here, so
/// the browser's view inspector can be tried without an app that links LookinServer.
///
/// The app answers on iPhones and iPads while it is in front: launching another app puts it in
/// the background, which shows the inspector's fallback. A second app, always in the background,
/// gives the inspector's app chooser something to choose between.
struct DemoLookin {
    static let bundleID = "com.example.Notes"
    static let name = "Notes Demo"
    static let backgroundBundleID = "com.example.Recipes"
    static let backgroundName = "Recipes Demo"

    /// One view, with its frame in its parent's coordinates.
    struct View {
        var id: Int
        var parent: Int?
        var chain: [String]
        var frame: CGRect
        var bounds: CGRect? = nil
        var hidden = false
        var alpha = 1.0
        var viewController: String? = nil
        var text: String? = nil
        var ivar: String? = nil
        var role: String? = nil
        var background: (red: Double, green: Double, blue: Double, alpha: Double)? = nil
        var cornerRadius = 0.0
        var keyWindow = false
        var fontSize = 17.0
        var textColor = (red: 0.0, green: 0.0, blue: 0.0, alpha: 1.0)
    }

    let views: [View]
    let screen: CGSize

    init(screen: CGSize) {
        self.screen = screen
        let width = screen.width
        let height = screen.height
        var views: [View] = [
            View(id: 1, parent: nil, chain: ["UIWindow", "UIView"], frame: CGRect(origin: .zero, size: screen), keyWindow: true),
            View(id: 3, parent: 1, chain: ["UITransitionView", "UIView"], frame: CGRect(origin: .zero, size: screen)),
            View(id: 5, parent: 3, chain: ["UIDropShadowView", "UIView"], frame: CGRect(origin: .zero, size: screen)),
            View(
                id: 7, parent: 5, chain: ["UILayoutContainerView", "UIView"], frame: CGRect(origin: .zero, size: screen),
                viewController: "UINavigationController"
            ),
            View(id: 9, parent: 7, chain: ["UINavigationTransitionView", "UIView"], frame: CGRect(origin: .zero, size: screen)),
            View(id: 11, parent: 9, chain: ["UIViewControllerWrapperView", "UIView"], frame: CGRect(origin: .zero, size: screen)),
            View(
                id: 13, parent: 11, chain: ["UIView"], frame: CGRect(origin: .zero, size: screen),
                viewController: "NotesListViewController", background: (0.11, 0.13, 0.22, 1)
            ),
            View(
                id: 15, parent: 13, chain: ["UITableView", "UIScrollView", "UIView"],
                frame: CGRect(x: 0, y: 54, width: width, height: height - 54), ivar: "NotesListViewController._tableView"
            ),
        ]
        let titles = ["Groceries", "Trip to Lisbon", "Ideas"]
        for (index, title) in titles.enumerated() {
            let cell = 17 + index * 6
            let row = CGRect(x: 24, y: 146 + Double(index) * 70, width: width - 48, height: 50)
            views += [
                View(
                    id: cell, parent: 15, chain: ["NotesCell", "UITableViewCell", "UIView"], frame: row,
                    background: (1, 1, 1, 0.16), cornerRadius: 12
                ),
                View(
                    id: cell + 2, parent: cell, chain: ["UITableViewCellContentView", "UIView"],
                    frame: CGRect(origin: .zero, size: row.size)
                ),
                View(
                    id: cell + 4, parent: cell + 2, chain: ["UILabel", "UIView"],
                    frame: CGRect(x: 16, y: 14, width: row.width - 32, height: 22), text: title, ivar: "NotesCell._titleLabel",
                    textColor: (1, 1, 1, 1)
                ),
            ]
        }
        // A row the table has laid out below the screen, which only Show Clipped Content draws.
        views += [
            View(
                id: 47, parent: 15, chain: ["NotesCell", "UITableViewCell", "UIView"],
                frame: CGRect(x: 24, y: height - 42, width: width - 48, height: 50), background: (1, 1, 1, 0.16), cornerRadius: 12
            ),
            View(id: 49, parent: 47, chain: ["UITableViewCellContentView", "UIView"], frame: CGRect(x: 0, y: 0, width: width - 48, height: 50)),
            View(
                id: 51, parent: 49, chain: ["UILabel", "UIView"], frame: CGRect(x: 16, y: 14, width: width - 80, height: 22),
                text: "Archive", ivar: "NotesCell._titleLabel", textColor: (1, 1, 1, 1)
            ),
        ]
        views += [
            View(
                id: 35, parent: 7, chain: ["UINavigationBar", "UIView"], frame: CGRect(x: 0, y: 0, width: width, height: 54),
                background: (1, 1, 1, 0.9)
            ),
            View(
                id: 37, parent: 35, chain: ["_UIBarBackground", "UIView"], frame: CGRect(x: 0, y: 0, width: width, height: 54),
                role: "_UIBarBackground"
            ),
            View(
                id: 39, parent: 37, chain: ["_UIBarBackgroundShadowView", "UIView"], frame: CGRect(x: 0, y: 54, width: width, height: 0.33),
                hidden: true, background: (0, 0, 0, 0.3)
            ),
            View(
                id: 41, parent: 35, chain: ["_UINavigationBarContentView", "UIView"], frame: CGRect(x: 0, y: 0, width: width, height: 54)
            ),
            View(
                id: 43, parent: 41, chain: ["UILabel", "UIView"], frame: CGRect(x: width / 2 - 40, y: 16, width: 80, height: 22),
                text: "Notes", fontSize: 17
            ),
            View(
                id: 45, parent: 13, chain: ["UIActivityIndicatorView", "UIView"],
                frame: CGRect(x: width / 2 - 18, y: height / 2 - 18, width: 36, height: 36),
                alpha: 0, ivar: "NotesListViewController._spinner"
            ),
        ]
        self.views = views
    }

    // MARK: Placing

    /// Each view's frame on screen, depth and whether it or an ancestor is hidden, in order.
    private func placed() -> [Int: (screen: CGRect, depth: Int, hidden: Bool)] {
        var result: [Int: (screen: CGRect, depth: Int, hidden: Bool)] = [:]
        for view in views {
            let hiddenHere = view.hidden || view.alpha <= 0.01
            guard let parentID = view.parent, let parent = result[parentID],
                  let parentView = views.first(where: { $0.id == parentID }) else {
                result[view.id] = (view.frame, 0, hiddenHere)
                continue
            }
            let origin = parentView.bounds?.origin ?? .zero
            let screen = view.frame.offsetBy(dx: parent.screen.minX - origin.x, dy: parent.screen.minY - origin.y)
            result[view.id] = (screen, parent.depth + 1, parent.hidden || hiddenHere)
        }
        return result
    }

    private func view(_ id: Int) -> View? {
        views.first { $0.id == id }
    }

    // MARK: Answers

    func status(device: String, foreground: Bool) -> String {
        Self.json([
            "device": device,
            "foreground": foreground ? Self.bundleID : nil,
            "apps": [[
                "name": Self.name, "bundleId": Self.bundleID, "displayName": "\(Self.name) (\(Self.bundleID))",
                "serverVersion": "1.2.8", "protocolVersion": 7, "supported": true, "inBackground": !foreground,
                "foreground": foreground, "screen": ["width": screen.width, "height": screen.height],
            ], [
                "name": Self.backgroundName, "bundleId": Self.backgroundBundleID,
                "displayName": "\(Self.backgroundName) (\(Self.backgroundBundleID))", "serverVersion": "1.2.8",
                "protocolVersion": 7, "supported": true, "inBackground": true, "foreground": false, "screen": nil,
            ]],
            "setup": Self.setup,
        ] as [String: Any?])
    }

    func hierarchy(device: String, includeHidden: Bool, includeText: Bool, limit: Int) -> String {
        let placed = placed()
        let visible = views.filter { includeHidden || placed[$0.id]?.hidden == false }
        let shown = visible.prefix(limit)
        return Self.json([
            "app": ["name": Self.name, "bundleId": Self.bundleID],
            "device": device,
            "screen": ["width": screen.width, "height": screen.height],
            "views": shown.map { viewJSON($0, placed: placed, includeText: includeText) },
            "total": visible.count,
            "omitted": visible.count - shown.count,
            "hiddenLeftOut": includeHidden ? 0 : views.count - visible.count,
        ] as [String: Any?])
    }

    func attributes(_ id: Int) -> String? {
        guard let view = view(id) else { return nil }
        let placed = placed()
        let bounds = view.bounds ?? CGRect(origin: .zero, size: view.frame.size)
        var groups: [[String: Any?]] = [
            group("l", "Layout", [
                attribute("l_f_f", 20, "frame", Self.rect(view.frame)),
                attribute("l_b_b", 20, "bounds", Self.rect(bounds)),
                attribute("l_p_p", 18, "position", ["type": "point", "x": view.frame.midX, "y": view.frame.midY], display: "{x \(Self.number(view.frame.midX)), y \(Self.number(view.frame.midY))}"),
            ]),
            group("vl", "View and layer", [
                attribute("vl_v_h", 14, "hidden", ["type": "bool", "value": view.hidden]),
                attribute("vl_v_o", 12, "alpha", ["type": "number", "value": view.alpha]),
                attribute("vl_i_i", 14, "user_interaction_enabled", ["type": "bool", "value": view.text == nil]),
                attribute("vl_i_m", 14, "clips_to_bounds", ["type": "bool", "value": view.cornerRadius > 0]),
                attribute("vl_c_r", 12, "corner_radius", ["type": "number", "value": view.cornerRadius]),
                attribute("vl_b_b", 27, "background_color", view.background.map(Self.color) ?? ["type": "none"]),
                attribute("vl_t_t", 8, "tag", ["type": "integer", "value": 0]),
            ]),
        ]
        if let text = view.text {
            groups.append(group("lb", "Label", [
                attribute("lb_t_t", 24, "text", ["type": "text", "value": text]),
                attribute("lb_t_c", 27, "text_color", Self.color(view.textColor)),
                attribute("lb_f_s", 12, "font_size", ["type": "number", "value": view.fontSize]),
                attribute("lb_n_n", 8, "number_of_lines", ["type": "integer", "value": 1]),
            ]))
        }
        if view.chain.contains("UIScrollView") {
            groups.append(group("sv", "Scroll view", [
                attribute("sv_o_o", 18, "content_offset", ["type": "point", "x": 0, "y": 0], display: "{x 0, y 0}"),
            ]))
        }
        let settable = groups.flatMap { ($0["attributes"] as? [[String: Any?]]) ?? [] }.compactMap { $0["name"] as? String }
        return Self.json([
            "view": viewJSON(view, placed: placed, includeText: true),
            "groups": groups,
            "settable": settable,
        ] as [String: Any?])
    }

    /// The views' images, each without its subviews, as `lookin_view_image` with `ids` returns them.
    func images(_ ids: [Int], scale: Double = 2) -> RemoteToolOutput {
        var entries: [[String: Any]] = []
        var failed: [[String: Any]] = []
        var images: [RemoteToolImage] = []
        for id in ids {
            guard let view = view(id), let png = Self.draw(view, scale: scale) else {
                failed.append(["id": id, "reason": "There is no view #\(id) now."])
                continue
            }
            entries.append([
                "id": id, "image": images.count,
                "width": Int((view.frame.width * scale).rounded()), "height": Int((view.frame.height * scale).rounded()),
            ])
            images.append(RemoteToolImage(mimeType: "image/png", data: png))
        }
        let text = Self.json(["images": entries, "failed": failed, "remaining": [Int]()] as [String: Any])
        return RemoteToolOutput(text: text, images: images)
    }

    private func viewJSON(_ view: View, placed: [Int: (screen: CGRect, depth: Int, hidden: Bool)], includeText: Bool) -> [String: Any?] {
        let place = placed[view.id] ?? (view.frame, 0, false)
        var json: [String: Any?] = [
            "id": view.id, "layer": view.id + 1, "parent": view.parent, "class": view.chain[0], "classChain": view.chain,
            "frame": Self.frame(view.frame), "bounds": Self.frame(view.bounds ?? CGRect(origin: .zero, size: view.frame.size)),
            "screen": Self.frame(place.screen), "depth": place.depth, "hidden": view.hidden, "alpha": view.alpha,
            "effectivelyHidden": place.hidden, "canDraw": true,
        ]
        if view.keyWindow { json["keyWindow"] = true }
        if let controller = view.viewController { json["viewController"] = controller }
        if includeText, let text = view.text { json["text"] = text }
        if let ivar = view.ivar { json["ivars"] = [ivar] }
        if let role = view.role { json["role"] = role }
        if let background = view.background { json["backgroundAlpha"] = background.alpha }
        return json
    }

    private func group(_ id: String, _ title: String, _ attributes: [[String: Any?]]) -> [String: Any?] {
        ["id": id, "title": title, "attributes": attributes]
    }

    private func attribute(_ id: String, _ type: Int, _ name: String?, _ value: [String: Any], display: String? = nil) -> [String: Any?] {
        var entry: [String: Any?] = ["id": id, "type": type, "value": value, "display": display ?? Self.display(value)]
        if let name { entry["name"] = name }
        return entry
    }

    // MARK: Drawing

    /// One view's own content, without its subviews, as LookinServer draws it.
    private static func draw(_ view: View, scale: Double) -> Data? {
        let width = max(1, Int((view.frame.width * scale).rounded()))
        let height = max(1, Int((view.frame.height * scale).rounded()))
        guard let context = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return nil }
        // Top-left origin, in points.
        context.translateBy(x: 0, y: CGFloat(height))
        context.scaleBy(x: scale, y: -scale)
        let size = view.frame.size
        if view.id == 13 {
            let colors = [CGColor(red: 0.11, green: 0.13, blue: 0.22, alpha: 1), CGColor(red: 0.20, green: 0.33, blue: 0.55, alpha: 1)] as CFArray
            if let gradient = CGGradient(colorsSpace: CGColorSpaceCreateDeviceRGB(), colors: colors, locations: [0, 1]) {
                context.drawLinearGradient(gradient, start: .zero, end: CGPoint(x: 0, y: size.height), options: [])
            }
        } else if let background = view.background {
            context.setFillColor(CGColor(red: background.red, green: background.green, blue: background.blue, alpha: background.alpha))
            let rect = CGRect(origin: .zero, size: size)
            context.addPath(CGPath(roundedRect: rect, cornerWidth: view.cornerRadius, cornerHeight: view.cornerRadius, transform: nil))
            context.fillPath()
        }
        if let text = view.text {
            let color = CGColor(red: view.textColor.red, green: view.textColor.green, blue: view.textColor.blue, alpha: view.textColor.alpha)
            let font = CTFontCreateUIFontForLanguage(.system, view.fontSize, nil)
                ?? CTFontCreateWithName("Helvetica" as CFString, view.fontSize, nil)
            let string = NSAttributedString(string: text, attributes: [
                NSAttributedString.Key(kCTFontAttributeName as String): font,
                NSAttributedString.Key(kCTForegroundColorAttributeName as String): color,
            ])
            let line = CTLineCreateWithAttributedString(string)
            let lineWidth = CTLineGetTypographicBounds(line, nil, nil, nil)
            // Core Text draws upwards from a baseline: flip back for the text alone.
            context.saveGState()
            context.translateBy(x: 0, y: size.height)
            context.scaleBy(x: 1, y: -1)
            let x = view.id == 43 ? (size.width - lineWidth) / 2 : 0
            context.textPosition = CGPoint(x: x, y: (size.height - view.fontSize) / 2 + 3)
            CTLineDraw(line, context)
            context.restoreGState()
        }
        guard let image = context.makeImage() else { return nil }
        let data = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(destination, image, nil)
        guard CGImageDestinationFinalize(destination) else { return nil }
        return data as Data
    }

    // MARK: JSON

    static let setup = "To inspect an app, link LookinServer (https://github.com/QMUI/LookinServer) into its Debug build, run it in the foreground, and quit the Lookin app if it is connected (LookinServer serves one client at a time)."

    private static func frame(_ rect: CGRect) -> [String: Double] {
        ["x": rect.minX, "y": rect.minY, "width": rect.width, "height": rect.height]
    }

    private static func rect(_ rect: CGRect) -> [String: Any] {
        ["type": "rect", "x": rect.minX, "y": rect.minY, "width": rect.width, "height": rect.height]
    }

    private static func color(_ color: (red: Double, green: Double, blue: Double, alpha: Double)) -> [String: Any] {
        let byte = { (value: Double) in Int((min(max(value, 0), 1) * 255).rounded()) }
        var hex = String(format: "#%02X%02X%02X", byte(color.red), byte(color.green), byte(color.blue))
        if color.alpha < 1 { hex += String(format: "%02X", byte(color.alpha)) }
        return ["type": "color", "red": color.red, "green": color.green, "blue": color.blue, "alpha": color.alpha, "hex": hex]
    }

    private static func number(_ value: Double) -> String {
        value.rounded() == value ? String(Int(value)) : String(format: "%.2f", value)
            .replacingOccurrences(of: #"\.?0+$"#, with: "", options: .regularExpression)
    }

    /// The core's `describe` for the values the demo uses.
    private static func display(_ value: [String: Any]) -> String {
        switch value["type"] as? String {
        case "bool": "\(value["value"] as? Bool ?? false)"
        case "integer": "\(value["value"] as? Int ?? 0)"
        case "number": number(value["value"] as? Double ?? 0)
        case "text": "\"\(value["value"] as? String ?? "")\""
        case "color": value["hex"] as? String ?? ""
        case "rect":
            "{x \(number(value["x"] as? Double ?? 0)), y \(number(value["y"] as? Double ?? 0)), "
                + "width \(number(value["width"] as? Double ?? 0)), height \(number(value["height"] as? Double ?? 0))}"
        default: "nil"
        }
    }

    /// JSON for `[String: Any?]` trees, with nils written as null and keys sorted.
    private static func json(_ value: Any) -> String {
        func clean(_ value: Any?) -> Any {
            switch value {
            case nil: return NSNull()
            case let dictionary as [String: Any?]: return dictionary.mapValues(clean)
            case let dictionary as [String: Any]: return dictionary.mapValues { clean($0) }
            case let array as [Any?]: return array.map(clean)
            case let array as [Any]: return array.map { clean($0) }
            case let some?: return some
            }
        }
        let cleaned = clean(value)
        guard let data = try? JSONSerialization.data(withJSONObject: cleaned, options: [.sortedKeys, .withoutEscapingSlashes]) else {
            return "{}"
        }
        return String(decoding: data, as: UTF8.self)
    }
}
