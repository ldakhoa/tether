import CoreGraphics
import Foundation

/// Where to look for apps: a simulator, whose apps listen on this Mac's loopback, or a physical
/// device, whose apps are reached through a port forward (see `LookinPortForwarder`).
public struct LookinDevice: Hashable, Sendable {
    public enum Kind: Hashable, Sendable {
        case simulator
        case physical
    }

    /// The simulator's UDID or the device's identifier.
    public var id: String
    public var kind: Kind

    public init(id: String, kind: Kind) {
        self.id = id
        self.kind = kind
    }

    public static func simulator(_ udid: String) -> Self { Self(id: udid, kind: .simulator) }
}

/// A running app that embeds LookinServer and answered.
public struct LookinApp: Hashable, Sendable, Identifiable {
    /// The device and the local port, e.g. `<udid>:47164`. Changes when the app restarts.
    public var id: String { "\(device.id):\(port)" }
    public var device: LookinDevice
    /// The local TCP port the server is reached on.
    public var port: UInt16
    public var processID: Int32?
    public var bundleIdentifier: String?
    public var name: String?
    /// LookinServer's release, e.g. "1.2.8".
    public var serverVersion: String?
    /// The connection protocol version (7 for LookinServer 1.2.x).
    public var protocolVersion: Int
    /// e.g. "iPhone 17 Pro".
    public var deviceDescription: String?
    /// e.g. "26.3".
    public var osDescription: String?
    /// The screen in points, and its scale.
    public var screenSize: CGSize?
    public var screenScale: Double?
    /// The app said it is not active (backgrounded, or covered by a system sheet).
    public var isInBackground: Bool

    public init(
        device: LookinDevice, port: UInt16, processID: Int32? = nil, bundleIdentifier: String? = nil,
        name: String? = nil, serverVersion: String? = nil, protocolVersion: Int = 7,
        deviceDescription: String? = nil, osDescription: String? = nil, screenSize: CGSize? = nil,
        screenScale: Double? = nil, isInBackground: Bool = false
    ) {
        self.device = device
        self.port = port
        self.processID = processID
        self.bundleIdentifier = bundleIdentifier
        self.name = name
        self.serverVersion = serverVersion
        self.protocolVersion = protocolVersion
        self.deviceDescription = deviceDescription
        self.osDescription = osDescription
        self.screenSize = screenSize
        self.screenScale = screenScale
        self.isInBackground = isInBackground
    }
}

/// An sRGB colour with components from 0 to 1.
public struct LookinColor: Hashable, Sendable {
    public var red: Double
    public var green: Double
    public var blue: Double
    public var alpha: Double

    public init(red: Double, green: Double, blue: Double, alpha: Double = 1) {
        self.red = red
        self.green = green
        self.blue = blue
        self.alpha = alpha
    }

    /// `#RRGGBB`, or `#RRGGBBAA` when not opaque.
    public var hex: String {
        func byte(_ value: Double) -> String {
            String(format: "%02X", Int((min(max(value, 0), 1) * 255).rounded()))
        }
        return "#" + byte(red) + byte(green) + byte(blue) + (alpha < 1 ? byte(alpha) : "")
    }
}

/// An object LookinServer identified: its id in the app and its class.
public struct LookinObjectReference: Hashable, Sendable {
    /// LookinServer's object id. Stable while the object lives; not reused within a run.
    public var oid: UInt64
    public var className: String

    public init(oid: UInt64, className: String) {
        self.oid = oid
        self.className = className
    }
}

/// One view or layer of the hierarchy.
public struct LookinViewNode: Sendable, Identifiable, Equatable {
    /// The view's id, or the layer's for a layer that has no view.
    public var id: UInt64 { viewOID ?? layerOID }
    public var viewOID: UInt64?
    public var layerOID: UInt64
    /// The view's class, or the layer's when there is no view.
    public var className: String
    /// `className` and its superclasses, nearest first.
    public var classChain: [String]
    /// In the parent's coordinate space (the superlayer's), in points.
    public var frame: CGRect
    public var bounds: CGRect
    public var isHidden: Bool
    public var alpha: Double
    /// A window LookinServer reported as the key window.
    public var isKeyWindow: Bool
    /// The view controller whose `view` this is.
    public var viewController: LookinObjectReference?
    /// How other objects hold it, e.g. `ProfileViewController._avatarView`.
    public var ivarNames: [String]
    /// LookinServer's note on its role, e.g. `cell.backgroundView` or `KeyWindow ( Level: 0 )`.
    public var specialTrace: String?
    /// A title the app supplied through LookinServer's custom display hooks.
    public var customTitle: String?
    public var backgroundColor: LookinColor?
    /// Whether LookinServer will render an image of it.
    public var canCaptureImage: Bool
    public var children: [LookinViewNode]

