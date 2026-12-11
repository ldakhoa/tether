import CoreGraphics
import Foundation

/// A simulator whose apps may carry the view probe.
public struct ViewProbeDevice: Hashable, Sendable {
    /// The simulator's UDID.
    public var id: String

    public init(id: String) {
        self.id = id
    }

    public static func simulator(_ udid: String) -> Self { Self(id: udid) }
}

/// A running app that Tether launched with the view probe.
public struct ViewProbeApp: Hashable, Sendable, Identifiable {
    /// What the app was doing when it was last asked.
    public enum State: String, Hashable, Sendable {
        /// In the foreground and taking events.
        case active
        /// In the foreground but not taking events (a system sheet covers it, or it is launching).
        case inactive
        /// In the background but still running; the probe answers until iOS suspends it.
        case background
        /// The probe answered, but the main thread did not within a second.
        case busy
        /// The process is alive but nothing answered: iOS has suspended it in the background, or
        /// it is stopped in a debugger.
        case notResponding
        case unknown
    }

    /// The device and the process, e.g. `<udid>:4242`. Changes when the app restarts.
    public var id: String { "\(device.id):\(processID)" }
    public var device: ViewProbeDevice
    public var processID: Int32
    public var bundleIdentifier: String
    public var name: String?
    /// `CFBundleShortVersionString`.
    public var version: String?
    /// The probe's socket on this Mac.
    public var socketPath: String
    /// The protocol versions the probe speaks.
    public var probeProtocols: ClosedRange<Int>
    /// e.g. "Version 26.3 (Build 23D8133)".
    public var osVersion: String?
    /// e.g. "iPhone18,1".
    public var deviceModel: String?
    /// The screen in points, and its scale.
    public var screenSize: CGSize?
    public var screenScale: Double?
    public var state: State
    /// When the probe started in the app.
    public var startedAt: Date?

    public init(
        device: ViewProbeDevice, processID: Int32, bundleIdentifier: String, name: String? = nil, version: String? = nil,
        socketPath: String, probeProtocols: ClosedRange<Int> = 1...1, osVersion: String? = nil, deviceModel: String? = nil,
        screenSize: CGSize? = nil, screenScale: Double? = nil, state: State = .active, startedAt: Date? = nil
    ) {
        self.device = device
        self.processID = processID
        self.bundleIdentifier = bundleIdentifier
        self.name = name
        self.version = version
        self.socketPath = socketPath
        self.probeProtocols = probeProtocols
        self.osVersion = osVersion
        self.deviceModel = deviceModel
        self.screenSize = screenSize
        self.screenScale = screenScale
        self.state = state
        self.startedAt = startedAt
    }

    /// The app's name for messages: its display name, else its bundle id.
    public var displayName: String { name ?? bundleIdentifier }
}

/// An sRGB colour with components from 0 to 1.
public struct ViewProbeColor: Hashable, Sendable {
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

/// An object in the app, by the probe's id and its class.
public struct ViewProbeObjectReference: Hashable, Sendable {
    /// Stable while the object lives; never reused within a run of the app.
    public var id: UInt64
    /// The Objective-C runtime name.
    public var className: String
    /// A readable form of a Swift class's runtime name, when it differs.
    public var displayName: String?

    public init(id: UInt64, className: String, displayName: String? = nil) {
        self.id = id
        self.className = className
        self.displayName = displayName
    }

    /// The display name, else the class name.
    public var name: String { displayName ?? className }
}

/// A layer's transform, as Core Animation's 4×4 matrix.
public struct ViewProbeTransform: Hashable, Sendable {
    /// m11, m12, … m44, row by row.
    public var matrix: [Double]

    public init(matrix: [Double]) {
        self.matrix = matrix.count == 16 ? matrix : Self.identity.matrix
    }

    public static let identity = ViewProbeTransform(matrix: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1])

    /// The 2D transform, when the matrix is one (no z or perspective terms).
    public var affine: CGAffineTransform? {
        let m = matrix
        let isAffine = m[2] == 0 && m[3] == 0 && m[6] == 0 && m[7] == 0 && m[8] == 0 && m[9] == 0 && m[10] == 1
            && m[11] == 0 && m[14] == 0 && m[15] == 1
        return isAffine ? CGAffineTransform(a: m[0], b: m[1], c: m[4], d: m[5], tx: m[12], ty: m[13]) : nil
    }
}

