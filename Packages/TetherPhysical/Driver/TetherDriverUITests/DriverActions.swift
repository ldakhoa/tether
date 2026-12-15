import UIKit
import XCTest

/// Carries out driver requests with XCUITest. Everything here runs on the main thread, as
/// XCUITest requires.
@MainActor
final class DriverActions {
    private static let springboardID = "com.apple.springboard"
    private let springboard = XCUIApplication(bundleIdentifier: springboardID)
    private var lastForeground: String?

    // MARK: Device

    /// Screen size in points and pixels per point. `UIScreen` in the runner process reports a
    /// compatibility size (the runner has no launch screen), so the size comes from SpringBoard's
    /// frame and the scale from a screenshot, once.
    private var screenGeometry: (size: CGSize, scale: Double)?

    func info() -> DriverWire.Info {
        let geometry = screenGeometry ?? measureScreen()
        screenGeometry = geometry
        #if targetEnvironment(simulator)
        let isSimulator = true
        #else
        let isSimulator = false
        #endif
        return DriverWire.Info(
            version: DriverWire.version,
            screenSize: DriverWire.Size(width: geometry.size.width, height: geometry.size.height),
            scale: geometry.scale,
            orientation: Self.name(of: XCUIDevice.shared.orientation),
            systemVersion: UIDevice.current.systemVersion,
            isSimulator: isSimulator
        )
    }

    private func measureScreen() -> (size: CGSize, scale: Double) {
        let frame = springboard.frame
        let image = XCUIScreen.main.screenshot().image
        let pixelWidth = Double(image.size.width * image.scale)
        let pixelHeight = Double(image.size.height * image.scale)
        // Native orientation is portrait: the short side is the width.
        let points = CGSize(width: min(frame.width, frame.height), height: max(frame.width, frame.height))
        let scale = points.width > 0 ? (min(pixelWidth, pixelHeight) / Double(points.width)).rounded() : Double(image.scale)
        return (points, max(1, scale))
    }

    // MARK: Touch

    // Recorded touches play through `TouchSynthesis`. These public calls wait for the app to
    // become idle around every event; the Mac uses them only when this XCTest cannot play a
    // recorded touch.

