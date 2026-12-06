public import CoreGraphics
import Foundation
import Synchronization

/// One accessibility element of a screen, as a device reports it: what VoiceOver would read,
/// where it is, and what it contains. The app supplies these (from its own device model), so
/// this package needs nothing but plain values.
public struct ScreenElement: Sendable, Equatable {
    /// e.g. "Button", "StaticText", "Application": macOS accessibility roles without "AX".
    public var role: String
    public var label: String?
    public var value: String?
    /// The developer's accessibility identifier.
    public var identifier: String?
    public var hint: String?
    /// In the screen's points, top-left origin.
    public var frame: CGRect
    public var isEnabled: Bool
    /// e.g. "selected", "header".
    public var traits: [String]
    public var children: [ScreenElement]

    public init(
        role: String, label: String? = nil, value: String? = nil, identifier: String? = nil, hint: String? = nil,
        frame: CGRect, isEnabled: Bool = true, traits: [String] = [], children: [ScreenElement] = []
    ) {
        self.role = role
        self.label = label
        self.value = value
        self.identifier = identifier
        self.hint = hint
        self.frame = frame
        self.isEnabled = isEnabled
        self.traits = traits
        self.children = children
    }
}

/// A picture of the whole screen, to cut each element's pixels from.
public struct ScreenImage: Sendable {
    public var image: CGImage
    /// The screen in points.
    public var pointSize: CGSize
    /// Pixels per point.
    public var scale: Double

    public init(image: CGImage, pointSize: CGSize, scale: Double) {
        self.image = image
        self.pointSize = pointSize
        self.scale = scale
    }
}

/// The app in front, to title the window with.
public struct ForegroundApp: Sendable, Equatable {
    public var name: String
    public var bundleIdentifier: String?
    /// Part of the system: its views cannot be read from inside.
    public var isSystemApp: Bool

    public init(name: String, bundleIdentifier: String? = nil, isSystemApp: Bool = false) {
        self.name = name
        self.bundleIdentifier = bundleIdentifier
        self.isSystemApp = isSystemApp
    }
}

/// Snapshots of a screen's accessibility elements, for apps whose views cannot be read from
/// inside (not launched with Tether's view probe) and devices where nothing can be: each element is a node titled with
/// its role and stacked by the usual rule (`ViewLevels`). The application element carries the
/// whole screenshot and each element without children the screenshot cut to its frame, lifted
/// above it; containers are outlines, since their pixels are their children's and the
/// application's, and repeating them plane after plane only blurs the stack.
public final class ElementSnapshotSource: ViewSnapshotSource {
    public typealias Elements = @Sendable () async throws -> ScreenElement?
    public typealias Screenshot = @Sendable () async throws -> ScreenImage?
    public typealias App = @Sendable () async throws -> ForegroundApp?
    /// The note for a snapshot of the app in front (nil when none is known).
    public typealias Note = @Sendable (ForegroundApp?) -> ViewSnapshotNote?
    /// Does what a note offered.
    public typealias Perform = @Sendable (ViewSnapshotAction, @escaping @Sendable (String) -> Void) async throws -> Void

    private let deviceName: String
    private let note: Note
    private let elements: Elements
    private let screenshot: Screenshot
    private let foregroundApp: App
    private let performAction: Perform?
    /// The last snapshot's elements by node id, for details, and the app last seen in front.
    private let elementsByID = Mutex<[String: ScreenElement]>([:])
    private let lastApp = Mutex<ForegroundApp?>(nil)

    /// - Parameters:
    ///   - note: shown above the canvas with every snapshot, e.g. why it shows elements.
    ///   - elements: the screen's element tree (nil: none could be read).
    ///   - screenshot: the screen now; nil or a failure leaves the nodes as outlines.
    ///   - foregroundApp: the app in front; nil or a failure titles the window "Screen".
    public convenience init(
        deviceName: String, note: ViewSnapshotNote? = nil, elements: @escaping Elements,
        screenshot: @escaping Screenshot, foregroundApp: @escaping App
    ) {
        self.init(
            deviceName: deviceName, noteForApp: { _ in note }, elements: elements, screenshot: screenshot,
            foregroundApp: foregroundApp)
    }

    /// - Parameters:
    ///   - noteForApp: the note for the app in front, e.g. one offering to relaunch it.
    ///   - perform: does what such a note offers.
    public init(
        deviceName: String, noteForApp: @escaping Note, elements: @escaping Elements,
        screenshot: @escaping Screenshot, foregroundApp: @escaping App, perform: Perform? = nil
    ) {
        self.deviceName = deviceName
        self.note = noteForApp
        self.elements = elements
        self.screenshot = screenshot
        self.foregroundApp = foregroundApp
        self.performAction = perform
    }

    public func perform(_ action: ViewSnapshotAction, progress: @escaping @Sendable (String) -> Void) async throws {
        guard let performAction else {
            throw ViewSnapshotError.failed("“\(action.title)” isn’t available here.")
        }
        try await performAction(action, progress)
    }

