public import CoreGraphics
public import Foundation

/// What a node is, for its icon in the outline and the inspector.
public enum ViewNodeKind: String, Sendable, Hashable, CaseIterable {
    case window
    case view
    case controllerView
    case label
    case button
    case image
    case textField
    case textView
    case scrollView
    case collection
    case stack
    case control
    case toggle
    case navigationBar
    case tabBar
    case visualEffect
    case layer
    /// Where SwiftUI hosts or draws its content.
    case swiftUI

    /// An SF Symbol for the kind.
    public var systemImage: String {
        switch self {
        case .window: "macwindow"
        case .view: "square.dashed"
        case .controllerView: "rectangle.portrait"
        case .label: "textformat"
        case .button: "button.horizontal"
        case .image: "photo"
        case .textField: "character.cursor.ibeam"
        case .textView: "text.alignleft"
        case .scrollView: "scroll"
        case .collection: "list.bullet.rectangle"
        case .stack: "square.stack"
        case .control: "slider.horizontal.3"
        case .toggle: "switch.2"
        case .navigationBar: "menubar.rectangle"
        case .tabBar: "dock.rectangle"
        case .visualEffect: "square.on.square.dashed"
        case .layer: "square.3.layers.3d"
        case .swiftUI: "swift"
        }
    }

    /// The kind of a UIKit class, from its class and superclasses (nearest first).
    public static func uiKit(classChain: [String]) -> ViewNodeKind {
        let ordered: [(String, ViewNodeKind)] = [
            ("UIWindow", .window), ("UILabel", .label), ("UIButton", .button), ("UIImageView", .image),
            ("UITextField", .textField), ("UITextView", .textView), ("UISwitch", .toggle),
            ("UINavigationBar", .navigationBar), ("UITabBar", .tabBar), ("UIToolbar", .tabBar),
            ("UICollectionView", .collection), ("UITableView", .collection), ("UIScrollView", .scrollView),
            ("UIStackView", .stack), ("UIVisualEffectView", .visualEffect), ("UIControl", .control),
        ]
        for name in classChain {
            if let kind = ordered.first(where: { $0.0 == name })?.1 { return kind }
        }
        if classChain.contains("UIView") { return .view }
        if let first = classChain.first, first.hasSuffix("Layer") { return .layer }
        return .view
    }
}

/// One view (or layer) of a snapshot.
public struct ViewSnapshotNode: Identifiable, Sendable {
    /// Stable within a snapshot and across reloads of the same running app.
    public var id: String
    /// The parent's id; nil for a root (a window).
    public var parentID: String?
    /// e.g. `UILabel`, or the app's own subclass.
    public var className: String
    /// A second line: a label's text, the view controller that owns the view, a role.
    public var subtitle: String?
    public var kind: ViewNodeKind
    /// How the source names the object in the app, e.g. an object id or an address.
    public var address: String?
    /// In screen points, top-left origin.
    public var screenFrame: CGRect
    /// In the parent's coordinate space, in points.
    public var frame: CGRect
    /// The part of `screenFrame` the app can show: inside the screen and inside every ancestor
    /// that clips its content to its bounds. Empty when the node lies wholly outside them.
    public var visibleFrame: CGRect
    /// Lies wholly outside the screen or an ancestor that clips: the app shows none of it, e.g.
    /// a scroll view's content scrolled away. A node of zero size is never clipped.
    public var isClipped: Bool
    /// Clips its children to its bounds (`clipsToBounds`, `masksToBounds`).
    public var clipsToBounds: Bool
    /// Whether the node is likely to draw something itself (a background, text, an image, a
    /// special layer), rather than only holding other nodes; see `ViewLevels`. True when the
    /// source cannot tell.
    public var drawsContent: Bool
    /// Hidden itself.
    public var isHidden: Bool
    /// Hidden itself, inside something hidden, or fully transparent: not drawn by the app.
    public var isEffectivelyHidden: Bool
    public var alpha: Double
    /// Back to front: later nodes are drawn over earlier ones. Parents come before children.
    public var drawOrder: Int
    /// 0 for roots.
    public var depth: Int
    /// The node's plane in the exploded stack (see `ViewLevels`).
    public var level: Int
    /// The node's own pixels, without its children; nil until loaded, or when there is none.
    public var image: CGImage?
    /// The children, back to front, when building a snapshot; empty once placed (see `childIDs`).
    public var children: [ViewSnapshotNode]
    /// The children's ids, back to front, once placed.
    public var childIDs: [String]

