import Foundation
import TetherCore
import TetherPhysicalBridge

/// A subscription pushes a skeleton followed by a complete tree. Only the application keeps
/// its object ID between pushes. Check both child orders for the same structure and process
/// ownership before exposing any of the second push's contents.
struct AccessibilityTree {
    enum Failure: LocalizedError {
        case invalid, changed, window

        var errorDescription: String? {
            switch self {
            case .invalid: "The device did not return a complete accessibility tree. Unlock it and try again."
            case .changed: "The screen changed while reading its accessibility tree. Try again."
            case .window: "Open the app full screen to read its accessibility elements."
            }
        }
    }

    private struct Key: Hashable {
        let pid: Int32
        let id: UInt64

        init(_ ref: TPBAXReference) {
            pid = ref.pid
            id = ref.objectID
        }
    }

    private struct Shape: Equatable {
        struct Branch: Equatable {
            let pid: Int32
            let count: Int
        }
        let root: Key
        var children = [Branch]()
        var navigation = [Branch]()
    }

    private var pending: Shape?
    private static let limit = 4096
    private typealias Attributes = [NSNumber: Any]

    mutating func accept(_ data: Data) throws -> UIElement? {
        guard let message = TPBAXUnarchive(data, TPBAXResponse.self) as? TPBAXResponse,
              message.errorCode == 0 else { throw Failure.invalid }
        guard message.requestType == 11 else { return nil }
        guard let dump = message.result as? [String: Any],
              let records = dump["treeDump"] as? [TPBAXResponse], records.count <= 32768 else { throw Failure.invalid }
        let kind = dump["treeDumpType"] as? String
        if (records.isEmpty && kind == nil) || kind == "AXPTreeDumpTypeTreeDestroyed" {
            pending = nil
            return nil
        }
        let initial = kind == "AXPTreeDumpTypeInitialDump"
        guard initial || kind == "AXPTreeDumpTypeAdditionalData" else { throw Failure.invalid }
        var root: Key?
        var nodes = [Key: Attributes]()
        var singles = [Key: Attributes]()
        for response in records {
            switch response.requestType {
            case 4: // Frontmost application
                guard root == nil, let app = response.result as? TPBAXReference, app.application else { throw Failure.invalid }
                root = Key(app)
            case 5: // All attributes of an element
                guard let ref = response.target, let attributes = response.result as? Attributes,
                      nodes.count < Self.limit, nodes[Key(ref)] == nil else { throw Failure.invalid }
                nodes[Key(ref)] = attributes
            case 2: // Individual attributes, including those supplied after the bulk record
                if let ref = response.target, let value = response.result {
                    singles[Key(ref), default: [:]][NSNumber(value: response.attribute)] = value
                }
            default: break
            }
        }
        guard let root else { throw Failure.invalid }
        var shape = Shape(root: root)
        var seen = Set<Key>()
        func walk(_ key: Key, depth: Int, navigation: Bool) throws -> UIElement? {
            guard depth <= 64, seen.insert(key).inserted, var attributes = nodes[key],
                  let children = attributes[navigation ? 9 : 8] as? [TPBAXReference],
                  children.count <= Self.limit else { throw Failure.invalid }
            let branch = Shape.Branch(pid: key.pid, count: children.count)
            if navigation { shape.navigation.append(branch) } else { shape.children.append(branch) }
            let elements = try children.compactMap { try walk(Key($0), depth: depth + 1, navigation: navigation) }
            guard !initial, !navigation else { return nil }
            if let values = singles[key] { attributes.merge(values) { _, value in value } }
            return try Self.element(attributes, root: depth == 0, children: elements)
        }
        try Task.checkCancellation()
        _ = try walk(root, depth: 0, navigation: true)
        seen.removeAll(keepingCapacity: true)
        let tree = try walk(root, depth: 0, navigation: false)
        if initial {
            pending = shape
            return nil
        }
        defer { pending = nil }
        guard pending == shape else { throw Failure.changed }
        // NSValue stores a rectangle as text. A malformed coordinate can decode as a
        // zero-height rectangle. Do not return a tree with no usable frame below the app.
        guard let tree, tree.children.contains(where: { child in
            child.first { !$0.frame.isEmpty } != nil
        }) else { throw Failure.invalid }
        return tree
    }

