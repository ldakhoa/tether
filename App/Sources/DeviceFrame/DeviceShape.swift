import CoreGraphics
import TetherCore

/// Something on the drawn device that can be clicked.
enum FrameControl: Hashable, Sendable {
    case button(HardwareButton)
    case action(SystemAction)

    var title: String {
        switch self {
        case .button(.home): "Home"
        case .button(.lock): "Side Button"
        case .button(.volumeUp): "Volume Up"
        case .button(.volumeDown): "Volume Down"
        case .button(.siri): "Siri"
        case .button(.appSwitcher): "App Switcher"
        case .button(.side): "Side Button"
        case .button(.action): "Action Button"
        case .action(.toggleMute): "Ring/Silent"
        case .action(let action): action.rawValue
        }
    }

    /// Holding a button for at least this long holds it on the device; a shorter click presses it.
    static let holdThreshold = Duration.milliseconds(500)

    /// What the button does, for its help tag. The side button of an iPhone or iPad also starts
    /// Siri when held, which a simulator that booted slim cannot do: the services Siri needs are
    /// among those a slim boot leaves out.
    func help(on device: DeviceDescriptor) -> String {
        guard case .button(.lock) = self, device.platform == .iOS || device.platform == .iPadOS else { return title }
        if device.kind == .simulator && device.isSlim {
            return "Side Button. Click to lock. Holding it starts Siri on a full boot; this simulator booted slim, which leaves Siri off."
        }
        return "Side Button. Click to lock; hold to start Siri, which listens while you hold."
    }
}

/// What a click on the drawn device sends: a press, or a hold for as long as the mouse button
/// was down.
enum FrameClick: Equatable, Sendable {
    case press(FrameControl)
    case hold(HardwareButton, Duration)
}

/// The outline of a device drawn around its screen, in device points of the portrait (native)
/// orientation, so it scales with zoom and turns with the device.
struct DeviceShape: Equatable, Sendable {
    enum Family: String, Equatable, Sendable, CaseIterable {
        case phoneWithIsland
        case phoneWithNotch
        case phoneWithHomeButton
        case tablet
        case tabletWithHomeButton
        /// A rounded body with no buttons, for anything the table does not know.
        case generic
        /// No body at all: the "Show Device Frame" setting is off.
        case screenOnly
        /// Apple Watch: the Digital Crown and the side button on the right.
        case watch
        /// Apple Watch Ultra: the crown and side button, and the Action button on the left.
        case watchWithActionButton
        /// iPhone Duo closed: the cover display, the hinge's spine along the left edge.
        case foldableCover
        /// iPhone Duo open: the inner display, folding across its middle.
        case foldableInner
    }

    /// Corner radii that differ from corner to corner.
    struct Corners: Equatable, Sendable {
        var topLeft: CGFloat
        var topRight: CGFloat
        var bottomRight: CGFloat
        var bottomLeft: CGFloat

        static func uniform(_ value: CGFloat) -> Corners {
            Corners(topLeft: value, topRight: value, bottomRight: value, bottomLeft: value)
        }

        func inset(by amount: CGFloat) -> Corners {
            Corners(topLeft: max(0, topLeft - amount), topRight: max(0, topRight - amount),
                    bottomRight: max(0, bottomRight - amount), bottomLeft: max(0, bottomLeft - amount))
        }

        func scaled(by scale: CGFloat) -> Corners {
            Corners(topLeft: topLeft * scale, topRight: topRight * scale, bottomRight: bottomRight * scale,
                    bottomLeft: bottomLeft * scale)
        }
    }

    /// Where a foldable folds, drawn on the body.
    enum Hinge: Equatable, Sendable {
        /// Closed: the folded hinge shows as a spine of this width along the body's left edge.
        case spine(width: CGFloat)
        /// Open: the fold runs across the screen's middle, marked by a short line in the bezel on
        /// each side.
        case crease
    }

    enum Edge: Equatable, Sendable {
        case left
        case right
        case top
    }