    /// The name of the target when no app is known to be in front.
    static let screenName = "Screen"

    public func targets() async throws -> [ViewSnapshotTarget] {
        let app = try? await foregroundApp()
        lastApp.withLock { $0 = app }
        let key = app?.bundleIdentifier ?? app?.name ?? Self.screenName
        return [
            ViewSnapshotTarget(
                id: "elements:\(key)", stableKey: key, name: app?.name ?? Self.screenName,
                detail: app?.bundleIdentifier)
        ]
    }

    public func snapshot(of target: ViewSnapshotTarget) async throws -> ViewSnapshot {
        let root: ScreenElement?
        do {
            root = try await elements()
        } catch let error as CancellationError {
            throw error
        } catch {
            throw ViewSnapshotError.failed(error.localizedDescription)
        }
        guard let root, !Self.isEmpty(root) else {
            throw ViewSnapshotError.noTarget(
                "\(deviceName) shows nothing Tether can read: there are no accessibility elements on its screen.")
        }
        let image = try? await screenshot()
        try Task.checkCancellation()
        var (snapshot, byID) = Self.snapshot(
            of: root, screenshot: image, appName: target.name, deviceName: deviceName, date: Date())
        snapshot.note = note(lastApp.withLock { $0 })
        elementsByID.withLock { $0 = byID }
        return snapshot
    }

    /// Every image comes with the snapshot.
    public func images(for snapshot: ViewSnapshot, of target: ViewSnapshotTarget) -> AsyncStream<ViewSnapshotImage> {
        AsyncStream { $0.finish() }
    }

    public func details(for node: ViewSnapshotNode, of target: ViewSnapshotTarget) async throws -> [ViewDetailSection] {
        guard let element = elementsByID.withLock({ $0[node.id] }) else {
            throw ViewSnapshotError.failed("This element is no longer on the screen. Reload to read it again.")
        }
        return Self.details(of: element, node: node)
    }

    // MARK: Converting

    /// A tree with nothing in it: no children and no area.
    static func isEmpty(_ root: ScreenElement) -> Bool {
        root.children.isEmpty && (root.frame.width < 1 || root.frame.height < 1)
    }

    /// A snapshot of the element tree, with each node's pixels cut from `screenshot`, and the
    /// elements by node id. Node ids are paths of child indexes ("0", "0.2", "0.2.1"), which stay
    /// the same across reloads while the screen keeps its shape.
    static func snapshot(
        of root: ScreenElement, screenshot: ScreenImage?, appName: String, deviceName: String?, date: Date
    ) -> (ViewSnapshot, [String: ScreenElement]) {
        let screenSize = screenSize(root: root, screenshot: screenshot)
        let screen = CGRect(origin: .zero, size: screenSize)
        let cutter = screenshot.flatMap { ImageCutter(screenshot: $0) }
        var byID: [String: ScreenElement] = [:]

        func convert(_ element: ScreenElement, id: String, parentOrigin: CGPoint, isRoot: Bool) -> ViewSnapshotNode {
            byID[id] = element
            let frame = element.frame.standardized
            let visible = frame.intersection(screen)
            let hasArea = frame.width >= 1 && frame.height >= 1
            // Wholly outside the screen: kept in the outline, not drawn. An element without area
            // is drawn as nothing anyway, so it stays visible unless it sits off the screen too.
            let isOffScreen = hasArea ? (visible.isNull || visible.width < 1 || visible.height < 1) : !screen.contains(frame.origin)
            // The canvas draws a node's image over its whole frame, so only an element wholly on
            // the screen has pixels to show; one cut off by the edge is drawn as an outline.
            let isWhollyOnScreen = hasArea && screen.insetBy(dx: -0.5, dy: -0.5).contains(frame)
            var image: CGImage?
            if let cutter, isWhollyOnScreen {
                // The application element covers the screen: it carries the whole screenshot,
                // the plane everything else is lifted from.
                if isRoot, abs(frame.width - screen.width) < 1, abs(frame.height - screen.height) < 1 {
                    image = cutter.whole
                } else if isRoot {
                    image = cutter.cut(frame)
                } else if element.children.isEmpty {
                    image = cutter.cut(frame)
                }
            }
            let children = element.children.enumerated().map { index, child in
                convert(child, id: "\(id).\(index)", parentOrigin: frame.origin, isRoot: false)
            }
            return ViewSnapshotNode(
                id: id, className: element.role, subtitle: subtitle(of: element), kind: kind(ofRole: element.role),
                address: nonEmpty(element.identifier),
                frame: CGRect(
                    x: frame.minX - parentOrigin.x, y: frame.minY - parentOrigin.y, width: frame.width,
                    height: frame.height),
                isHidden: isOffScreen, image: image, children: children)
        }

        let node = convert(root, id: "0", parentOrigin: .zero, isRoot: true)
        var snapshot = ViewSnapshot(
            appName: appName, deviceDescription: deviceName, screenSize: screenSize, scale: screenshot?.scale ?? 2,
            captureDate: date, roots: [node])
        snapshot.content = .accessibilityElements
        return (snapshot, byID)
    }

