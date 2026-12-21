import CoreGraphics
import Foundation
import TetherCore

struct AndroidRegionSize: Sendable {
    private let cover: CGSize
    private let innerOverride: CGSize?
    var showingCover: Bool

    init?(spec: AndroidFoldableSpec, probe: String, currentSize: CGSize) {
        guard let cover = spec.regionCoverSize, spec.deviceStateIDs.isEmpty else { return nil }
        self.cover = cover
        showingCover = currentSize == cover
        innerOverride = !showingCover && probe.contains("Override size:") ? currentSize : nil
    }

    mutating func command(showCover: Bool) -> String? {
        guard showingCover != showCover else { return nil }
        showingCover = showCover
        guard let size = showCover ? cover : innerOverride else { return "wm size reset" }
        return "wm size \(Int(size.width))x\(Int(size.height))"
    }
}

/// Describes how a foldable Android device (emulator AVD or physical device) folds and maps its
/// cover and inner screens.
public struct AndroidFoldableSpec: Sendable, Hashable {
    public enum DisplayLayout: Sendable, Hashable {
        /// Two hardware displays: display 0 is the inner folding screen, display 1 is the cover
        /// screen (e.g. Pixel Fold and Pixel 9 Pro Fold on Android 14+).
        case dualDisplay(innerSize: CGSize, innerDensity: Int, coverSize: CGSize, coverDensity: Int)
        /// One display whose cover mode crops to a sub-region (`hw.displayRegion.0.1.*`, e.g.
        /// 7.6" Book Foldable and 6.7" Flip Foldable AVDs).
        case displayRegion(fullSize: CGSize, density: Int, coverRegion: CGRect)
        /// A physical foldable whose display geometry is read live from Android as it folds.
        case dynamicPhysical
    }

    public var axis: FoldAxis
    public var layout: DisplayLayout
    /// Hinge angle at or below which Android considers the device closed (cover screen active).
    public var closedMaxAngle: Double
    /// Hinge angle at or above which Android considers the device fully open (flat).
    public var openMinAngle: Double
    /// Device state identifiers reported by `cmd device_state print-states`, if known.
    public var deviceStateIDs: [DevicePosture: Int]
    /// Whether the AVD reports a hinge sensor. Some foldable profiles report 0° at all times.
    public var hasHingeSensor: Bool

    public init(
        axis: FoldAxis,
        layout: DisplayLayout,
        closedMaxAngle: Double = 30,
        openMinAngle: Double = 150,
        deviceStateIDs: [DevicePosture: Int] = [:],
        hasHingeSensor: Bool = true
    ) {
        self.axis = axis
        self.layout = layout
        self.closedMaxAngle = closedMaxAngle
        self.openMinAngle = openMinAngle
        self.deviceStateIDs = deviceStateIDs
        self.hasHingeSensor = hasHingeSensor
    }

    public var formFactor: DeviceFormFactor {
        axis == .horizontal ? .flip : .foldable
    }

    var regionCoverSize: CGSize? {
        guard case .displayRegion(_, _, let cover) = layout else { return nil }
        return cover.size
    }

    /// Tether switches this emulator between the inner and cover sizes through Android.
    var usesDisplaySizeForPosture: Bool {
        !hasHingeSensor && regionCoverSize != nil && deviceStateIDs.isEmpty
    }

    func isCoverSize(_ size: CGSize, scale: Double) -> Bool {
        if usesDisplaySizeForPosture { return size == regionCoverSize }
        if case .displayRegion(let full, _, let cover) = layout, cover.size != full {
            let distanceToCover = abs(size.width - cover.width) + abs(size.height - cover.height)
            let distanceToInner = abs(size.width - full.width) + abs(size.height - full.height)
            return distanceToCover < distanceToInner
        }
        return axis == .vertical ? min(size.width, size.height) / scale < 520 : max(size.width, size.height) / scale < 550
    }

    /// Classifies an angle in degrees according to this foldable's posture bands.
    public func posture(forAngle degrees: Double) -> DevicePosture {
        if degrees <= closedMaxAngle { return .closed }
        if degrees >= openMinAngle { return .open }
        return .halfOpen
    }

