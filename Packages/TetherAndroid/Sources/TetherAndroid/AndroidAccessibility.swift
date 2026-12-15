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
                "dumpsys window displays | grep mCurrentRotation; uiautomator dump \(path) >/dev/null && cat \(path); rm -f \(path)",
                timeout: remaining)
            let output = result.output
            if let xml = xml(fromDumpOutput: output) {
                return (xml, AndroidParsing.displayRotation(output) ?? 0)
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

    private final class TreeBuilder: NSObject, XMLParserDelegate {
        var geometry: Geometry
        var stack: [UIElement] = []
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
                stack.append(
                    UIElement(
                        role: "Application", label: nil,
                        frame: CGRect(x: 0, y: 0, width: size.width / geometry.scale, height: size.height / geometry.scale)))
            case "node":
                // Keep the window owner separate from its views' resource IDs. Permission
                // prompts are only actionable when Android's permission controller owns them.
                if stack.count == 1 {
                    stack[0].identifier = stack[0].children.isEmpty ? attributes["package"] : nil
                }
                stack.append(AndroidAccessibility.element(attributes: attributes, geometry: geometry))
            default:
                break
            }
        }

        func parser(_ parser: XMLParser, didEndElement elementName: String, namespaceURI: String?, qualifiedName: String?) {
            guard elementName == "hierarchy" || elementName == "node", let element = stack.popLast() else { return }
            if stack.isEmpty {
                root = element
            } else {
                stack[stack.count - 1].children.append(element)
            }
        }
    }
}