    public init(
        id: String, className: String, subtitle: String? = nil, kind: ViewNodeKind = .view, address: String? = nil,
        frame: CGRect, boundsOrigin: CGPoint = .zero, isHidden: Bool = false, alpha: Double = 1,
        clipsToBounds: Bool = false, drawsContent: Bool = true, image: CGImage? = nil, children: [ViewSnapshotNode] = []
    ) {
        self.id = id
        self.className = className
        self.subtitle = subtitle
        self.kind = kind
        self.address = address
        self.frame = frame
        self.boundsOrigin = boundsOrigin
        self.isHidden = isHidden
        self.alpha = alpha
        self.clipsToBounds = clipsToBounds
        self.drawsContent = drawsContent
        self.image = image
        self.children = children
        childIDs = []
        parentID = nil
        screenFrame = frame
        visibleFrame = frame
        isClipped = false
        isEffectivelyHidden = isHidden
        drawOrder = 0
        depth = 0
        level = 0
    }

    /// Where the node's own coordinate space starts (a scroll view's content offset): children
    /// are placed relative to it.
    public var boundsOrigin: CGPoint

    /// Whether a node is likely to draw something itself, from what a hierarchy tells without
    /// images: a visible background or text does; so does any kind other than the plain
    /// containers (views, controllers' views, windows, stacks, scroll and collection views), and
    /// any layer other than a plain `CALayer` or UIKit's wrapper layers. A container that draws
    /// (`draw(_:)`, layer contents) without a background is taken for one that does not; that only
    /// puts it on the same level as what is under it, still drawn in order.
    public static func likelyDrawsContent(
        kind: ViewNodeKind, className: String, backgroundAlpha: Double?, hasText: Bool
    ) -> Bool {
        if let backgroundAlpha, backgroundAlpha > 0.01 { return true }
        if hasText { return true }
        switch kind {
        case .view, .controllerView, .window, .stack, .scrollView, .collection:
            return false
        case .layer:
            return !["CALayer", "CATransformLayer", "_UIMultiLayer"].contains(className)
        default:
            return true
        }
    }
}

/// What a snapshot's nodes are.
public enum ViewSnapshotContent: String, Sendable, Hashable {
    /// The app's views and layers, read from inside the app (Tether's view probe, or
    /// LookinServer when the app includes it).
    case views
    /// The screen's accessibility elements, read from outside the app: what VoiceOver sees,
    /// with the screenshot cut to each element's frame.
    case accessibilityElements

    /// How the window's subtitle names it.
    public var title: String {
        switch self {
        case .views: "Views"
        case .accessibilityElements: "Accessibility Elements"
        }
    }
}

/// A sentence the window shows above the canvas about what the snapshot is, e.g. that it shows
/// accessibility elements because the app's views could not be read.
public struct ViewSnapshotNote: Sendable, Equatable {
    public var text: String
    /// More about it, for the note's help tag: why, and what to do.
    public var detail: String?
    /// What the person can do about it, as a button beside the note.
    public var action: ViewSnapshotAction?

    public init(text: String, detail: String? = nil, action: ViewSnapshotAction? = nil) {
        self.text = text
        self.detail = detail
        self.action = action
    }
}

/// Something a source can do for the person, offered with a note: for example relaunching the
/// app in front so that its views can be read. Performed by `ViewSnapshotSource.perform`.
public struct ViewSnapshotAction: Sendable, Equatable, Hashable {
    /// What it does, for the source, e.g. "relaunch".
    public var kind: String
    /// The button's title, e.g. "Relaunch to Inspect".
    public var title: String
    /// What it acts on, e.g. a bundle identifier.
    public var subject: String
    /// The subject's name for progress and messages, e.g. the app's name.
    public var subjectName: String

    public init(kind: String, title: String, subject: String, subjectName: String) {
        self.kind = kind
        self.title = title
        self.subject = subject
        self.subjectName = subjectName
    }
}

