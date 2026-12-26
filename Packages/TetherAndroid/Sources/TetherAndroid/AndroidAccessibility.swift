import CoreGraphics
import Foundation
import TetherCore

/// Maps a `uiautomator dump` hierarchy to the core's `UIElement` tree.
///
/// uiautomator reports bounds in pixels of the screen as it is shown (rotated); the core wants
/// display points in the native orientation, so each frame is turned back and divided by the
/// scale.
public enum AndroidAccessibility {
    public struct Geometry: Sendable, Hashable {
        /// Framebuffer size in the native (portrait) orientation, in pixels.
        public var nativePixelSize: CGSize
        public var scale: Double
        public var orientation: DeviceOrientation

        public init(nativePixelSize: CGSize, scale: Double, orientation: DeviceOrientation) {
            self.nativePixelSize = nativePixelSize
            self.scale = scale
            self.orientation = orientation
        }

        /// A rectangle in shown (rotated) pixels as native display points.
        func nativePoints(forShownPixels rect: CGRect) -> CGRect {
            let a = orientation.nativePoint(for: CGPoint(x: rect.minX, y: rect.minY), in: nativePixelSize)
            let b = orientation.nativePoint(for: CGPoint(x: rect.maxX, y: rect.maxY), in: nativePixelSize)
            return CGRect(
                x: min(a.x, b.x) / scale, y: min(a.y, b.y) / scale,
                width: abs(a.x - b.x) / scale, height: abs(a.y - b.y) / scale)
        }
    }

    /// Parses the XML `uiautomator dump` writes. The root is an "Application" element covering
    /// the whole display, with one child per window uiautomator saw. The hierarchy's own
    /// `rotation` attribute, when present, overrides `geometry.orientation`.
    public static func tree(fromDump xml: Data, geometry: Geometry) throws -> UIElement {
        let builder = TreeBuilder(geometry: geometry)
        let parser = XMLParser(data: xml)
        parser.delegate = builder
        guard parser.parse(), let root = builder.root else {
            let reason = parser.parserError?.localizedDescription ?? "no hierarchy"
            throw DeviceError.operationFailed("Could not read the accessibility tree: \(reason).")
        }
        return root
    }

    /// The XML from a dump's output, which may carry a trailing "UI hierchary dumped to: …" line.
    public static func xml(fromDumpOutput text: String) -> Data? {
        guard let start = text.range(of: "<?xml") ?? text.range(of: "<hierarchy"),
            let end = text.range(of: "</hierarchy>", options: .backwards)
        else { return nil }
        return Data(text[start.lowerBound..<end.upperBound].utf8)
    }

    static func dump(over adb: any AdbTransport) async throws -> (xml: Data, rotation: Int) {
        let deadline = ContinuousClock.now + .seconds(30)
        for attempt in 0..<3 {
            try Task.checkCancellation()
            let remaining = deadline - ContinuousClock.now
            guard remaining > .zero else { throw DeviceError.timedOut("the Android accessibility tree") }
            let path = "/data/local/tmp/tether-ui-\(UUID().uuidString).xml"
            let result = try await adb.shell(
                "\(AndroidParsing.rotationCommand); uiautomator dump \(path) >/dev/null && cat \(path); rm -f \(path)",
                timeout: remaining)
            let output = result.output
            if let xml = xml(fromDumpOutput: output) {
                let report = output.prefix { $0 != "<" }
                return (xml, AndroidParsing.displayRotation(String(report)) ?? 0)
            }
            guard result.errorText.contains("null root node"), attempt < 2 else { break }
            try await Task.sleep(for: .milliseconds(150))
        }
        throw DeviceError.operationFailed("uiautomator could not read the screen. Wait for the Android window to settle and try again.")
    }

    /// "[0,63][1080,210]" as a rectangle.
    public static func bounds(_ text: String) -> CGRect? {
        guard let match = text.firstMatch(of: /\[(-?\d+),(-?\d+)\]\[(-?\d+),(-?\d+)\]/),
            let x1 = Double(match.1), let y1 = Double(match.2), let x2 = Double(match.3), let y2 = Double(match.4)
        else { return nil }
        return CGRect(x: x1, y: y1, width: max(0, x2 - x1), height: max(0, y2 - y1))
    }