    // AXPAttributeRole and AXPAttributeSubrole are numbers on the wire. Keep the same spelling
    // as the corresponding macOS accessibility roles, without the AX prefix.
    private static let roles = [
        "Unknown", "Application", "Button", "CheckBox", "GenericElement", "Group", "Heading",
        "Image", "Link", "RadioButton", "ScrollArea", "ScrollBar", "TabGroup", "Slider",
        "StaticText", "TextField", "WebArea", "TextArea", "Splitter", "PopUpButton", "Sheet",
        "Grid", "Incrementor",
    ]
    private static let subroles = ["", "searchField", "tabButton", "switch", "mapArea", "secureTextField", "mapItem"]

    private static func element(_ fields: Attributes, root: Bool, children: [UIElement]) throws -> UIElement {
        func string(_ attribute: NSNumber) -> String? {
            let value = fields[attribute]
            let text = value as? String ?? (value as? NSAttributedString)?.string ?? (value as? NSNumber)?.stringValue
            return text?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false ? text : nil
        }
        func flag(_ attribute: NSNumber) -> Bool? { (fields[attribute] as? NSNumber)?.boolValue }
        let roleIndex = (fields[45] as? NSNumber)?.intValue ?? 0
        let role = roles.indices.contains(roleIndex) ? roles[roleIndex] : "Unknown"
        let subrole = (fields[51] as? NSNumber)?.intValue ?? 0
        var traits = [String]()
        if subrole > 0, subroles.indices.contains(subrole) { traits.append(subroles[subrole]) }
        if flag(30) == true { traits.append("selected") }
        if flag(28) == true { traits.append("focused") }
        let placeholder = string(42)
        let value = string(53)
        var frame = CGRect.zero
        if let raw = fields[21] {
            guard let box = raw as? NSValue, strcmp(box.objCType, NSValue(rect: .zero).objCType) == 0 else {
                throw Failure.invalid
            }
            frame = box.rectValue
            guard [frame.origin.x, frame.origin.y, frame.size.width, frame.size.height].allSatisfy({ abs($0) < 1e8 }),
                  frame.size.width >= 0, frame.size.height >= 0 else { throw Failure.invalid }
            if frame.isEmpty { frame = .zero }
        }
        return UIElement(
            role: root ? "Application" : role, label: string(33) ?? string(3) ?? placeholder,
            value: subrole == 5 || value == placeholder ? nil : value,
            identifier: string(25), hint: string(23), frame: frame, isEnabled: flag(27) ?? true,
            traits: traits, children: children
        )
    }

    /// AX frames are upright points within the application. HID and DeviceSession use the native
    /// portrait panel. A portrait-only app can stay upright when its phone turns. A floating
    /// window reports local positions without its origin on the display, so defer to the driver.
    static func native(
        _ root: UIElement, size: CGSize, orientation: DeviceOrientation, platform: DevicePlatform,
        display: DisplaysResult.Display? = nil
    ) throws -> UIElement {
        let frame = root.frame
        guard !frame.isEmpty, size.width > 0, size.height > 0 else { throw Failure.invalid }
        let wide = frame.width > frame.height
        let turn: DeviceOrientation
        // A display's rot values describe clockwise panel turns. The panel itself can be
        // mounted sideways on an iPad. Prefer the interface's turn under orientation lock,
        // unless its dimensions disagree with the app (a stale display report).
        let panelTurn = PhysicalMapping.orientation(display?.nativeOrientation).flatMap { mount in
            PhysicalMapping.orientation(display?.currentOrientation).map { current in
                DeviceOrientation.portrait.turnedBack(by: mount.turned(by: current))
            }
        }
        if let panelTurn, panelTurn.isLandscape == wide {
            turn = panelTurn
        } else if wide {
            guard orientation.isLandscape else { throw Failure.changed }
            turn = orientation
        } else {
            turn = platform == .iPadOS && orientation == .portraitUpsideDown ? .portraitUpsideDown : .portrait
        }
        let upright = turn.uprightSize(for: size)
        let scaleX = upright.width / frame.width
        let scaleY = upright.height / frame.height
        guard abs(frame.minX) <= 1, abs(frame.minY) <= 1, (0.25...2).contains(scaleX), abs(scaleX - scaleY) < 0.015,
              (platform != .iPadOS || (abs(frame.width - upright.width) < 1 && abs(frame.height - upright.height) < 1))
        else { throw Failure.window }
        let inverse = DeviceOrientation.portrait.turnedBack(by: turn)
        func convert(_ node: UIElement) -> UIElement {
            var result = node
            if !node.frame.isEmpty {
                let rect = node.frame.applying(CGAffineTransform(scaleX: scaleX, y: scaleY))
                result.frame = inverse.uprightRect(for: rect, in: upright)
            }
            result.children = node.children.map(convert)
            return result
        }
        var mapped = convert(root)
        mapped.frame = CGRect(origin: .zero, size: size)
        return mapped
    }
}