    /// The screen in points: the screenshot's, else the root's frame, else everything's extent.
    static func screenSize(root: ScreenElement, screenshot: ScreenImage?) -> CGSize {
        if let size = screenshot?.pointSize, size.width >= 1, size.height >= 1 { return size }
        if root.frame.width >= 1, root.frame.height >= 1 { return CGSize(width: root.frame.maxX, height: root.frame.maxY) }
        var extent = CGRect.null
        func visit(_ element: ScreenElement) {
            if element.frame.width >= 1, element.frame.height >= 1 { extent = extent.union(element.frame) }
            element.children.forEach(visit)
        }
        visit(root)
        guard !extent.isNull else { return CGSize(width: 390, height: 844) }
        return CGSize(width: max(extent.maxX, 1), height: max(extent.maxY, 1))
    }

    /// The outline's second line: what the element says, or what it holds.
    static func subtitle(of element: ScreenElement) -> String? {
        (nonEmpty(element.label) ?? nonEmpty(element.value)).map { $0.replacingOccurrences(of: "\n", with: " ") }
    }

    /// The icon for an accessibility role.
    static func kind(ofRole role: String) -> ViewNodeKind {
        let name = role.hasPrefix("AX") ? String(role.dropFirst(2)) : role
        switch name {
        case "Application", "Window", "Sheet", "Dialog": return .window
        case "Button", "Link", "PopUpButton", "MenuButton", "MenuItem", "Key": return .button
        case "StaticText", "Heading", "Text": return .label
        case "Image", "Icon": return .image
        case "TextField", "SecureTextField", "SearchField", "ComboBox": return .textField
        case "TextArea", "TextView", "WebArea", "WebView": return .textView
        case "ScrollArea", "ScrollView", "ScrollBar": return .scrollView
        case "Table", "List", "Outline", "Grid", "CollectionView", "Cell", "Row": return .collection
        case "CheckBox", "Switch", "Toggle", "RadioButton": return .toggle
        case "Slider", "ProgressIndicator", "Stepper", "Incrementor", "ValueIndicator", "PageIndicator", "SegmentedControl":
            return .control
        case "TabGroup", "TabBar", "Toolbar": return .tabBar
        case "NavigationBar": return .navigationBar
        default: return .view
        }
    }

    /// The inspector's sections for an element.
    static func details(of element: ScreenElement, node: ViewSnapshotNode) -> [ViewDetailSection] {
        var identity = [ViewDetailRow(id: "role", title: "Role", value: element.role)]
        let optional: [(String, String, String?)] = [
            ("label", "Label", element.label), ("value", "Value", element.value),
            ("identifier", "Identifier", element.identifier), ("hint", "Hint", element.hint),
            ("traits", "Traits", element.traits.isEmpty ? nil : element.traits.joined(separator: ", ")),
        ]
        for (id, title, value) in optional {
            if let value = nonEmpty(value) { identity.append(ViewDetailRow(id: id, title: title, value: value)) }
        }
        identity.append(ViewDetailRow(id: "enabled", title: "Enabled", value: element.isEnabled ? "Yes" : "No", flag: element.isEnabled))
        var layout = [
            ViewDetailRow(id: "frame", title: "Frame", value: ViewValueFormat.rect(element.frame), rect: element.frame)
        ]
        if node.isHidden { layout.append(ViewDetailRow(id: "onScreen", title: "On Screen", value: "No", flag: false)) }
        layout.append(ViewDetailRow(id: "children", title: "Children", value: String(element.children.count)))
        return [
            ViewDetailSection(id: "identity", title: "Identity", rows: identity),
            ViewDetailSection(id: "layout", title: "Layout", rows: layout),
        ]
    }

    static func nonEmpty(_ text: String?) -> String? {
        guard let text = text?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return nil }
        return text
    }
}

/// Cuts rectangles, in points, out of a screenshot.
struct ImageCutter {
    let whole: CGImage
    /// Pixels per point, from the image's size against the screen's.
    let pixelsPerPoint: CGSize

    init?(screenshot: ScreenImage) {
        guard screenshot.pointSize.width >= 1, screenshot.pointSize.height >= 1 else { return nil }
        whole = screenshot.image
        pixelsPerPoint = CGSize(
            width: Double(screenshot.image.width) / screenshot.pointSize.width,
            height: Double(screenshot.image.height) / screenshot.pointSize.height)
    }

    /// The pixels of `rect` (in points), or nil when it holds none.
    func cut(_ rect: CGRect) -> CGImage? {
        let pixels = CGRect(
            x: rect.minX * pixelsPerPoint.width, y: rect.minY * pixelsPerPoint.height,
            width: rect.width * pixelsPerPoint.width, height: rect.height * pixelsPerPoint.height
        ).integral.intersection(CGRect(x: 0, y: 0, width: whole.width, height: whole.height))
        guard !pixels.isNull, pixels.width >= 1, pixels.height >= 1 else { return nil }
        return whole.cropping(to: pixels)
    }
}