    /// A coordinate at a screen point. Coordinates hang off SpringBoard, whose frame is the whole
    /// screen, so they work whichever app is in front.
    private func coordinate(_ point: DriverWire.Point) -> XCUICoordinate {
        springboard.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 0))
            .withOffset(CGVector(dx: point.x, dy: point.y))
    }

    func tap(_ request: DriverWire.Tap) {
        let target = coordinate(request.point)
        if request.count == 2 {
            target.doubleTap()
        } else {
            for _ in 0..<max(1, request.count) { target.tap() }
        }
    }

    func press(_ request: DriverWire.Press) {
        coordinate(request.point).press(forDuration: max(0, request.seconds))
    }

    func drag(_ request: DriverWire.Drag) throws {
        guard let first = request.points.first, let last = request.points.last, request.points.count >= 2 else {
            throw DriverError("A drag needs at least two points.")
        }
        coordinate(first).press(
            forDuration: max(0, request.pressSeconds),
            thenDragTo: coordinate(last),
            withVelocity: XCUIGestureVelocity(rawValue: max(1, request.velocity)),
            thenHoldForDuration: max(0, request.holdSeconds)
        )
    }

    func pinch(_ request: DriverWire.Pinch) throws {
        guard request.scale > 0 else { throw DriverError("The pinch scale must be above zero.") }
        let element = try hitElement(at: request.point)
        element.pinch(withScale: request.scale, velocity: request.velocity)
    }

    /// The deepest element under `point` in the foreground app that a query can find again (it
    /// has an accessibility identifier), or the app itself. XCUITest pinches around an element's
    /// centre; it has no call that pinches around an arbitrary point.
    private func hitElement(at point: DriverWire.Point) throws -> XCUIElement {
        let app = foregroundApplication(candidates: [])
        guard let snapshot = try? app.snapshot() else { return app }
        let target = CGPoint(x: point.x, y: point.y)
        var node: any XCUIElementSnapshot = snapshot
        var best: (type: XCUIElement.ElementType, identifier: String)?
        while let child = node.children.last(where: { $0.frame.contains(target) }) {
            node = child
            if !child.identifier.isEmpty { best = (child.elementType, child.identifier) }
        }
        guard let best else { return app }
        let match = app.descendants(matching: best.type).matching(identifier: best.identifier).firstMatch
        return match.exists ? match : app
    }

    // MARK: Keyboard

    func type(_ request: DriverWire.TypeText) throws {
        try focusedElement(bundleID: request.bundleID).typeText(request.text)
    }

    /// The element with keyboard focus. Typing when nothing has focus is an XCTest failure,
    /// which would end the test and with it the driver, so it is checked first.
    private func focusedElement(bundleID: String?) throws -> XCUIElement {
        var bundleIDs: [String] = []
        if let bundleID {
            bundleIDs.append(bundleID)
        } else {
            bundleIDs.append(foregroundBundleID(candidates: []) ?? Self.springboardID)
            bundleIDs.append(Self.springboardID)  // System alerts belong to SpringBoard.
            // Spotlight's search field lives in its own process.
            bundleIDs.append("com.apple.Spotlight")
        }
        let focused = NSPredicate(format: "hasKeyboardFocus == true")
        var seen = Set<String>()
        for bundleID in bundleIDs where seen.insert(bundleID).inserted {
            // The foreground fallback can already be SpringBoard. Query each process only
            // once, and avoid resolving an accessibility tree for an app that is not running
            // (notably Spotlight); XCTest can spend seconds trying to resolve that query.
            let app = XCUIApplication(bundleIdentifier: bundleID)
            guard app.state != .notRunning else { continue }
            let element = app.descendants(matching: .any).matching(focused).firstMatch
            if element.exists { return element }
        }
        throw NotFound("Nothing has keyboard focus. Tap a text field first.")
    }

    func key(_ request: DriverWire.Key) throws {
        var flags: XCUIElement.KeyModifierFlags = []
        for modifier in request.modifiers {
            switch modifier {
            case "shift": flags.insert(.shift)
            case "control": flags.insert(.control)
            case "option": flags.insert(.option)
            case "command": flags.insert(.command)
            default: throw DriverError("Unknown modifier \(modifier).")
            }
        }
        try focusedElement(bundleID: request.bundleID).typeKey(request.key, modifierFlags: flags)
    }

    // MARK: Buttons and Siri

    func press(button: String) throws {
        let device = XCUIDevice.shared
        let mapped: XCUIDevice.Button
        switch button {
        case "home":
            mapped = .home
        case "action":
            mapped = .action
        case "camera":
            mapped = .camera
        #if !targetEnvironment(simulator)
        case "volumeUp":
            mapped = .volumeUp
        case "volumeDown":
            mapped = .volumeDown
        #endif
        default:
            throw UnsupportedRequest("pressing the \(button) button")
        }
        guard device.hasHardwareButton(mapped) else {
            throw UnsupportedRequest("pressing the \(button) button on this device")
        }
        device.press(mapped)
    }

    func siri(_ request: DriverWire.Siri) {
        XCUIDevice.shared.siriService.activate(voiceRecognitionText: request.text)
    }

    // MARK: Orientation

    func orientation() -> String {
        Self.name(of: XCUIDevice.shared.orientation)
    }

    func setOrientation(_ request: DriverWire.Orientation) throws {
        let value: UIDeviceOrientation =
            switch request.orientation {
            case "portrait": .portrait
            case "portraitUpsideDown": .portraitUpsideDown
            case "landscapeLeft": .landscapeLeft
            case "landscapeRight": .landscapeRight
            case "faceUp": .faceUp
            case "faceDown": .faceDown
            default: throw DriverError("Unknown orientation \(request.orientation).")
            }
        XCUIDevice.shared.orientation = value
    }

    static func name(of orientation: UIDeviceOrientation) -> String {
        switch orientation {
        case .portrait: "portrait"
        case .portraitUpsideDown: "portraitUpsideDown"
        case .landscapeLeft: "landscapeLeft"
        case .landscapeRight: "landscapeRight"
        case .faceUp: "faceUp"
        case .faceDown: "faceDown"
        default: "unknown"
        }
    }

    // MARK: Apps and the UI tree

    /// XCUITest has no public call that names the frontmost app, so this checks the candidates
    /// the Mac passed (apps it knows are running), the last app found, then SpringBoard.
    func foregroundBundleID(candidates: [String]) -> String? {
        var ordered: [String] = []
        if let lastForeground { ordered.append(lastForeground) }
        ordered.append(contentsOf: candidates)
        var seen = Set<String>()
        for bundleID in ordered where seen.insert(bundleID).inserted && bundleID != Self.springboardID {
            if XCUIApplication(bundleIdentifier: bundleID).state == .runningForeground {
                lastForeground = bundleID
                return bundleID
            }
        }
        return springboard.state == .runningForeground ? Self.springboardID : nil
    }

    private func foregroundApplication(candidates: [String]) -> XCUIApplication {
        XCUIApplication(bundleIdentifier: foregroundBundleID(candidates: candidates) ?? Self.springboardID)
    }

    func tree(_ request: DriverWire.Tree) throws -> DriverWire.TreeResult {
        if request.includeWindows == true {
            var screen = Self.node(from: try springboard.snapshot())
            screen.role = "Screen"
            screen.identifier = Self.springboardID
            for id in Set(request.candidates) where id != Self.springboardID {
                let app = XCUIApplication(bundleIdentifier: id)
                guard app.state == .runningForeground, let snapshot = try? app.snapshot() else { continue }
                // The application itself can span the display even if its window is tiled.
                // Send only the window bounds, never the contents of other apps.
                let windows = snapshot.children.filter { $0.elementType == .window && !$0.frame.isEmpty }
                for window in windows {
                    let rect = window.frame
                    let frame = [rect.minX, rect.minY, rect.width, rect.height].map(Double.init)
                    guard frame.allSatisfy(\.isFinite) else { continue }
                    screen.children.append(DriverWire.Node(
                        role: "Application", identifier: id, frame: frame,
                        isEnabled: true, isSelected: false, hasFocus: false, children: []))
                }
            }
            return DriverWire.TreeResult(bundleID: Self.springboardID, root: screen)
        }
        let bundleID = request.bundleID ?? foregroundBundleID(candidates: request.candidates) ?? Self.springboardID
        let app = XCUIApplication(bundleIdentifier: bundleID)
        guard app.state != .notRunning else {
            throw NotFound("\(bundleID) is not running.")
        }
        let snapshot = try app.snapshot()
        return DriverWire.TreeResult(bundleID: bundleID, root: Self.node(from: snapshot))
    }

    private static func node(from snapshot: any XCUIElementSnapshot) -> DriverWire.Node {
        func text(_ value: String) -> String? { value.isEmpty ? nil : value }
        let value: String? =
            switch snapshot.value {
            case let string as String: text(string)
            case let number as NSNumber: number.stringValue
            case nil: nil
            case let other?: String(describing: other)
            }
        let frame = snapshot.frame
        return DriverWire.Node(
            role: roleName(snapshot.elementType),
            identifier: text(snapshot.identifier),
            label: text(snapshot.label),
            value: value,
            title: text(snapshot.title),
            placeholder: snapshot.placeholderValue.flatMap(text),
            frame: [frame.origin.x, frame.origin.y, frame.size.width, frame.size.height].map { $0.isFinite ? Double($0) : 0 },
            isEnabled: snapshot.isEnabled,
            isSelected: snapshot.isSelected,
            hasFocus: snapshot.hasFocus,
            children: snapshot.children.map { node(from: $0) }
        )
    }

    // MARK: Screenshots

    func screenshot(_ request: DriverWire.Screenshot) throws -> (Data, String) {
        let image = XCUIScreen.main.screenshot().image
        let scaled: UIImage
        if request.scale > 0, request.scale < 1 {
            let size = CGSize(width: image.size.width * request.scale, height: image.size.height * request.scale)
            let format = UIGraphicsImageRendererFormat()
            format.scale = image.scale
            scaled = UIGraphicsImageRenderer(size: size, format: format).image { _ in
                image.draw(in: CGRect(origin: .zero, size: size))
            }
        } else {
            scaled = image
        }
        if request.format == "jpeg" {
            guard let data = scaled.jpegData(compressionQuality: min(max(request.quality, 0), 1)) else {
                throw DriverError("Could not encode the screenshot.")
            }
            return (data, "image/jpeg")
        }
        guard let data = scaled.pngData() else { throw DriverError("Could not encode the screenshot.") }
        return (data, "image/png")
    }

    static func roleName(_ type: XCUIElement.ElementType) -> String {
        switch type {
        case .any: "Any"
        case .other: "Other"
        case .application: "Application"
        case .group: "Group"
        case .window: "Window"
        case .sheet: "Sheet"
        case .drawer: "Drawer"
        case .alert: "Alert"
        case .dialog: "Dialog"
        case .button: "Button"
        case .radioButton: "RadioButton"
        case .radioGroup: "RadioGroup"
        case .checkBox: "CheckBox"
        case .disclosureTriangle: "DisclosureTriangle"
        case .popUpButton: "PopUpButton"
        case .comboBox: "ComboBox"
        case .menuButton: "MenuButton"
        case .toolbarButton: "ToolbarButton"
        case .popover: "Popover"
        case .keyboard: "Keyboard"
        case .key: "Key"
        case .navigationBar: "NavigationBar"
        case .tabBar: "TabBar"
        case .tabGroup: "TabGroup"
        case .toolbar: "Toolbar"
        case .statusBar: "StatusBar"
        case .table: "Table"
        case .tableRow: "TableRow"
        case .tableColumn: "TableColumn"
        case .outline: "Outline"
        case .outlineRow: "OutlineRow"
        case .browser: "Browser"
        case .collectionView: "CollectionView"
        case .slider: "Slider"
        case .pageIndicator: "PageIndicator"
        case .progressIndicator: "ProgressIndicator"
        case .activityIndicator: "ActivityIndicator"
        case .segmentedControl: "SegmentedControl"
        case .picker: "Picker"
        case .pickerWheel: "PickerWheel"
        case .switch: "Switch"
        case .toggle: "Toggle"
        case .link: "Link"
        case .image: "Image"
        case .icon: "Icon"
        case .searchField: "SearchField"
        case .scrollView: "ScrollView"
        case .scrollBar: "ScrollBar"
        case .staticText: "StaticText"
        case .textField: "TextField"
        case .secureTextField: "SecureTextField"
        case .datePicker: "DatePicker"
        case .textView: "TextView"
        case .menu: "Menu"
        case .menuItem: "MenuItem"
        case .menuBar: "MenuBar"
        case .menuBarItem: "MenuBarItem"
        case .map: "Map"
        case .webView: "WebView"
        case .incrementArrow: "IncrementArrow"
        case .decrementArrow: "DecrementArrow"
        case .timeline: "Timeline"
        case .ratingIndicator: "RatingIndicator"
        case .valueIndicator: "ValueIndicator"
        case .splitGroup: "SplitGroup"
        case .splitter: "Splitter"
        case .relevanceIndicator: "RelevanceIndicator"
        case .colorWell: "ColorWell"
        case .helpTag: "HelpTag"
        case .matte: "Matte"
        case .dockItem: "DockItem"
        case .ruler: "Ruler"
        case .rulerMarker: "RulerMarker"
        case .grid: "Grid"
        case .levelIndicator: "LevelIndicator"
        case .cell: "Cell"
        case .layoutArea: "LayoutArea"
        case .layoutItem: "LayoutItem"
        case .handle: "Handle"
        case .stepper: "Stepper"
        case .tab: "Tab"
        case .touchBar: "TouchBar"
        case .statusItem: "StatusItem"
        @unknown default: "Other"
        }
    }
}

struct UnsupportedRequest: Error, CustomStringConvertible {
    var description: String
    init(_ operation: String) { description = operation }
}

struct NotFound: Error, CustomStringConvertible {
    var description: String
    init(_ description: String) { self.description = description }
}