    /// The core's role (macOS accessibility names without "AX", as simulators report them) for
    /// an Android view class.
    public static func role(forClass className: String, attributes: [String: String] = [:]) -> String {
        let name = className.split(separator: ".").last.map(String.init) ?? className
        switch name {
        case "Button", "ImageButton", "MaterialButton", "FloatingActionButton", "AppCompatButton", "AppCompatImageButton":
            return "Button"
        case "TextView", "AppCompatTextView", "MaterialTextView", "CheckedTextView":
            return attributes["clickable"] == "true" ? "Button" : "StaticText"
        case "EditText", "AppCompatEditText", "TextInputEditText", "AutoCompleteTextView", "SearchAutoComplete":
            return attributes["password"] == "true" ? "SecureTextField" : "TextField"
        case "ImageView", "AppCompatImageView":
            return attributes["clickable"] == "true" ? "Button" : "Image"
        case "CheckBox", "AppCompatCheckBox", "MaterialCheckBox": return "CheckBox"
        case "Switch", "SwitchCompat", "SwitchMaterial", "ToggleButton": return "Switch"
        case "RadioButton", "AppCompatRadioButton": return "RadioButton"
        case "SeekBar", "AppCompatSeekBar", "Slider": return "Slider"
        case "ProgressBar": return "ProgressIndicator"
        case "ScrollView", "HorizontalScrollView", "NestedScrollView", "RecyclerView", "ListView", "GridView", "ViewPager":
            return "ScrollArea"
        case "WebView": return "WebArea"
        case "Spinner": return "PopUpButton"
        case "TabWidget", "TabLayout": return "TabGroup"
        default:
            if attributes["clickable"] == "true" { return "Button" }
            if attributes["scrollable"] == "true" { return "ScrollArea" }
            return "Group"
        }
    }

    static func element(attributes: [String: String], geometry: Geometry) -> UIElement {
        let className = attributes["class"] ?? ""
        let role = role(forClass: className, attributes: attributes)
        let text = attributes["password"] == "true" ? nil : attributes["text"].flatMap { $0.isEmpty ? nil : $0 }
        let description = attributes["content-desc"].flatMap { $0.isEmpty ? nil : $0 }
        let isField = role == "TextField" || role == "SecureTextField"
        let isToggle = attributes["checkable"] == "true"
        var label = description ?? (isField ? nil : text)
        var value: String?
        if isField {
            value = text
            // An empty field shows its hint as its text; keep it as the label so agents find it.
            if label == nil, let hint = attributes["hint"], !hint.isEmpty { label = hint }
        } else if role == "Slider" {
            // Some accessibility providers put the percentage in the text or the state
            // description. Leave an omitted range unknown so no slider value is invented.
            value = attributes["state-description"] ?? attributes["stateDescription"] ?? text
            if value == text { label = description }
        } else if isToggle, let checked = attributes["checked"], checked == "true" || checked == "false" {
            value = checked == "true" ? "1" : "0"
        }
        var traits: [String] = []
        for (attribute, trait) in [
            ("selected", "selected"), ("focused", "focused"), ("scrollable", "scrollable"),
            ("long-clickable", "longClickable"), ("password", "secure"),
        ] where attributes[attribute] == "true" {
            traits.append(trait)
        }
        if isField && attributes["focused"] == "true" && attributes["password"] == "false" {
            traits.append("nonSecure")
        }
        if isToggle && !isField {
            traits.append("checkable")
            if attributes["checked"] == "true" { traits.append("checked") }
        }
        let identifier = attributes["resource-id"].flatMap { $0.isEmpty ? nil : $0 }
        let frame = bounds(attributes["bounds"] ?? "").map(geometry.nativePoints) ?? .zero
        return UIElement(
            role: role, label: label, value: value, identifier: identifier,
            hint: attributes["hint"].flatMap { $0.isEmpty || $0 == label ? nil : $0 },
            frame: frame, isEnabled: attributes["enabled"] != "false", traits: traits)
    }

    /// A node as read, with what is needed to tell whether a view drawn in front hides it.
    private struct ReadNode {
        var element: UIElement
        /// The order among its siblings in which Android draws it (higher is in front), when the
        /// reader reports it. `uiautomator dump` does not.
        var drawingOrder: Int?
        /// Whether a touch on it stops here instead of reaching what lies behind.
        var takesTouches: Bool
        var children: [ReadNode] = []
    }