    /// A button on the body's edge. `center` and `length` run along the edge, measured from
    /// the body's top (left and right edges) or left (top edge).
    struct SideButton: Equatable, Sendable {
        var edge: Edge
        var center: CGFloat
        var length: CGFloat
        var control: FrameControl
        /// How far the button stands out from the body; the Digital Crown stands out further.
        var depth: CGFloat = DeviceShape.buttonDepth
        /// Holding the mouse button on it holds the device's button (a watch's buttons, and the side
        /// button of an iPhone or iPad, which starts Siri while held).
        var holds = false
    }

    enum Cutout: Equatable, Sendable {
        case none
        /// A pill floating below the screen's top edge.
        case island(size: CGSize, top: CGFloat)
        /// A notch hanging from the screen's top edge.
        case notch(size: CGSize)
    }

    var family: Family
    /// Body around the screen: distance from each screen edge to the body's outer edge.
    var insets: Insets
    var screenCornerRadius: CGFloat
    var bodyCornerRadius: CGFloat
    /// Width of the metal band at the body's edge; the rest of the inset is black glass.
    var bandWidth: CGFloat
    var cutout: Cutout
    /// Diameter of the round Home button centred in the bottom inset, if there is one.
    var homeButtonDiameter: CGFloat?
    var buttons: [SideButton]
    /// Per-corner radii of the screen, when its corners differ (the cover display of iPhone Duo is
    /// square on the hinge side). Nil: every corner is `screenCornerRadius`.
    var screenCorners: Corners? = nil
    /// Per-corner radii of the body, when they differ. Nil: every corner is `bodyCornerRadius`.
    var bodyCorners: Corners? = nil
    var hinge: Hinge? = nil

    struct Insets: Equatable, Sendable {
        var top: CGFloat
        var left: CGFloat
        var bottom: CGFloat
        var right: CGFloat

        static let zero = Insets(top: 0, left: 0, bottom: 0, right: 0)

        static func uniform(_ value: CGFloat) -> Insets {
            Insets(top: value, left: value, bottom: value, right: value)
        }
    }

    /// How far a side button stands out from the body.
    static let buttonDepth: CGFloat = 4

    var hasFrame: Bool { family != .screenOnly }
    var hasHomeButton: Bool { homeButtonDiameter != nil }

    /// Room around the body for the buttons, so the drawing never sticks out of its canvas.
    var margin: CGFloat { hasFrame ? (buttons.map(\.depth).max() ?? Self.buttonDepth) + 1 : 0 }

    /// What a click of `heldFor` on `control` sends. A button that `holds` and was held for at
    /// least `FrameControl.holdThreshold` is held on the device for as long.
    func click(on control: FrameControl, heldFor duration: Duration) -> FrameClick {
        if case .button(let button) = control, duration >= FrameControl.holdThreshold,
           buttons.contains(where: { $0.control == control && $0.holds })
        {
            return .hold(button, duration)
        }
        return .press(control)
    }

    static func screenOnly(cornerRadius: CGFloat) -> DeviceShape {
        DeviceShape(
            family: .screenOnly, insets: .zero, screenCornerRadius: cornerRadius, bodyCornerRadius: cornerRadius,
            bandWidth: 0, cutout: .none, homeButtonDiameter: nil, buttons: []
        )
    }

    /// The same screen without the body around it.
    var withoutFrame: DeviceShape {
        var shape = DeviceShape.screenOnly(cornerRadius: screenCornerRadius)
        shape.screenCorners = screenCorners
        shape.bodyCorners = screenCorners
        return shape
    }
}

// MARK: Choosing a shape

/// Which shape each model gets. Rules are tried in order; the first that matches wins. Add a
/// rule (and a builder in `DeviceShape`) to support another kind of device.
enum DeviceShapeCatalog {
    struct Rule: Sendable {
        var family: DeviceShape.Family
        var matches: @Sendable (DeviceDescriptor, CGSize) -> Bool
    }

    static func shape(for device: DeviceDescriptor, screenSize: CGSize) -> DeviceShape {
        let family = family(for: device, screenSize: screenSize)
        return DeviceShape.make(family, screenSize: screenSize)
    }

    static func family(for device: DeviceDescriptor, screenSize: CGSize) -> DeviceShape.Family {
        rules.first { $0.matches(device, screenSize) }?.family ?? .generic
    }

    /// The family to draw in a device list, where no screen has been measured: the model's
    /// identifier and name decide alone. A foldable is its closed shape.
    static func listFamily(for device: DeviceDescriptor) -> DeviceShape.Family {
        // Taller than 2:1, so the screen's shape never argues for a Home button.
        family(for: device, screenSize: CGSize(width: 1, height: 3))
    }