/// One view, or one layer that has no view, of the hierarchy.
public struct ViewProbeNode: Sendable, Identifiable, Equatable {
    public enum Kind: String, Hashable, Sendable {
        case view
        /// A layer with no view of its own, e.g. a sublayer an app added or one SwiftUI draws into.
        case layer
    }

    /// What a class is to SwiftUI.
    public enum SwiftUIRole: String, Hashable, Sendable {
        /// Where a SwiftUI view tree is hosted in UIKit (`_UIHostingView`).
        case hostingView
        /// SwiftUI's wrapper around a UIKit view it shows (`UIViewRepresentable`).
        case platformView
        /// A view or layer SwiftUI made to draw its content.
        case content
    }

    public struct WindowInfo: Hashable, Sendable {
        public var isKey: Bool
        public var level: Double
        /// e.g. "foregroundActive".
        public var sceneState: String?
        public var sceneTitle: String?

        public init(isKey: Bool, level: Double, sceneState: String? = nil, sceneTitle: String? = nil) {
            self.isKey = isKey
            self.level = level
            self.sceneState = sceneState
            self.sceneTitle = sceneTitle
        }
    }

    /// An element SwiftUI reports to accessibility inside a hosting view: SwiftUI draws text and
    /// shapes into layers, so this is where a SwiftUI screen's labels can be read.
    public struct AccessibilityElement: Hashable, Sendable {
        public var id: UInt64
        public var className: String
        public var label: String?
        public var identifier: String?
        /// `UIAccessibilityTraits` bits.
        public var traits: UInt64
        /// In screen points, as UIAccessibility reports it.
        public var screenFrame: CGRect

        public init(
            id: UInt64, className: String, label: String? = nil, identifier: String? = nil, traits: UInt64 = 0,
            screenFrame: CGRect
        ) {
            self.id = id
            self.className = className
            self.label = label
            self.identifier = identifier
            self.traits = traits
            self.screenFrame = screenFrame
        }
    }

    /// The view's id, or the layer's for a layer that has no view.
    public var id: UInt64
    /// The id of the node's layer (the view's layer for a view): what `layerImage` takes.
    public var layerID: UInt64
    public var kind: Kind
    /// The runtime class name, possibly mangled Swift (`_TtC7SwiftUI…`).
    public var className: String
    /// `className` and its superclasses, nearest first.
    public var classChain: [String]
    /// A readable name for a Swift class, without its module, e.g. `_UIHostingView<ContentView>`.
    public var displayName: String?
    /// In the parent's coordinate space (the superlayer's), in points. For a window, on the screen.
    public var frame: CGRect
    /// A scroll view's bounds origin is its content offset.
    public var bounds: CGRect
    /// Nil when it is the identity.
    public var transform: ViewProbeTransform?
    public var isHidden: Bool
    public var alpha: Double
    public var clipsToBounds: Bool
    public var backgroundColor: ViewProbeColor?
    /// The view controller whose `view` this is.
    public var viewController: ViewProbeObjectReference?
    /// What a person would recognise it by: a label's text, a button's title, a text field's
    /// text. Never the text of a secure text field or of anything inside one.
    public var text: String?
    /// A text field's placeholder.
    public var placeholder: String?
    public var accessibilityIdentifier: String?
    public var accessibilityLabel: String?
    public var swiftUIRole: SwiftUIRole?
    /// A text input set to secure entry (a password field).
    public var isSecureTextEntry: Bool
    /// Set for windows.
    public var window: WindowInfo?
    /// Set for SwiftUI hosting views.
    public var accessibilityElements: [AccessibilityElement]
    /// Back to front.
    public var children: [ViewProbeNode]

    public init(
        id: UInt64, layerID: UInt64? = nil, kind: Kind = .view, className: String, classChain: [String] = [],
        displayName: String? = nil, frame: CGRect, bounds: CGRect? = nil, transform: ViewProbeTransform? = nil,
        isHidden: Bool = false, alpha: Double = 1, clipsToBounds: Bool = false, backgroundColor: ViewProbeColor? = nil,
        viewController: ViewProbeObjectReference? = nil, text: String? = nil, placeholder: String? = nil,
        accessibilityIdentifier: String? = nil, accessibilityLabel: String? = nil, swiftUIRole: SwiftUIRole? = nil,
        isSecureTextEntry: Bool = false, window: WindowInfo? = nil, accessibilityElements: [AccessibilityElement] = [],
        children: [ViewProbeNode] = []
    ) {
        self.id = id
        self.layerID = layerID ?? id
        self.kind = kind
        self.className = className
        self.classChain = classChain.isEmpty ? [className] : classChain
        self.displayName = displayName
        self.frame = frame
        self.bounds = bounds ?? CGRect(origin: .zero, size: frame.size)
        self.transform = transform
        self.isHidden = isHidden
        self.alpha = alpha
        self.clipsToBounds = clipsToBounds
        self.backgroundColor = backgroundColor
        self.viewController = viewController
        self.text = text
        self.placeholder = placeholder
        self.accessibilityIdentifier = accessibilityIdentifier
        self.accessibilityLabel = accessibilityLabel
        self.swiftUIRole = swiftUIRole
        self.isSecureTextEntry = isSecureTextEntry
        self.window = window
        self.accessibilityElements = accessibilityElements
        self.children = children
    }