/// A view hierarchy at one moment, ready to stack: every node placed on the screen, in draw
/// order, with its level.
public struct ViewSnapshot: Sendable {
    public var appName: String
    /// Views, or accessibility elements standing in for them.
    public var content: ViewSnapshotContent = .views
    /// Shown above the canvas while this snapshot is on screen, unless dismissed.
    public var note: ViewSnapshotNote?
    /// e.g. "iPhone 17 Pro".
    public var deviceDescription: String?
    /// The screen in points.
    public var screenSize: CGSize
    /// Pixels per point.
    public var scale: Double
    public var captureDate: Date
    /// Every node in draw order (parents before children), placed: `children` is empty and
    /// `childIDs` names them.
    public private(set) var nodes: [ViewSnapshotNode]
    /// The roots' ids, back to front.
    public private(set) var rootIDs: [String]
    private var indexByID: [String: Int]

    /// Places `roots` (whose nodes need only their frames in their parents): screen frames,
    /// draw order, depth, effective visibility and levels are worked out here.
    public init(
        appName: String, deviceDescription: String? = nil, screenSize: CGSize, scale: Double, captureDate: Date,
        roots: [ViewSnapshotNode]
    ) {
        self.appName = appName
        self.deviceDescription = deviceDescription
        self.screenSize = screenSize
        self.scale = scale
        self.captureDate = captureDate
        var flat: [ViewSnapshotNode] = []
        var index: [String: Int] = [:]
        /// `clip`: the screen, narrowed by every ancestor that clips its content.
        func place(
            _ node: ViewSnapshotNode, parentID: String?, origin: CGPoint, depth: Int, hidden: Bool, clip: CGRect
        ) -> String {
            var placed = node
            // Ids must be unique; a repeated one gets a suffix so the outline stays consistent.
            var id = node.id
            var suffix = 2
            while index[id] != nil {
                id = "\(node.id)#\(suffix)"
                suffix += 1
            }
            placed.id = id
            placed.parentID = parentID
            placed.screenFrame = CGRect(
                x: origin.x + node.frame.minX, y: origin.y + node.frame.minY, width: node.frame.width,
                height: node.frame.height)
            placed.isEffectivelyHidden = hidden || node.isHidden || node.alpha <= 0.01
            let visible = placed.screenFrame.intersection(clip)
            let hasSize = placed.screenFrame.width > 0 && placed.screenFrame.height > 0
            placed.isClipped = hasSize && (visible.isNull || visible.width <= 0 || visible.height <= 0)
            placed.visibleFrame = hasSize ? (placed.isClipped ? .zero : visible) : placed.screenFrame
            placed.depth = depth
            placed.drawOrder = flat.count
            placed.children = []
            placed.childIDs = []
            flat.append(placed)
            let offset = flat.count - 1
            index[id] = offset
            let childOrigin = CGPoint(
                x: placed.screenFrame.minX - node.boundsOrigin.x, y: placed.screenFrame.minY - node.boundsOrigin.y)
            let childClip = node.clipsToBounds ? clip.intersection(placed.screenFrame) : clip
            let childIDs = node.children.map {
                place(
                    $0, parentID: id, origin: childOrigin, depth: depth + 1, hidden: placed.isEffectivelyHidden,
                    clip: childClip)
            }
            flat[offset].childIDs = childIDs
            return id
        }
        // Nothing outside the screen is shown, whatever the windows' own frames.
        let screen = CGRect(origin: .zero, size: screenSize)
        rootIDs = roots.map { place($0, parentID: nil, origin: .zero, depth: 0, hidden: false, clip: screen) }
        let levels = ViewLevels.assign(
            flat.map { node in
                ViewLevels.Item(
                    parent: node.parentID.flatMap { index[$0] }, frame: node.visibleFrame,
                    isVisible: !node.isEffectivelyHidden && !node.isClipped, drawsContent: node.drawsContent)
            })
        for offset in flat.indices { flat[offset].level = levels[offset] }
        nodes = flat
        indexByID = index
    }

    /// The node's children, back to front.
    public func children(of id: String) -> [ViewSnapshotNode] {
        node(id: id)?.childIDs.compactMap { node(id: $0) } ?? []
    }

    public var roots: [ViewSnapshotNode] { rootIDs.compactMap { node(id: $0) } }