    static let rules: [Rule] = [
        // iPhone Duo folds: closed it shows the cover display, open the larger inner display. Both
        // screens are nearly 4:3, so it must come before the Home-button rule.
        Rule(family: .foldableInner) { device, size in isFoldable(device) && min(size.width, size.height) >= innerDisplayMinimumWidth },
        Rule(family: .foldableCover) { device, _ in isFoldable(device) },
        // Phones. The hardware identifier is the most reliable signal, then the name, then the
        // screen's shape (Home-button phones are 16:9, the rest are taller).
        Rule(family: .phoneWithHomeButton) { device, size in
            guard device.platform == .iOS else { return false }
            if let major = identifierMajor(device, prefix: "iPhone") {
                return major < 10 || aspect(size) < 2
            }
            return nameContains(device, ["iPhone SE", "iPhone 8", "iPhone 7", "iPhone 6"]) || aspect(size) < 2
        },
        Rule(family: .phoneWithNotch) { device, _ in
            guard device.platform == .iOS else { return false }
            // iPhone X through iPhone 14, and iPhone 16e.
            if let major = identifierMajor(device, prefix: "iPhone") {
                return (10...14).contains(major) || device.modelIdentifier == "iPhone17,5"
            }
            if nameContains(device, ["Pro"]) && nameContains(device, ["iPhone 14"]) { return false }
            return nameContains(device, ["iPhone X", "iPhone 11", "iPhone 12", "iPhone 13", "iPhone 14", "iPhone 16e"])
        },
        Rule(family: .phoneWithIsland) { device, _ in device.platform == .iOS },
        // Tablets. Home-button iPads are the older generations: identifiers below iPad8 and
        // the 2019–2021 iPad, iPad mini 5 and iPad Air 3 (iPad11 and iPad12).
        Rule(family: .tabletWithHomeButton) { device, _ in
            guard device.platform == .iPadOS else { return false }
            if let major = identifierMajor(device, prefix: "iPad") {
                return major < 8 || major == 11 || major == 12
            }
            return nameContains(device, [
                "iPad (5th", "iPad (6th", "iPad (7th", "iPad (8th", "iPad (9th", "iPad mini 4", "iPad mini (5th",
                "iPad Air 2", "iPad Air (3rd", "iPad Pro (9.7", "iPad Pro (10.5", "(12.9-inch) (2nd", "(12.9-inch) (1st",
            ])
        },
        Rule(family: .tablet) { device, _ in device.platform == .iPadOS },
        // Watches. Only the Ultra has the Action button.
        Rule(family: .watchWithActionButton) { device, _ in
            device.platform == .watchOS && nameContains(device, ["Ultra"])
        },
        Rule(family: .watch) { device, _ in device.platform == .watchOS },
    ]

    /// The inner display of iPhone Duo is 669 points wide, the cover display 466.
    static let innerDisplayMinimumWidth: CGFloat = 560

    /// The size of iPhone Duo's inner display, in points as its pixels lie, for a cover display
    /// of `cover` points: 669 by 951 beside the cover's 466 by 678. For drawing the open device
    /// before its inner display has come on.
    static func innerDisplaySize(forCover cover: CGSize) -> CGSize {
        let unit = min(cover.width, cover.height) / 466
        return CGSize(width: 669 * unit, height: 951 * unit)
    }

    /// The size of iPhone Duo's cover display, in points: what a closed one is drawn with before
    /// its display is known.
    static let coverDisplaySize = CGSize(width: 466, height: 678)

    static func isFoldable(_ device: DeviceDescriptor) -> Bool {
        guard device.platform == .iOS else { return false }
        if let identifier = device.modelIdentifier, identifier == "iPhone19,4" { return true }
        return nameContains(device, ["iPhone Duo"])
    }

    private static func identifierMajor(_ device: DeviceDescriptor, prefix: String) -> Int? {
        guard let identifier = device.modelIdentifier, identifier.hasPrefix(prefix) else { return nil }
        let digits = identifier.dropFirst(prefix.count).prefix { $0.isNumber }
        return Int(digits)
    }