    public init(
        viewOID: UInt64?, layerOID: UInt64, className: String, classChain: [String] = [],
        frame: CGRect, bounds: CGRect? = nil, isHidden: Bool = false, alpha: Double = 1, isKeyWindow: Bool = false,
        viewController: LookinObjectReference? = nil, ivarNames: [String] = [], specialTrace: String? = nil,
        customTitle: String? = nil, backgroundColor: LookinColor? = nil, canCaptureImage: Bool = true,
        children: [LookinViewNode] = []
    ) {
        self.viewOID = viewOID
        self.layerOID = layerOID
        self.className = className
        self.classChain = classChain.isEmpty ? [className] : classChain
        self.frame = frame
        self.bounds = bounds ?? CGRect(origin: .zero, size: frame.size)
        self.isHidden = isHidden
        self.alpha = alpha
        self.isKeyWindow = isKeyWindow
        self.viewController = viewController
        self.ivarNames = ivarNames
        self.specialTrace = specialTrace
        self.customTitle = customTitle
        self.backgroundColor = backgroundColor
        self.canCaptureImage = canCaptureImage
        self.children = children
    }

    /// Whether `className` or one of its superclasses is `name`.
    public func isKind(of name: String) -> Bool { classChain.contains(name) }
}

/// A node placed on the screen: what a 3D view needs to stack layers.
public struct LookinPlacedNode: Sendable, Equatable {
    public var node: LookinViewNode
    /// The parent's id; nil for windows.
    public var parentID: UInt64?
    /// In screen points, top-left origin.
    public var screenFrame: CGRect
    /// 0 for windows.
    public var depth: Int
    /// Draw order: later entries are on top of earlier ones.
    public var order: Int
    /// Hidden itself or inside something hidden, or fully transparent.
    public var isEffectivelyHidden: Bool
}

/// The view tree of one app at one moment.
public struct LookinHierarchy: Sendable, Equatable {
    public var app: LookinApp
    /// The app's windows, back to front.
    public var windows: [LookinViewNode]

    public init(app: LookinApp, windows: [LookinViewNode]) {
        self.app = app
        self.windows = windows
    }

    /// Every node depth-first, parents before children, with screen frames.
    public func flattened() -> [LookinPlacedNode] {
        var result: [LookinPlacedNode] = []
        func visit(_ node: LookinViewNode, parent: LookinViewNode?, origin: CGPoint, depth: Int, hidden: Bool) {
            let frame = CGRect(
                x: origin.x + node.frame.minX, y: origin.y + node.frame.minY,
                width: node.frame.width, height: node.frame.height)
            let effectivelyHidden = hidden || node.isHidden || node.alpha <= 0.01
            result.append(
                LookinPlacedNode(
                    node: node, parentID: parent?.id, screenFrame: frame, depth: depth, order: result.count,
                    isEffectivelyHidden: effectivelyHidden))
            // Children are placed in the node's bounds, so a scrolled bounds origin moves them.
            let childOrigin = CGPoint(x: frame.minX - node.bounds.minX, y: frame.minY - node.bounds.minY)
            for child in node.children {
                visit(child, parent: node, origin: childOrigin, depth: depth + 1, hidden: effectivelyHidden)
            }
        }
        for window in windows { visit(window, parent: nil, origin: .zero, depth: 0, hidden: false) }
        return result
    }

    /// The node whose view or layer id is `id`.
    public func node(id: UInt64) -> LookinViewNode? {
        func search(_ nodes: [LookinViewNode]) -> LookinViewNode? {
            for node in nodes {
                if node.viewOID == id || node.layerOID == id { return node }
                if let found = search(node.children) { return found }
            }
            return nil
        }
        return search(windows)
    }
}

/// `LookinAttrType`: how LookinServer typed an attribute, which decides how a new value is sent.
public struct LookinAttributeType: RawRepresentable, Hashable, Sendable {
    public var rawValue: Int
    public init(rawValue: Int) { self.rawValue = rawValue }