    /// The drawing orders of one parent's children, with the ones Android left out filled in
    /// where they follow from the rest, and nil where they cannot be known.
    ///
    /// Android numbers a parent's children from 1 in the order it draws them, each counting the
    /// views drawn before it. A view whose node comes from a node provider (a web page) reports
    /// 0 instead. When the known numbers leave no room below them (each is one more than the
    /// number of known siblings below it), nothing unknown is drawn before them, so every
    /// unknown sibling is drawn after all of them, in front. Otherwise an unknown sibling's
    /// place is unknown (nil). Children that all report 0 keep 0: they are drawn at one height
    /// as far as Tether can tell. `uiautomator dump` reports no order at all (nil).
    static func drawingOrders(_ reported: [Int?]) -> [Int?] {
        let known = reported.compactMap { $0 }.filter { $0 > 0 }
        guard !known.isEmpty, reported.contains(0) else { return reported }
        let fillsBack = known.max() == known.count && Set(known).count == known.count
        let front = fillsBack ? known.count + 1 : nil
        return reported.map { $0 == 0 ? front : $0 }
    }

    /// The element tree without the nodes a view drawn in front of them covers completely.
    ///
    /// Android reports every view of a window as visible to the user, also those another view
    /// hides: a web page laid over native buttons leaves the buttons in the tree. A node is left
    /// out when a sibling of it, or of one of its ancestors, is drawn after it, takes touches
    /// itself (clickable, scrollable, a web page, a field or a slider) and contains its whole
    /// frame: a touch there goes to that view and never to the node. Siblings drawn at the same
    /// height, nodes without a drawing order and a cover that leaves part of the node out keep it.
    private static func uncovered(_ node: ReadNode, covers: [CGRect]) -> UIElement {
        var element = node.element
        let orders = drawingOrders(node.children.map(\.drawingOrder))
        element.children = node.children.indices.compactMap { index in
            let child = node.children[index]
            var inherited = covers
            if let order = orders[index] {
                for (other, sibling) in zip(orders, node.children)
                where sibling.takesTouches && !sibling.element.frame.isEmpty {
                    if let other, other > order { inherited.append(sibling.element.frame) }
                }
            }
            let frame = child.element.frame
            if !frame.isEmpty, inherited.contains(where: { $0.contains(frame) }) { return nil }
            return uncovered(child, covers: inherited)
        }
        return element
    }

    private final class TreeBuilder: NSObject, XMLParserDelegate {
        var geometry: Geometry
        var stack: [ReadNode] = []
        var root: UIElement?

        init(geometry: Geometry) {
            self.geometry = geometry
        }

        func parser(
            _ parser: XMLParser, didStartElement elementName: String, namespaceURI: String?, qualifiedName: String?,
            attributes: [String: String] = [:]
        ) {
            switch elementName {
            case "hierarchy":
                // The dump says how the screen was turned when it was taken; that beats the
                // orientation the caller last saw.
                if let rotation = attributes["rotation"].flatMap(Int.init) {
                    geometry.orientation = AndroidParsing.orientation(rotation: rotation)
                }
                let size = geometry.nativePixelSize
                stack.append(ReadNode(
                    element: UIElement(
                        role: "Application", label: nil,
                        frame: CGRect(x: 0, y: 0, width: size.width / geometry.scale, height: size.height / geometry.scale)),
                    drawingOrder: nil, takesTouches: false))
            case "node":
                // Keep the window owner separate from its views' resource IDs. Permission
                // prompts are only actionable when Android's permission controller owns them.
                if stack.count == 1 {
                    stack[0].element.identifier = stack[0].children.isEmpty ? attributes["package"] : nil
                }
                let element = AndroidAccessibility.element(attributes: attributes, geometry: geometry)
                let takesTouches = attributes["clickable"] == "true" || attributes["scrollable"] == "true"
                    || ["Slider", "TextField", "SecureTextField", "WebArea"].contains(element.role)
                stack.append(ReadNode(
                    element: element, drawingOrder: attributes["drawing-order"].flatMap(Int.init),
                    takesTouches: takesTouches))
            default:
                break
            }
        }

        func parser(_ parser: XMLParser, didEndElement elementName: String, namespaceURI: String?, qualifiedName: String?) {
            guard elementName == "hierarchy" || elementName == "node", let node = stack.popLast() else { return }
            if stack.isEmpty {
                root = AndroidAccessibility.uncovered(node, covers: [])
            } else {
                stack[stack.count - 1].children.append(node)
            }
        }
    }
}