    private static func nameContains(_ device: DeviceDescriptor, _ needles: [String]) -> Bool {
        needles.contains { device.modelName.localizedCaseInsensitiveContains($0) }
    }

    private static func aspect(_ size: CGSize) -> CGFloat {
        let short = min(size.width, size.height)
        return short > 0 ? max(size.width, size.height) / short : 0
    }
}

// MARK: Shapes

extension DeviceShape {
    /// Builds a family's shape for a screen of `screenSize` points (portrait). Measurements
    /// are taken from a reference screen width and scaled, so a Plus or Max model keeps its look.
    static func make(_ family: Family, screenSize: CGSize) -> DeviceShape {
        let width = min(screenSize.width, screenSize.height)
        switch family {
        case .phoneWithIsland:
            let u = width / 402
            return DeviceShape(
                family: family, insets: .uniform(17 * u), screenCornerRadius: 55 * u, bodyCornerRadius: 72 * u,
                bandWidth: 4 * u, cutout: .island(size: CGSize(width: 125 * u, height: 37 * u), top: 11 * u),
                homeButtonDiameter: nil,
                buttons: phoneButtons(screenHeight: screenSize.height, insets: 34 * u, side: (0.31, 0.11))
            )
        case .phoneWithNotch:
            let u = width / 390
            return DeviceShape(
                family: family, insets: .uniform(19 * u), screenCornerRadius: 47 * u, bodyCornerRadius: 66 * u,
                bandWidth: 4 * u, cutout: .notch(size: CGSize(width: 162 * u, height: 33 * u)),
                homeButtonDiameter: nil,
                buttons: phoneButtons(screenHeight: screenSize.height, insets: 38 * u, side: (0.31, 0.11))
            )
        case .phoneWithHomeButton:
            let u = width / 375
            return DeviceShape(
                family: family, insets: Insets(top: 104 * u, left: 22 * u, bottom: 104 * u, right: 22 * u),
                screenCornerRadius: 0, bodyCornerRadius: 62 * u, bandWidth: 4 * u, cutout: .none,
                homeButtonDiameter: 62 * u,
                buttons: phoneButtons(screenHeight: screenSize.height, insets: 208 * u, side: (0.27, 0.075))
            )
        case .tablet:
            let u = width / 820
            let insets = Insets.uniform(30 * u)
            return DeviceShape(
                family: family, insets: insets, screenCornerRadius: 20 * u, bodyCornerRadius: 50 * u,
                bandWidth: 4 * u, cutout: .none, homeButtonDiameter: nil,
                buttons: tabletButtons(screenWidth: screenSize.width, insets: insets, unit: u)
            )
        case .tabletWithHomeButton:
            let u = width / 810
            let insets = Insets(top: 96 * u, left: 44 * u, bottom: 96 * u, right: 44 * u)
            return DeviceShape(
                family: family, insets: insets, screenCornerRadius: 0, bodyCornerRadius: 56 * u,
                bandWidth: 4 * u, cutout: .none, homeButtonDiameter: 58 * u,
                buttons: tabletButtons(screenWidth: screenSize.width, insets: insets, unit: u)
            )
        case .generic:
            let inset = max(10, width * 0.04)
            let radius = width * 0.06
            return DeviceShape(
                family: family, insets: .uniform(inset), screenCornerRadius: radius, bodyCornerRadius: radius + inset,
                bandWidth: max(2, inset * 0.2), cutout: .none, homeButtonDiameter: nil, buttons: []
            )
        case .watch, .watchWithActionButton:
            // Measured from a 46 mm Series watch (208 pt wide); the Ultra's bezel is a little
            // wider and its screen's corners tighter.
            let ultra = family == .watchWithActionButton
            let u = width / 208
            let insets = Insets.uniform((ultra ? 20 : 16) * u)
            return DeviceShape(
                family: family, insets: insets, screenCornerRadius: (ultra ? 30 : 40) * u,
                bodyCornerRadius: (ultra ? 46 : 54) * u, bandWidth: 4 * u, cutout: .none, homeButtonDiameter: nil,
                buttons: watchButtons(screenHeight: screenSize.height, insets: insets, unit: u, actionButton: ultra)
            )
        case .foldableCover:
            // Measured from the cover display (466 by 678 points): narrow bezels, the hinge's
            // spine on the left, and the volume buttons on the top edge.
            let u = width / 466
            let screen = Corners(topLeft: 8 * u, topRight: 59 * u, bottomRight: 59 * u, bottomLeft: 8 * u)
            return DeviceShape(
                family: family, insets: Insets(top: 14 * u, left: 26 * u, bottom: 14 * u, right: 22 * u),
                screenCornerRadius: 59 * u, bodyCornerRadius: 80 * u, bandWidth: 3 * u, cutout: .none,
                homeButtonDiameter: nil,
                buttons: [
                    SideButton(edge: .top, center: 269 * u, length: 66 * u, control: .button(.volumeDown)),
                    SideButton(edge: .top, center: 349 * u, length: 66 * u, control: .button(.volumeUp)),
                    SideButton(edge: .right, center: 258 * u, length: 113 * u, control: .button(.lock), holds: true),
                ],
                screenCorners: screen,
                bodyCorners: Corners(topLeft: 18 * u, topRight: 80 * u, bottomRight: 80 * u, bottomLeft: 18 * u),
                hinge: .spine(width: 9 * u)
            )
        case .foldableInner:
            // Measured from the inner display (669 by 951 points, as its pixels lie): even
            // bezels, the fold across the middle, volume on the left and the side button on top.
            let u = width / 669
            return DeviceShape(
                family: family, insets: .uniform(17 * u), screenCornerRadius: 55 * u, bodyCornerRadius: 72 * u,
                bandWidth: 3 * u, cutout: .none, homeButtonDiameter: nil,
                buttons: [
                    SideButton(edge: .left, center: 147 * u, length: 66 * u, control: .button(.volumeUp)),
                    SideButton(edge: .left, center: 221 * u, length: 66 * u, control: .button(.volumeDown)),
                    SideButton(edge: .top, center: 252 * u, length: 113 * u, control: .button(.lock), holds: true),
                ],
                hinge: .crease
            )
        case .screenOnly:
            return .screenOnly(cornerRadius: width * 0.06)
        }
    }