    public func node(id: String) -> ViewSnapshotNode? {
        indexByID[id].map { nodes[$0] }
    }

    public func contains(_ id: String) -> Bool { indexByID[id] != nil }

    /// The node's parent, its parent's parent and so on, nearest first.
    public func ancestors(of id: String) -> [ViewSnapshotNode] {
        var result: [ViewSnapshotNode] = []
        var current = node(id: id)?.parentID
        while let parentID = current, let parent = node(id: parentID) {
            result.append(parent)
            current = parent.parentID
        }
        return result
    }

    /// The node and everything inside it, in draw order.
    public func subtree(of id: String) -> [ViewSnapshotNode] {
        guard let start = indexByID[id] else { return [] }
        let depth = nodes[start].depth
        let descendants = nodes[(start + 1)...].prefix { $0.depth > depth }
        return Array(nodes[start..<(start + 1 + descendants.count)])
    }

    /// The highest level of any node.
    public var maxLevel: Int { nodes.map(\.level).max() ?? 0 }

    /// Sets images that arrived after the snapshot. Unknown ids are ignored.
    public mutating func setImages(_ images: [String: CGImage]) {
        for (id, image) in images {
            guard let offset = indexByID[id] else { continue }
            nodes[offset].image = image
        }
    }
}

/// An app (or another thing) a source can take snapshots of.
public struct ViewSnapshotTarget: Identifiable, Hashable, Sendable {
    /// Changes when the app restarts.
    public var id: String
    /// Stays the same across restarts, e.g. the bundle identifier; used to choose the same app
    /// again on reload.
    public var stableKey: String
    public var name: String
    /// e.g. the bundle identifier, for the picker.
    public var detail: String?
    public var isInBackground: Bool
    /// Each enclosing source chain records which child listed this target.
    var sourceIndexes: [Int] = []

    public init(id: String, stableKey: String, name: String, detail: String? = nil, isInBackground: Bool = false) {
        self.id = id
        self.stableKey = stableKey
        self.name = name
        self.detail = detail
        self.isInBackground = isInBackground
    }
}

/// One titled group of a node's properties in the inspector.
public struct ViewDetailSection: Identifiable, Sendable, Equatable {
    public var id: String
    public var title: String
    public var rows: [ViewDetailRow]

    public init(id: String, title: String, rows: [ViewDetailRow]) {
        self.id = id
        self.title = title
        self.rows = rows
    }
}

public struct ViewDetailRow: Identifiable, Sendable, Equatable {
    /// How a row is shown.
    public enum Style: Sendable, Equatable {
        /// Title and value.
        case plain
        /// Title and value with a warning symbol: something is wrong, e.g. an ambiguous layout.
        case warning
        /// One line of code across the row, in a monospaced font (`title`), e.g. a constraint.
        case code
        /// Like `code`, dimmed: there but of less consequence, e.g. a constraint that does not
        /// decide the view's frame.
        case dimmedCode
    }

    public var id: String
    public var title: String
    public var value: String
    /// Drawn as a swatch next to the value, for colours.
    public var color: ViewDetailColor?
    public var style: Style
    /// Another node the row names, which clicking it selects (and hovering highlights).
    public var linkedNodeID: String?
    /// For a constraint: what the canvas draws while the row is hovered or selected.
    public var constraint: ViewConstraintDrawing?
    /// For a rectangle (a frame, bounds): its numbers, which the inspector lays out as X, Y,
    /// width and height; `value` says the same in one line.
    public var rect: CGRect?
    /// The original value when the property is a boolean.
    public var flag: Bool?

    public init(
        id: String, title: String, value: String, color: ViewDetailColor? = nil, style: Style = .plain,
        linkedNodeID: String? = nil, constraint: ViewConstraintDrawing? = nil, rect: CGRect? = nil, flag: Bool? = nil
    ) {
        self.id = id
        self.title = title
        self.value = value
        self.color = color
        self.style = style
        self.linkedNodeID = linkedNodeID
        self.constraint = constraint
        self.rect = rect
        self.flag = flag
    }
}