    /// The readable name when there is one, else the class name.
    public var name: String { displayName ?? className }

    /// Whether `className` or one of its superclasses is `name`.
    public func isKind(of name: String) -> Bool { classChain.contains(name) }
}

/// A node placed on the screen: what a 3D view needs to stack layers.
public struct ViewProbePlacedNode: Sendable, Equatable {
    public var node: ViewProbeNode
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
public struct ViewProbeHierarchy: Sendable, Equatable {
    public var app: ViewProbeApp
    /// The app's windows, back to front.
    public var windows: [ViewProbeNode]
    /// How many nodes the probe read.
    public var nodeCount: Int
    /// The probe stopped at its node or depth limit; the tree is incomplete.
    public var isTruncated: Bool

    public init(app: ViewProbeApp, windows: [ViewProbeNode], nodeCount: Int? = nil, isTruncated: Bool = false) {
        self.app = app
        self.windows = windows
        self.isTruncated = isTruncated
        if let nodeCount {
            self.nodeCount = nodeCount
        } else {
            func count(_ nodes: [ViewProbeNode]) -> Int { nodes.reduce(nodes.count) { $0 + count($1.children) } }
            self.nodeCount = count(windows)
        }
    }

    /// Every node depth-first, parents before children, with screen frames.
    public func flattened() -> [ViewProbePlacedNode] {
        var result: [ViewProbePlacedNode] = []
        func visit(_ node: ViewProbeNode, parentID: UInt64?, origin: CGPoint, depth: Int, hidden: Bool) {
            let frame = CGRect(
                x: origin.x + node.frame.minX, y: origin.y + node.frame.minY, width: node.frame.width,
                height: node.frame.height)
            let effectivelyHidden = hidden || node.isHidden || node.alpha <= 0.01
            result.append(
                ViewProbePlacedNode(
                    node: node, parentID: parentID, screenFrame: frame, depth: depth, order: result.count,
                    isEffectivelyHidden: effectivelyHidden))
            // Children are placed in the node's bounds, so a scrolled bounds origin moves them.
            let childOrigin = CGPoint(x: frame.minX - node.bounds.minX, y: frame.minY - node.bounds.minY)
            for child in node.children {
                visit(child, parentID: node.id, origin: childOrigin, depth: depth + 1, hidden: effectivelyHidden)
            }
        }
        for window in windows { visit(window, parentID: nil, origin: .zero, depth: 0, hidden: false) }
        return result
    }

    /// The node whose id or layer id is `id`.
    public func node(id: UInt64) -> ViewProbeNode? {
        func search(_ nodes: [ViewProbeNode]) -> ViewProbeNode? {
            for node in nodes {
                if node.id == id || node.layerID == id { return node }
                if let found = search(node.children) { return found }
            }
            return nil
        }
        return search(windows)
    }

    /// The first node, depth-first, whose accessibility identifier is `identifier`.
    public func node(accessibilityIdentifier identifier: String) -> ViewProbeNode? {
        flattened().first { $0.node.accessibilityIdentifier == identifier }?.node
    }
}

/// A PNG image the probe rendered.
public struct ViewProbeImage: Sendable, Equatable {
    public var png: Data
    /// In pixels.
    public var pixelWidth: Int
    public var pixelHeight: Int
    /// Pixels per point.
    public var scale: Double
    /// For a layer image asked for with its sublayers: whether the probe drew them. False when it
    /// drew the layer alone, as a probe from before the `sublayers` flag does.
    public var includesSublayers: Bool

    public init(png: Data, pixelWidth: Int, pixelHeight: Int, scale: Double = 1, includesSublayers: Bool = false) {
        self.png = png
        self.pixelWidth = pixelWidth
        self.pixelHeight = pixelHeight
        self.scale = scale
        self.includesSublayers = includesSublayers
    }
}