    public static let none = Self(rawValue: 0)
    public static let char = Self(rawValue: 2)
    public static let int = Self(rawValue: 3)
    public static let short = Self(rawValue: 4)
    public static let long = Self(rawValue: 5)
    public static let longLong = Self(rawValue: 6)
    public static let unsignedChar = Self(rawValue: 7)
    public static let unsignedInt = Self(rawValue: 8)
    public static let unsignedShort = Self(rawValue: 9)
    public static let unsignedLong = Self(rawValue: 10)
    public static let unsignedLongLong = Self(rawValue: 11)
    public static let float = Self(rawValue: 12)
    public static let double = Self(rawValue: 13)
    public static let bool = Self(rawValue: 14)
    public static let selector = Self(rawValue: 15)
    public static let objcClass = Self(rawValue: 16)
    public static let point = Self(rawValue: 17)
    public static let vector = Self(rawValue: 18)
    public static let size = Self(rawValue: 19)
    public static let rect = Self(rawValue: 20)
    public static let affineTransform = Self(rawValue: 21)
    public static let edgeInsets = Self(rawValue: 22)
    public static let offset = Self(rawValue: 23)
    public static let string = Self(rawValue: 24)
    public static let enumInt = Self(rawValue: 25)
    public static let enumLong = Self(rawValue: 26)
    public static let color = Self(rawValue: 27)
    public static let customObject = Self(rawValue: 28)
    public static let enumString = Self(rawValue: 29)
    public static let shadow = Self(rawValue: 30)
    public static let json = Self(rawValue: 31)

    /// Integer types, including enums.
    public var isInteger: Bool { (2...11).contains(rawValue) || self == .enumInt || self == .enumLong }
    public var isFloatingPoint: Bool { self == .float || self == .double }
}

/// An attribute value as LookinServer sent it.
public indirect enum LookinValue: Sendable, Equatable {
    case none
    case bool(Bool)
    case integer(Int64)
    case number(Double)
    case string(String)
    case color(LookinColor)
    case rect(CGRect)
    case point(CGPoint)
    case size(CGSize)
    /// top, left, bottom, right.
    case insets(top: Double, left: Double, bottom: Double, right: Double)
    case list([LookinValue])
    case map([String: LookinValue])
    case data(Data)
    /// Anything else, as text.
    case other(String)

    /// One line for people and agents.
    public var summary: String {
        func number(_ value: Double) -> String {
            value.rounded() == value && abs(value) < 1e15 ? String(Int64(value)) : String(format: "%g", value)
        }
        switch self {
        case .none: return "nil"
        case .bool(let value): return value ? "true" : "false"
        case .integer(let value): return String(value)
        case .number(let value): return number(value)
        case .string(let value): return "\"\(value)\""
        case .color(let value): return value.hex
        case .rect(let value):
            return "(\(number(value.minX)), \(number(value.minY)), \(number(value.width)), \(number(value.height)))"
        case .point(let value): return "(\(number(value.x)), \(number(value.y)))"
        case .size(let value): return "\(number(value.width))×\(number(value.height))"
        case .insets(let top, let left, let bottom, let right):
            return "(top \(number(top)), left \(number(left)), bottom \(number(bottom)), right \(number(right)))"
        case .list(let values): return "[" + values.map(\.summary).joined(separator: ", ") + "]"
        case .map(let entries):
            return "{" + entries.sorted { $0.key < $1.key }.map { "\($0.key): \($0.value.summary)" }
                .joined(separator: ", ") + "}"
        case .data(let value): return "\(value.count) bytes"
        case .other(let text): return text
        }
    }
}

public struct LookinAttribute: Sendable, Equatable {
    /// LookinServer's identifier, e.g. `vl_v_h` for hidden.
    public var identifier: String
    /// A title, when the server sent one (custom attributes do; built-in ones are named by id).
    public var title: String?
    public var type: LookinAttributeType
    public var value: LookinValue
    /// Extra data for some types, e.g. the enum's name.
    public var extraValue: LookinValue?

    public init(
        identifier: String, title: String? = nil, type: LookinAttributeType, value: LookinValue,
        extraValue: LookinValue? = nil
    ) {
        self.identifier = identifier
        self.title = title
        self.type = type
        self.value = value
        self.extraValue = extraValue
    }
}

public struct LookinAttributeSection: Sendable, Equatable {
    public var identifier: String
    public var attributes: [LookinAttribute]

    public init(identifier: String, attributes: [LookinAttribute]) {
        self.identifier = identifier
        self.attributes = attributes
    }
}

public struct LookinAttributeGroup: Sendable, Equatable {
    /// e.g. `l` (layout), `vl` (view and layer), `la` (UILabel).
    public var identifier: String
    /// Set for groups the app defined.
    public var title: String?
    public var sections: [LookinAttributeSection]

    public init(identifier: String, title: String? = nil, sections: [LookinAttributeSection]) {
        self.identifier = identifier
        self.title = title
        self.sections = sections
    }

    /// Every attribute of every group, in order.
    public static func attributes(in groups: [LookinAttributeGroup]) -> [LookinAttribute] {
        groups.flatMap { $0.sections.flatMap(\.attributes) }
    }
}