    /// True when the cover screen is lit at `degrees` (or for `posture`).
    public func showsCover(atAngle degrees: Double) -> Bool {
        degrees <= closedMaxAngle
    }

    /// Parses foldable hardware properties from an AVD `config.ini` dictionary. Returns nil if the
    /// AVD is not a foldable device.
    public static func fromAVDConfig(_ config: [String: String]) -> AndroidFoldableSpec? {
        let hingeCount = config["hw.sensor.hinge.count"].flatMap(Int.init) ?? 0
        let hasHingeSensor = config["hw.sensor.hinge"].map { $0.lowercased() == "yes" } ?? (hingeCount > 0)
        let regionW = config["hw.displayRegion.0.1.width"].flatMap(Double.init) ?? 0
        let regionH = config["hw.displayRegion.0.1.height"].flatMap(Double.init) ?? 0
        let display1W = config["hw.display1.width"].flatMap(Double.init) ?? 0
        let display1H = config["hw.display1.height"].flatMap(Double.init) ?? 0
        let deviceName = (config["hw.device.name"] ?? "").lowercased()

        let looksFoldable = hasHingeSensor || (regionW > 0 && regionH > 0)
            || deviceName.contains("fold") || deviceName.contains("flip")
        guard looksFoldable else { return nil }

        let axis: FoldAxis
        // Without a hinge sensor the hinge type is only the default (0) and says nothing.
        if hasHingeSensor, let hingeType = config["hw.sensor.hinge.type"].flatMap(Int.init) {
            // Android hardware-properties.ini: 0 = horizontal (clamshell/flip), 1 = vertical (book).
            axis = hingeType == 0 ? .horizontal : .vertical
        } else if deviceName.contains("flip") || deviceName.contains("6.7in") || deviceName.contains("clamshell") {
            axis = .horizontal
        } else {
            axis = .vertical
        }

        let lcdW = config["hw.lcd.width"].flatMap(Double.init) ?? 2076
        let lcdH = config["hw.lcd.height"].flatMap(Double.init) ?? 2152
        let lcdDensity = config["hw.lcd.density"].flatMap(Int.init) ?? 420

        let layout: DisplayLayout
        if display1W > 0 && display1H > 0 {
            let coverDensity = config["hw.display1.density"].flatMap(Int.init) ?? lcdDensity
            layout = .dualDisplay(
                innerSize: CGSize(width: lcdW, height: lcdH),
                innerDensity: lcdDensity,
                coverSize: CGSize(width: display1W, height: display1H),
                coverDensity: coverDensity
            )
        } else if regionW > 0 && regionH > 0 {
            let xOffset = max(0, config["hw.displayRegion.0.1.xOffset"].flatMap(Double.init) ?? 0)
            let yOffset = max(0, config["hw.displayRegion.0.1.yOffset"].flatMap(Double.init) ?? 0)
            layout = .displayRegion(
                fullSize: CGSize(width: lcdW, height: lcdH),
                density: lcdDensity,
                coverRegion: CGRect(x: xOffset, y: yOffset, width: regionW, height: regionH)
            )
        } else {
            layout = .dynamicPhysical
        }

        var closedMax: Double = 30
        var openMin: Double = 150
        if let definitions = config["hw.sensor.hinge_angles_posture_definitions"],
           let postures = config["hw.sensor.posture_list"]
        {
            let postureIDs = postures.split(separator: ",").compactMap { Int($0.trimmingCharacters(in: .whitespaces)) }
            let ranges = definitions.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }
            for (postureID, rangeText) in zip(postureIDs, ranges) {
                let bounds = rangeText.split(separator: "-").compactMap { Double($0.trimmingCharacters(in: .whitespaces)) }
                guard bounds.count >= 2 else { continue }
                if postureID == 1 { closedMax = bounds[1] }
                if postureID == 3 { openMin = bounds[0] }
            }
        }

