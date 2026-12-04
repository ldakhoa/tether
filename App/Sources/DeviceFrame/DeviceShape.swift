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
    var margin: CGFloat { hasFrame ? Self.buttonDepth + 1 : 0 }

    static func screenOnly(cornerRadius: CGFloat) -> DeviceShape {
        DeviceShape(
            family: .screenOnly, insets: .zero, screenCornerRadius: cornerRadius, bodyCornerRadius: cornerRadius,
            bandWidth: 0, cutout: .none, homeButtonDiameter: nil, buttons: []
        )
    }

    /// The same screen without the body around it.
    var withoutFrame: DeviceShape { .screenOnly(cornerRadius: screenCornerRadius) }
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

    static let rules: [Rule] = [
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
    ]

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
        case .screenOnly:
            return .screenOnly(cornerRadius: width * 0.06)
        }
    }

    /// Ring/silent (or Action) and volume on the left, the side button on the right.
    /// Positions are fractions of the body height.
    private static func phoneButtons(screenHeight: CGFloat, insets: CGFloat, side: (CGFloat, CGFloat)) -> [SideButton] {
        let body = screenHeight + insets
        return [
            SideButton(edge: .left, center: body * 0.20, length: body * 0.038, control: .action(.toggleMute)),
            SideButton(edge: .left, center: body * 0.285, length: body * 0.068, control: .button(.volumeUp)),
            SideButton(edge: .left, center: body * 0.37, length: body * 0.068, control: .button(.volumeDown)),
            SideButton(edge: .right, center: body * side.0, length: body * side.1, control: .button(.lock)),
        ]
    }

    /// The top button near the right corner, volume on the right edge near the top.
    private static func tabletButtons(screenWidth: CGFloat, insets: Insets, unit u: CGFloat) -> [SideButton] {
        let bodyWidth = screenWidth + insets.left + insets.right
        return [
            SideButton(edge: .top, center: bodyWidth - 120 * u, length: 70 * u, control: .button(.lock)),
            SideButton(edge: .right, center: 150 * u, length: 64 * u, control: .button(.volumeUp)),
            SideButton(edge: .right, center: 230 * u, length: 64 * u, control: .button(.volumeDown)),
        ]
    }
}