/// A layout constraint as the canvas draws it: between two nodes' edges, centres or sizes, or a
/// node's size on its own, with its constant.
public struct ViewConstraintDrawing: Sendable, Equatable, Hashable {
    /// The edges, centres and sizes the canvas can draw. Leading and trailing are taken as left
    /// and right, margins as the edges they are inset from, and baselines as the top or bottom.
    public enum Attribute: String, Sendable, Hashable {
        case left, right, top, bottom, centerX, centerY, width, height

        public var isHorizontal: Bool { [.left, .right, .centerX, .width].contains(self) }
        public var isSize: Bool { self == .width || self == .height }
    }

    public struct Anchor: Sendable, Equatable, Hashable {
        public var nodeID: String
        public var attribute: Attribute

        public init(nodeID: String, attribute: Attribute) {
            self.nodeID = nodeID
            self.attribute = attribute
        }
    }

    public var first: Anchor
    /// Nil for a size set to a constant.
    public var second: Anchor?
    /// e.g. "16", "≥ 44": drawn beside the line.
    public var label: String

    public init(first: Anchor, second: Anchor? = nil, label: String) {
        self.first = first
        self.second = second
        self.label = label
    }
}

/// An sRGB colour with components from 0 to 1.
public struct ViewDetailColor: Sendable, Equatable, Hashable {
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
}

/// An image that arrived after its snapshot.
public struct ViewSnapshotImage: Sendable {
    public var nodeID: String
    public var image: CGImage

    public init(nodeID: String, image: CGImage) {
        self.nodeID = nodeID
        self.image = image
    }
}

/// Why a snapshot could not be taken, as sentences for the window.
public enum ViewSnapshotError: Error, Equatable, Sendable, LocalizedError {
    /// Nothing answered: no app can be inspected.
    case noTarget(String)
    /// The app is in the background and cannot be read.
    case inBackground(appName: String, message: String)
    case failed(String)

    public var errorDescription: String? {
        switch self {
        case .noTarget(let message), .inBackground(_, let message), .failed(let message): message
        }
    }
}

/// Where snapshots come from: apps that embed LookinServer (`LookinSnapshotSource`), apps Tether
/// launched with its view probe (`ProbeSnapshotSource`), the screen's accessibility elements
/// (`ElementSnapshotSource`), the first of several with something to show
/// (`SnapshotSourceChain`), or a fixed snapshot (`FixedSnapshotSource`, for demo mode).
public protocol ViewSnapshotSource: Sendable {
    /// What can be inspected now. Throws `ViewSnapshotError.noTarget` when nothing answered.
    func targets() async throws -> [ViewSnapshotTarget]
    /// The target's views now, with whatever images are at hand.
    func snapshot(of target: ViewSnapshotTarget) async throws -> ViewSnapshot
    /// The images `snapshot` left out, as they arrive; finishes when all have been tried.
    func images(for snapshot: ViewSnapshot, of target: ViewSnapshotTarget) -> AsyncStream<ViewSnapshotImage>
    /// One picture per node of the node with everything inside it drawn in (its sublayers), as
    /// the app draws it, covering the node's `screenFrame`. Yields only the nodes it could draw and
    /// finishes when all have been tried. An empty stream means the canvas composes the nodes'
    /// own images instead.
    func groupImages(for nodeIDs: [String], in snapshot: ViewSnapshot, of target: ViewSnapshotTarget)
        -> AsyncStream<ViewSnapshotImage>
    /// The node's properties, as titled sections.
    func details(for node: ViewSnapshotNode, of target: ViewSnapshotTarget) async throws -> [ViewDetailSection]
    /// Does what a note offered. `progress` says what is happening, in a few words. Throws a
    /// `ViewSnapshotError` whose message says why it could not be done.
    func perform(_ action: ViewSnapshotAction, progress: @escaping @Sendable (String) -> Void) async throws
}

extension ViewSnapshotSource {
    /// None: a source that cannot draw a node with its subtree leaves it to the canvas, which
    /// composes the nodes' own images.
    public func groupImages(for nodeIDs: [String], in snapshot: ViewSnapshot, of target: ViewSnapshotTarget)
        -> AsyncStream<ViewSnapshotImage>
    {
        AsyncStream { $0.finish() }
    }

    public func perform(_ action: ViewSnapshotAction, progress: @escaping @Sendable (String) -> Void) async throws {
        throw ViewSnapshotError.failed("“\(action.title)” isn’t available here.")
    }
}