        return AndroidFoldableSpec(
            axis: axis,
            layout: layout,
            closedMaxAngle: closedMax,
            openMinAngle: openMin,
            hasHingeSensor: hasHingeSensor
        )
    }

    /// Parses `cmd device_state print-states` (or `dumpsys device_state`) into posture-to-state-ID
    /// mappings. Returns an empty dictionary when the device has no foldable states.
    public static func parseSupportedDeviceStates(_ output: String) -> [DevicePosture: Int] {
        var result: [DevicePosture: Int] = [:]
        // Matches both:
        //   DeviceState{identifier=0, name='CLOSED', ...}
        //   DeviceState{identifier=0, name="CLOSED"}
        let pattern = /DeviceState\{[^}]*identifier=(\d+)[^}]*name=['"]([A-Za-z0-9_ -]+)['"]/
        for match in output.matches(of: pattern) {
            guard let id = Int(match.1) else { continue }
            let name = String(match.2).uppercased()
            if name == "CLOSED" || name == "FOLDED" {
                result[.closed] = id
            } else if name == "HALF_OPENED" || name == "HALF_FOLDED" || name == "TENT" {
                if result[.halfOpen] == nil || name == "HALF_OPENED" { result[.halfOpen] = id }
            } else if name == "OPENED" || name == "OPEN" || name == "UNFOLDED" || name == "FLAT" {
                result[.open] = id
            }
        }
        return result
    }

    /// Parses the current posture from `cmd device_state print-state` or `dumpsys device_state`.
    public static func parseCurrentDeviceState(_ output: String, supported: [DevicePosture: Int] = [:]) -> DevicePosture? {
        if let match = output.firstMatch(of: /DeviceState\{[^}]*identifier=(\d+)[^}]*name=['"]([A-Za-z0-9_ -]+)['"]/) {
            let name = String(match.2).uppercased()
            if name.contains("CLOSED") || name == "FOLDED" { return .closed }
            if name.contains("HALF") || name.contains("TENT") { return .halfOpen }
            if name.contains("OPEN") || name == "FLAT" { return .open }
            if let id = Int(match.1), let mapped = supported.first(where: { $0.value == id })?.key {
                return mapped
            }
        }
        if let match = output.firstMatch(of: /Committed state:\s*.*?identifier=(\d+)/),
           let id = Int(match.1),
           let mapped = supported.first(where: { $0.value == id })?.key
        {
            return mapped
        }
        let trimmed = output.trimmingCharacters(in: .whitespacesAndNewlines)
        if let id = Int(trimmed), let mapped = supported.first(where: { $0.value == id })?.key {
            return mapped
        }
        return nil
    }

    /// Infers an Android device's form factor from system properties, screen metrics, and
    /// foldable states.
    public static func inferFormFactor(
        modelName: String,
        deviceCodeName: String?,
        characteristics: String?,
        screenPixels: CGSize?,
        density: Int?,
        supportedDeviceStates: [DevicePosture: Int],
        hasHingeSensor: Bool
    ) -> DeviceFormFactor {
        let lowerModel = modelName.lowercased()
        let lowerCode = (deviceCodeName ?? "").lowercased()

        // Clamshell / flip foldables.
        if lowerModel.contains("flip") || lowerModel.contains("razr")
            || lowerCode.contains("flip") || ["b2q", "b4q", "b5q", "b6q", "b7q"].contains(lowerCode)
        {
            return .flip
        }
        // Book-style foldables.
        if lowerModel.contains("fold") || lowerModel.contains("open") && lowerModel.contains("oneplus")
            || lowerCode.contains("fold") || ["felix", "comet", "q2q", "q4q", "q5q", "q6q", "q7q"].contains(lowerCode)
            || hasHingeSensor
            || (supportedDeviceStates[.closed] != nil && supportedDeviceStates[.open] != nil)
        {
            return .foldable
        }
        // Tablets.
        if (characteristics ?? "").lowercased().contains("tablet")
            || lowerModel.contains("tablet") || lowerModel.contains("tab ")
            || lowerCode == "pixel_c" || lowerCode == "tangorpro" || lowerCode.contains("tablet")
        {
            return .tablet
        }
        if let pixels = screenPixels, let density, density > 0 {
            let scale = AndroidParsing.scale(density: density)
            let smallestWidthDP = min(pixels.width, pixels.height) / scale
            if smallestWidthDP >= 600 {
                return .tablet
            }
        }
        return .phone
    }
}
