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
            if let tier = device.serviceTier {
                return tier.keep.contains(.siri)
                    ? "Side Button. Click to lock; hold to start Siri if available."
                    : "Side Button. Click to lock. A fleet run turned Siri off until this simulator shuts down."
            }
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
        /// Android phone: slim even bezels, punch-hole camera, power and volume on the right.
        case androidPhone
        /// Android tablet: even bezels, top power button and right volume buttons.
        case androidTablet
        /// Book-style Android foldable closed: left spine, tight hinge corners, right-edge buttons.
        case androidFoldableCover
        /// Book-style Android foldable open: wide inner display with a vertical center crease.
        case androidFoldableInner
        /// Clamshell Android flip phone closed: compact cover display with a top hinge spine.
        case androidFlipCover
        /// Clamshell Android flip phone open: tall display with a horizontal center crease.
        case androidFlipInner

        /// True for any open foldable display that can bend in 3D along its hinge.
        var isOpenFoldable: Bool {
            switch self {
            case .foldableInner, .androidFoldableInner, .androidFlipInner: true
            default: false
            }
        }

        /// True for any closed foldable cover display.
        var isFoldableCover: Bool {
            switch self {
            case .foldableCover, .androidFoldableCover, .androidFlipCover: true
            default: false
            }
        }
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
        /// Closed book foldable: the folded hinge shows as a spine of this width along the body's left edge.
        case spine(width: CGFloat)
        /// Closed flip foldable: the folded hinge shows as a spine of this height along the body's top edge.
        case topSpine(height: CGFloat)
        /// Open horizontal fold (iPhone Duo native, Android flip): runs across `screen.midY`,
        /// marked by short lines in the left and right bezels.
        case crease
        /// Open vertical fold (book-style Android foldables): runs down `screen.midX`, marked by
        /// short lines in the top and bottom bezels.
        case verticalCrease

        var foldAxis: FoldAxis? {
            switch self {
            case .crease: .horizontal
            case .verticalCrease: .vertical
            case .spine, .topSpine: nil
            }
        }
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
        /// A circular front-camera punch-hole centred below the screen's top edge (Android).
        case punchHole(diameter: CGFloat, top: CGFloat)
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
    /// Metal band midtone in sRGB (`0xRRGGBB`), when the model or device colour is known.
    /// Nil uses the neutral default metallic palette.
    var metalRGB: UInt32? = nil
    /// Native display pixels per point when known from the device catalog (e.g. 2 or 3).
    var displayScale: CGFloat? = nil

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
        shape.displayScale = displayScale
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

    private static let catalogByIdentifier: [String: DeviceCatalogEntry] = {
        var map: [String: DeviceCatalogEntry] = [:]
        for entry in DeviceCatalogData.entries {
            for id in entry.identifiers where map[id] == nil {
                map[id] = entry
            }
        }
        return map
    }()

    private static let catalogByNormalizedName: [String: DeviceCatalogEntry] = {
        var map: [String: DeviceCatalogEntry] = [:]
        for entry in DeviceCatalogData.entries {
            let key = normalizeModelName(entry.marketingName)
            if map[key] == nil { map[key] = entry }
        }
        return map
    }()

    /// Normalizes a marketing model name for lookup when no hardware identifier is available.
    static func normalizeModelName(_ name: String) -> String {
        let folded = name
            .replacingOccurrences(of: "ʀ", with: "r")
            .replacingOccurrences(of: "ꜱ", with: "s")
            .lowercased()
        return folded.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }

    /// Looks up exact per-model measurements in the generated catalog, falling back to Xcode's
    /// installed CoreSimulator profiles on this Mac for newer models not yet in the table.
    static func catalogEntry(for device: DeviceDescriptor) -> DeviceCatalogEntry? {
        guard device.platform == .iOS || device.platform == .iPadOS, !isAppleFoldable(device) else {
            return nil
        }
        if let identifier = device.modelIdentifier, let entry = catalogByIdentifier[identifier] {
            return entry
        }
        let normalized = normalizeModelName(device.modelName)
        if let entry = catalogByNormalizedName[normalized] {
            return entry
        }
        return XcodeDeviceProfileFallback.entry(for: device)
    }

    /// Resolves the metal enclosure sRGB colour (`0xRRGGBB`) for `entry` and an optional device
    /// enclosure colour code (Apple numeric or 6-digit hex code). Simulators pass `nil` and get
    /// the model's fixed neutral default.
    static func metalRGB(for entry: DeviceCatalogEntry, enclosureColorCode: String? = nil) -> UInt32 {
        if let raw = enclosureColorCode?.trimmingCharacters(in: .whitespacesAndNewlines), !raw.isEmpty {
            let code = raw.lowercased().hasPrefix("#") ? String(raw.dropFirst()).lowercased() : raw.lowercased()
            if let exact = entry.enclosureColors[code] {
                return exact
            }
            if code.count == 6, let parsed = UInt32(code, radix: 16) {
                return parsed
            }
        }
        return entry.defaultMetalRGB
    }

    static func shape(
        for device: DeviceDescriptor,
        screenSize: CGSize,
        isCover: Bool? = nil,
        enclosureColorCode: String? = nil
    ) -> DeviceShape {
        if isCover == nil, let entry = catalogEntry(for: device) {
            return DeviceShape.fromCatalog(
                entry,
                screenSize: screenSize,
                metalRGB: metalRGB(for: entry, enclosureColorCode: enclosureColorCode)
            )
        }
        let family = family(for: device, screenSize: screenSize, isCover: isCover)
        return DeviceShape.make(family, screenSize: screenSize)
    }

    static func family(for device: DeviceDescriptor, screenSize: CGSize, isCover: Bool? = nil) -> DeviceShape.Family {
        if let isCover {
            if isAndroidFlip(device) { return isCover ? .androidFlipCover : .androidFlipInner }
            if isAndroidBookFoldable(device) { return isCover ? .androidFoldableCover : .androidFoldableInner }
            if isAppleFoldable(device) { return isCover ? .foldableCover : .foldableInner }
        }
        return rules.first { $0.matches(device, screenSize) }?.family ?? .generic
    }

    /// The family to draw in a device list, where no screen has been measured: the model's
    /// identifier and name decide alone. A foldable is its closed shape.
    static func listFamily(for device: DeviceDescriptor) -> DeviceShape.Family {
        // Taller than 2:1, so the screen's shape never argues for a Home button, and tiny enough
        // that foldable cover rules win.
        family(for: device, screenSize: CGSize(width: 1, height: 3))
    }

    static let rules: [Rule] = [
        // iPhone Duo folds: closed it shows the cover display, open the larger inner display. Both
        // screens are nearly 4:3, so it must come before the Home-button rule.
        Rule(family: .foldableInner) { device, size in isAppleFoldable(device) && min(size.width, size.height) >= innerDisplayMinimumWidth },
        Rule(family: .foldableCover) { device, _ in isAppleFoldable(device) },
        // Android clamshell / flip foldables: tall when open, square/compact on the cover display.
        Rule(family: .androidFlipInner) { device, size in
            isAndroidFlip(device) && max(size.width, size.height) >= 500 && aspect(size) >= 1.6
        },
        Rule(family: .androidFlipCover) { device, _ in isAndroidFlip(device) },
        // Android book-style foldables: wide/nearly-square inner screen, narrow phone cover screen.
        Rule(family: .androidFoldableInner) { device, size in
            isAndroidBookFoldable(device) && (min(size.width, size.height) >= innerDisplayMinimumWidth || aspect(size) < 1.55)
        },
        Rule(family: .androidFoldableCover) { device, _ in isAndroidBookFoldable(device) },
        // Android tablets and phones.
        Rule(family: .androidTablet) { device, size in isAndroidTablet(device, screenSize: size) },
        Rule(family: .androidPhone) { device, _ in device.platform == .android },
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

    /// True for Xcode's iPhone Duo foldable simulator (which uses Xcode's 3D Duo model and
    /// quarter-turn inner display layout).
    static func isAppleFoldable(_ device: DeviceDescriptor) -> Bool {
        guard device.platform == .iOS else { return false }
        if let identifier = device.modelIdentifier, identifier == "iPhone19,4" { return true }
        return nameContains(device, ["iPhone Duo"])
    }

    static func isAndroidFlip(_ device: DeviceDescriptor) -> Bool {
        guard device.platform == .android else { return false }
        if device.formFactor == .flip { return true }
        if device.formFactor != nil { return false }
        let id = (device.modelIdentifier ?? "").lowercased()
        return nameContains(device, ["flip", "razr", "6.7in", "clamshell"])
            || id.contains("flip") || id.contains("6.7in")
            || ["b2q", "b4q", "b5q", "b6q", "b7q"].contains(id)
    }

    static func isAndroidBookFoldable(_ device: DeviceDescriptor) -> Bool {
        guard device.platform == .android, !isAndroidFlip(device) else { return false }
        if device.formFactor == .foldable { return true }
        if device.formFactor != nil { return false }
        let id = (device.modelIdentifier ?? "").lowercased()
        return nameContains(device, ["fold"]) || id.contains("fold")
            || ["felix", "comet", "q2q", "q4q", "q5q", "q6q", "q7q"].contains(id)
    }

    static func isAndroidTablet(_ device: DeviceDescriptor, screenSize: CGSize) -> Bool {
        guard device.platform == .android, !isAndroidBookFoldable(device), !isAndroidFlip(device) else { return false }
        if device.formFactor == .tablet { return true }
        if device.formFactor == .phone { return false }
        let id = (device.modelIdentifier ?? "").lowercased()
        if nameContains(device, ["tablet", "tab ", "pixel c"]) || id == "pixel_c" || id == "tangorpro" || id.contains("tablet") {
            return true
        }
        return min(screenSize.width, screenSize.height) >= 600
    }

    static func isFoldable(_ device: DeviceDescriptor) -> Bool {
        isAppleFoldable(device) || isAndroidBookFoldable(device) || isAndroidFlip(device)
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
    /// Builds a shape from an exact per-model catalog entry, scaling proportionally when the
    /// active display size differs from the model's default point size (e.g. Display Zoom).
    static func fromCatalog(_ entry: DeviceCatalogEntry, screenSize: CGSize, metalRGB: UInt32? = nil) -> DeviceShape {
        let nativeW = min(entry.pointSize.width, entry.pointSize.height)
        let nativeH = max(entry.pointSize.width, entry.pointSize.height)
        let actualW = min(screenSize.width, screenSize.height)
        let actualH = max(screenSize.width, screenSize.height)
        let u = (nativeW > 0 && actualW > 0) ? actualW / nativeW : 1
        let insets = Insets(
            top: entry.insetTop * u,
            left: entry.insetLeft * u,
            bottom: entry.insetBottom * u,
            right: entry.insetRight * u
        )
        let nativeBodyW = nativeW + entry.insetLeft + entry.insetRight
        let nativeBodyH = nativeH + entry.insetTop + entry.insetBottom
        let actualBodyW = actualW + insets.left + insets.right
        let actualBodyH = actualH + insets.top + insets.bottom
        let scaleX = nativeBodyW > 0 ? actualBodyW / nativeBodyW : u
        let scaleY = nativeBodyH > 0 ? actualBodyH / nativeBodyH : u

        let cutout: Cutout = switch entry.cutout {
        case .none: .none
        case .island(let w, let h, let top): .island(size: CGSize(width: w * u, height: h * u), top: top * u)
        case .notch(let w, let h): .notch(size: CGSize(width: w * u, height: h * u))
        }

        let buttons: [SideButton] = entry.buttons.map { b in
            let edge: Edge = switch b.edge {
            case .left: .left
            case .right: .right
            case .top: .top
            }
            let control: FrameControl = switch b.control {
            case .mute: .action(.toggleMute)
            case .volumeUp: .button(.volumeUp)
            case .volumeDown: .button(.volumeDown)
            case .lock: .button(.lock)
            }
            let axisScale = edge == .top ? scaleX : scaleY
            return SideButton(
                edge: edge,
                center: b.center * axisScale,
                length: b.length * u,
                control: control,
                holds: b.holds
            )
        }

        return DeviceShape(
            family: entry.family,
            insets: insets,
            screenCornerRadius: entry.screenCornerRadius * u,
            bodyCornerRadius: entry.bodyCornerRadius * u,
            bandWidth: entry.bandWidth * u,
            cutout: cutout,
            homeButtonDiameter: entry.homeButtonDiameter.map { $0 * u },
            buttons: buttons,
            metalRGB: metalRGB ?? entry.defaultMetalRGB,
            displayScale: entry.scale
        )
    }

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
        case .androidPhone:
            let u = width / 412
            let insets = Insets.uniform(15 * u)
            return DeviceShape(
                family: family, insets: insets, screenCornerRadius: 42 * u, bodyCornerRadius: 56 * u,
                bandWidth: 3.5 * u, cutout: .punchHole(diameter: 18 * u, top: 13 * u),
                homeButtonDiameter: nil,
                buttons: androidRightButtons(screenHeight: screenSize.height, insets: insets)
            )
        case .androidTablet:
            let u = width / 800
            let insets = Insets.uniform(28 * u)
            return DeviceShape(
                family: family, insets: insets, screenCornerRadius: 18 * u, bodyCornerRadius: 46 * u,
                bandWidth: 3.5 * u, cutout: .none, homeButtonDiameter: nil,
                buttons: tabletButtons(screenWidth: screenSize.width, insets: insets, unit: u)
            )
        case .androidFoldableCover:
            let u = width / 412
            let insets = Insets(top: 14 * u, left: 24 * u, bottom: 14 * u, right: 16 * u)
            let screen = Corners(topLeft: 10 * u, topRight: 44 * u, bottomRight: 44 * u, bottomLeft: 10 * u)
            return DeviceShape(
                family: family, insets: insets, screenCornerRadius: 44 * u, bodyCornerRadius: 58 * u,
                bandWidth: 3 * u, cutout: .punchHole(diameter: 17 * u, top: 12 * u),
                homeButtonDiameter: nil,
                buttons: androidRightButtons(screenHeight: screenSize.height, insets: insets),
                screenCorners: screen,
                bodyCorners: Corners(topLeft: 18 * u, topRight: 58 * u, bottomRight: 58 * u, bottomLeft: 18 * u),
                hinge: .spine(width: 8 * u)
            )
        case .androidFoldableInner:
            let u = width / 790
            let insets = Insets.uniform(20 * u)
            return DeviceShape(
                family: family, insets: insets, screenCornerRadius: 26 * u, bodyCornerRadius: 46 * u,
                bandWidth: 3.5 * u, cutout: .none, homeButtonDiameter: nil,
                buttons: androidRightButtons(screenHeight: screenSize.height, insets: insets),
                hinge: .verticalCrease
            )
        case .androidFlipCover:
            let u = width / 400
            let insets = Insets(top: 24 * u, left: 15 * u, bottom: 15 * u, right: 15 * u)
            let screen = Corners(topLeft: 10 * u, topRight: 10 * u, bottomRight: 38 * u, bottomLeft: 38 * u)
            return DeviceShape(
                family: family, insets: insets, screenCornerRadius: 38 * u, bodyCornerRadius: 52 * u,
                bandWidth: 3 * u, cutout: .none, homeButtonDiameter: nil,
                buttons: androidRightButtons(screenHeight: screenSize.height, insets: insets),
                screenCorners: screen,
                bodyCorners: Corners(topLeft: 18 * u, topRight: 18 * u, bottomRight: 52 * u, bottomLeft: 52 * u),
                hinge: .topSpine(height: 8 * u)
            )
        case .androidFlipInner:
            let u = width / 412
            let insets = Insets.uniform(15 * u)
            return DeviceShape(
                family: family, insets: insets, screenCornerRadius: 40 * u, bodyCornerRadius: 54 * u,
                bandWidth: 3.5 * u, cutout: .punchHole(diameter: 18 * u, top: 12 * u),
                homeButtonDiameter: nil,
                buttons: androidRightButtons(screenHeight: screenSize.height, insets: insets),
                hinge: .crease
            )
        case .screenOnly:
            return .screenOnly(cornerRadius: width * 0.06)
        }
    }

    /// Power and volume buttons on the right edge, as on modern Android phones and foldables.
    private static func androidRightButtons(screenHeight: CGFloat, insets: Insets) -> [SideButton] {
        let body = screenHeight + insets.top + insets.bottom
        return [
            SideButton(edge: .right, center: body * 0.27, length: body * 0.068, control: .button(.volumeUp)),
            SideButton(edge: .right, center: body * 0.355, length: body * 0.068, control: .button(.volumeDown)),
            SideButton(edge: .right, center: body * 0.48, length: body * 0.085, control: .button(.lock), holds: true),
        ]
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