/// A PNG image LookinServer rendered.
public struct LookinImage: Sendable, Equatable {
    public var png: Data
    /// In pixels.
    public var pixelWidth: Int
    public var pixelHeight: Int

    public init(png: Data, pixelWidth: Int, pixelHeight: Int) {
        self.png = png
        self.pixelWidth = pixelWidth
        self.pixelHeight = pixelHeight
    }
}

public enum LookinImageScope: Hashable, Sendable {
    /// The layer alone, without its sublayers: what a 3D view stacks.
    case layerOnly
    /// The layer with everything inside it.
    case withSublayers
}

/// A getter LookinServer may call on a view: the client only ever asks for these.
public enum LookinReadableProperty: String, CaseIterable, Hashable, Sendable {
    case text
    case currentTitle
    case placeholder
    case accessibilityIdentifier
    case accessibilityLabel
    case isSecureTextEntry
}

/// Calls `setter` with `value` on the object `targetOID` (a view or a layer).
public struct LookinModification: Sendable, Equatable {
    public var targetOID: UInt64
    /// An Objective-C setter taking one argument, e.g. `setHidden:`.
    public var setter: String
    /// How to send `value`; use the type the attribute reported.
    public var type: LookinAttributeType
    public var value: LookinValue

    public init(targetOID: UInt64, setter: String, type: LookinAttributeType, value: LookinValue) {
        self.targetOID = targetOID
        self.setter = setter
        self.type = type
        self.value = value
    }
}

/// The layer after a modification.
public struct LookinModificationResult: Sendable, Equatable {
    public var attributes: [LookinAttributeGroup]
    public var frame: CGRect?
    public var isHidden: Bool?
    public var alpha: Double?

    public init(attributes: [LookinAttributeGroup], frame: CGRect? = nil, isHidden: Bool? = nil, alpha: Double? = nil) {
        self.attributes = attributes
        self.frame = frame
        self.isHidden = isHidden
        self.alpha = alpha
    }
}

/// Why a LookinServer call failed. Every case reads as a sentence that says what to do.
public enum LookinError: Error, Equatable, Sendable, LocalizedError {
    /// Nothing on the device listens for Lookin.
    case noServer(device: String)
    /// No app with this bundle id exposes LookinServer.
    case appNotFound(String)
    /// The app is not active; LookinServer answers only in the foreground.
    case appInBackground(String)
    /// The server speaks a protocol version this client does not.
    case versionMismatch(server: Int, supported: ClosedRange<Int>)
    case timedOut(String)
    /// The view or layer is gone, or the id was never valid.
    case objectNotFound(UInt64)
    /// The connection closed during the call.
    case disconnected
    /// Physical devices need a port forward the host has not provided.
    case unsupportedDevice(String)
    /// The value cannot be sent as the attribute's type.
    case unsupportedValue(String)
    /// The server answered with an error.
    case server(code: Int, message: String)
    case malformedResponse(String)

    public var errorDescription: String? {
        switch self {
        case .noServer(let device):
            "No app on \(device) is listening for Lookin. The app must link LookinServer in a Debug build, be running in the foreground, and not be connected to the Lookin app (LookinServer serves one client at a time)."
        case .appNotFound(let bundleID):
            "\(bundleID) is not exposing LookinServer on this device. Check that it is running in the foreground and links LookinServer in its Debug build."
        case .appInBackground(let name):
            "\(name) is in the background, and LookinServer answers only while the app is active. Bring it to the foreground and try again."
        case .versionMismatch(let server, let supported):
            server > supported.upperBound
                ? "The app's LookinServer speaks protocol version \(server), newer than Tether supports (\(supported.lowerBound)–\(supported.upperBound)). Use LookinServer 1.2.x in the app or update Tether."
                : "The app's LookinServer speaks protocol version \(server), older than Tether supports (\(supported.lowerBound)–\(supported.upperBound)). Update LookinServer in the app to 1.2.8 or later."
        case .timedOut(let operation):
            "LookinServer did not answer \(operation) in time. The app may be paused in the debugger, busy on its main thread, or in the background."
        case .objectNotFound(let oid):
            "There is no view or layer with id \(oid) any more. Read the hierarchy again for current ids."
        case .disconnected:
            "The connection to LookinServer closed. The app may have quit or moved to the background."
        case .unsupportedDevice(let reason):
            reason
        case .unsupportedValue(let reason):
            reason
        case .server(_, let message):
            "LookinServer reported: \(message)"
        case .malformedResponse(let detail):
            "LookinServer sent something Tether could not read (\(detail))."
        }
    }
}