    /// The Digital Crown above the side button on the right edge, and on an Ultra the Action
    /// button on the left. Pressing the crown is Home. Each can be held.
    private static func watchButtons(screenHeight: CGFloat, insets: Insets, unit u: CGFloat, actionButton: Bool) -> [SideButton] {
        let body = screenHeight + insets.top + insets.bottom
        var buttons = [
            SideButton(edge: .right, center: body * 0.30, length: body * 0.17, control: .button(.home), depth: 10 * u, holds: true),
            SideButton(edge: .right, center: body * 0.62, length: body * 0.24, control: .button(.side), holds: true),
        ]
        if actionButton {
            buttons.append(SideButton(edge: .left, center: body * 0.33, length: body * 0.17, control: .button(.action), holds: true))
        }
        return buttons
    }

    /// Ring/silent (or Action) and volume on the left, the side button on the right.
    /// Positions are fractions of the body height.
    private static func phoneButtons(screenHeight: CGFloat, insets: CGFloat, side: (CGFloat, CGFloat)) -> [SideButton] {
        let body = screenHeight + insets
        return [
            SideButton(edge: .left, center: body * 0.20, length: body * 0.038, control: .action(.toggleMute)),
            SideButton(edge: .left, center: body * 0.285, length: body * 0.068, control: .button(.volumeUp)),
            SideButton(edge: .left, center: body * 0.37, length: body * 0.068, control: .button(.volumeDown)),
            SideButton(edge: .right, center: body * side.0, length: body * side.1, control: .button(.lock), holds: true),
        ]
    }

    /// The top button near the right corner, volume on the right edge near the top.
    private static func tabletButtons(screenWidth: CGFloat, insets: Insets, unit u: CGFloat) -> [SideButton] {
        let bodyWidth = screenWidth + insets.left + insets.right
        return [
            SideButton(edge: .top, center: bodyWidth - 120 * u, length: 70 * u, control: .button(.lock), holds: true),
            SideButton(edge: .right, center: 150 * u, length: 64 * u, control: .button(.volumeUp)),
            SideButton(edge: .right, center: 230 * u, length: 64 * u, control: .button(.volumeDown)),
        ]
    }
}
