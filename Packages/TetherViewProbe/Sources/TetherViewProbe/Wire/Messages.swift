import CoreGraphics
import Foundation

/// The protocol versions this client speaks.
public enum ViewProbeProtocol {
    public static let supportedVersions: ClosedRange<Int> = 1...1
}

/// A JSON value for request parameters.
enum ProbeJSON: Sendable, Equatable, Encodable {
    case int(Int64)
    case string(String)
    case bool(Bool)
    case object([String: ProbeJSON])

    func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        switch self {
        case .int(let value): try container.encode(value)
        case .string(let value): try container.encode(value)
        case .bool(let value): try container.encode(value)
        case .object(let value): try container.encode(value)
        }
    }
}

struct ProbeRequest: Encodable {
    var id: UInt64
    var method: String
    var params: [String: ProbeJSON]

    func frame() throws -> ProbeFrame {
        let encoder = JSONEncoder()
        encoder.outputFormatting = .sortedKeys
        return ProbeFrame(json: try encoder.encode(self))
    }
}

/// An error the probe sent.
struct ProbeWireError: Decodable, Sendable, Equatable {
    var code: String
    var message: String
    var supported: WireRange?
}

struct WireRange: Codable, Sendable, Equatable {
    var min: Int
    var max: Int

    var range: ClosedRange<Int> { Swift.min(min, max)...Swift.max(min, max) }
}

/// A response frame: its id, and either an error or a result still to be decoded by type.
struct ProbeResponse: Sendable {
    var id: UInt64
    var error: ProbeWireError?
    var json: Data
    var attachment: Data

    private struct Header: Decodable {
        var id: UInt64
        var error: ProbeWireError?
    }

    private struct Envelope<Result: Decodable>: Decodable {
        var result: Result
    }

    init(frame: ProbeFrame) throws {
        let header: Header
        do {
            header = try JSONDecoder().decode(Header.self, from: frame.json)
        } catch {
            throw ViewProbeError.malformedResponse("a message without an id: \(error.localizedDescription)")
        }
        id = header.id
        self.error = header.error
        json = frame.json
        attachment = frame.attachment
    }

    func result<Result: Decodable>(_ type: Result.Type) throws -> Result {
        do {
            return try JSONDecoder().decode(Envelope<Result>.self, from: json).result
        } catch {
            throw ViewProbeError.malformedResponse("\(Result.self): \(Self.describe(error))")
        }
    }

    static func describe(_ error: any Error) -> String {
        guard let error = error as? DecodingError else { return error.localizedDescription }
        switch error {
        case .keyNotFound(let key, let context):
            return "missing \(key.stringValue) at \(context.codingPath.map(\.stringValue).joined(separator: "."))"
        case .typeMismatch(_, let context), .valueNotFound(_, let context), .dataCorrupted(let context):
            return "\(context.debugDescription) at \(context.codingPath.map(\.stringValue).joined(separator: "."))"
        @unknown default:
            return error.localizedDescription
        }
    }
}

// MARK: Results

struct WireScreen: Decodable, Sendable {
    var width: Double?
    var height: Double?
    var scale: Double?
}

/// The hello result, and also the shape of `<pid>.json` beside the socket (which has `protocol`
/// as a range and `startedAt`, and no state).
struct WireHello: Decodable, Sendable {
    var typingOnly: Bool?
    var `protocol`: Int?
    var supported: WireRange?
    var processID: Int32
    var bundleIdentifier: String
    var name: String?
    var version: String?
    var simulatorUDID: String?
    var osVersion: String?
    var deviceModel: String?
    var state: String?
    var screen: WireScreen?
}

struct WireInfoFile: Decodable, Sendable {
    var `protocol`: WireRange?
    var processID: Int32
    var bundleIdentifier: String
    var name: String?
    var version: String?
    var simulatorUDID: String?
    var osVersion: String?
    var deviceModel: String?
    var startedAt: Double?
}

struct WireReference: Decodable, Sendable {
    var id: UInt64
    var className: String
    var displayName: String?

    var model: ViewProbeObjectReference { ViewProbeObjectReference(id: id, className: className, displayName: displayName) }
}

struct WireWindow: Decodable, Sendable {
    var isKey: Bool?
    var level: Double?
    var sceneState: String?
    var sceneTitle: String?
}

struct WireAccessibilityElement: Decodable, Sendable {
    var id: UInt64
    var className: String
    var label: String?
    var identifier: String?
    var traits: UInt64?
    var frame: [Double?]?
}

struct WireNode: Decodable, Sendable {
    var id: UInt64
    var layerID: UInt64?
    var kind: String?
    var className: String
    var classChain: [String]?
    var displayName: String?
    var frame: [Double?]
    var bounds: [Double?]?
    var transform: [Double?]?
    var hidden: Bool?
    var alpha: Double?
    var clipsToBounds: Bool?
    var backgroundColor: [Double?]?
    var viewController: WireReference?
    var text: String?
    var placeholder: String?
    var accessibilityIdentifier: String?
    var accessibilityLabel: String?
    var swiftUI: String?
    var secureTextEntry: Bool?
    var window: WireWindow?
    var accessibilityElements: [WireAccessibilityElement]?
    var children: [WireNode]?

    var model: ViewProbeNode {
        ViewProbeNode(
            id: id, layerID: layerID ?? id, kind: kind.flatMap(ViewProbeNode.Kind.init(rawValue:)) ?? .view,
            className: className, classChain: classChain ?? [], displayName: displayName, frame: Wire.rect(frame),
            bounds: bounds.map(Wire.rect), transform: transform.map(Wire.transform), isHidden: hidden ?? false,
            alpha: alpha ?? 1, clipsToBounds: clipsToBounds ?? false, backgroundColor: backgroundColor.flatMap(Wire.color),
            viewController: viewController?.model, text: text, placeholder: placeholder,
            accessibilityIdentifier: accessibilityIdentifier, accessibilityLabel: accessibilityLabel,
            swiftUIRole: swiftUI.flatMap(ViewProbeNode.SwiftUIRole.init(rawValue:)), isSecureTextEntry: secureTextEntry ?? false,
            window: window.map {
                ViewProbeNode.WindowInfo(isKey: $0.isKey ?? false, level: $0.level ?? 0, sceneState: $0.sceneState, sceneTitle: $0.sceneTitle)
            },
            accessibilityElements: (accessibilityElements ?? []).map {
                ViewProbeNode.AccessibilityElement(
                    id: $0.id, className: $0.className, label: $0.label, identifier: $0.identifier, traits: $0.traits ?? 0,
                    screenFrame: Wire.rect($0.frame ?? []))
            },
            children: (children ?? []).map(\.model))
    }
}

struct WireHierarchy: Decodable, Sendable {
    var windows: [WireNode]
    var nodeCount: Int?
    var truncated: Bool?
    var state: String?
    var screen: WireScreen?
}

struct WireImage: Decodable, Sendable {
    var format: String?
    var width: Int
    var height: Int
    var scale: Double?
    /// True when a `layerImage` asked for with `sublayers` drew them; absent otherwise, and from
    /// probes that do not know the flag.
    var sublayers: Bool?
}

struct WireProperty: Decodable, Sendable {
    var key: String
    var title: String
    var value: ViewProbeValue

    private enum Keys: String, CodingKey { case key, title, type, value, raw }

    init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: Keys.self)
        key = try container.decode(String.self, forKey: .key)
        title = try container.decodeIfPresent(String.self, forKey: .title) ?? key
        let type = try container.decode(String.self, forKey: .type)
        if try container.decodeNil(forKey: .value) {
            value = .none
            return
        }
        func numbers() throws -> [Double?] { try container.decode([Double?].self, forKey: .value) }
        switch type {
        case "bool": value = .bool(try container.decode(Bool.self, forKey: .value))
        case "number": value = .number(try container.decode(Double.self, forKey: .value))
        case "string": value = .string(try container.decode(String.self, forKey: .value))
        case "color": value = Wire.color(try numbers()).map(ViewProbeValue.color) ?? .none
        case "point":
            let n = try numbers()
            value = .point(CGPoint(x: Wire.at(n, 0), y: Wire.at(n, 1)))
        case "size":
            let n = try numbers()
            value = .size(CGSize(width: Wire.at(n, 0), height: Wire.at(n, 1)))
        case "rect": value = .rect(Wire.rect(try numbers()))
        case "insets":
            let n = try numbers()
            value = .insets(top: Wire.at(n, 0), left: Wire.at(n, 1), bottom: Wire.at(n, 2), right: Wire.at(n, 3))
        case "enum":
            value = .enumeration(
                name: try container.decode(String.self, forKey: .value),
                rawValue: try container.decodeIfPresent(Int.self, forKey: .raw) ?? 0)
        case "font":
            struct Font: Decodable {
                var name: String
                var pointSize: Double?
            }
            let font = try container.decode(Font.self, forKey: .value)
            value = .font(name: font.name, pointSize: font.pointSize ?? 0)
        case "transform": value = .transform(Wire.transform(try numbers()))
        case "object": value = .object(try container.decode(WireReference.self, forKey: .value).model)
        case "objects": value = .objects(try container.decode([WireReference].self, forKey: .value).map(\.model))
        default: value = .other("\(type) value")
        }
    }
}

struct WireGroup: Decodable, Sendable {
    var title: String
    var properties: [WireProperty]
}

struct WireLayoutItem: Decodable, Sendable {
    var kind: String?
    var id: UInt64
    var className: String
    var displayName: String?
    var accessibilityIdentifier: String?
    var identifier: String?
    var owningViewID: UInt64?
    var owningViewClassName: String?

    var model: ViewProbeLayoutItem {
        ViewProbeLayoutItem(
            kind: kind.flatMap(ViewProbeLayoutItem.Kind.init(rawValue:)) ?? .other, id: id, className: className,
            displayName: displayName, accessibilityIdentifier: accessibilityIdentifier, identifier: identifier,
            owningViewID: owningViewID, owningViewClassName: owningViewClassName)
    }
}

struct WireConstraint: Decodable, Sendable {
    var id: UInt64
    var className: String?
    var firstItem: WireLayoutItem?
    var firstAttribute: String
    var relation: String
    var secondItem: WireLayoutItem?
    var secondAttribute: String
    var multiplier: Double?
    var constant: Double?
    var priority: Float?
    var active: Bool?
    var identifier: String?
    var axes: [String]?
    var affectsLayout: Bool?

    var model: ViewProbeConstraint {
        ViewProbeConstraint(
            id: id, className: className ?? "NSLayoutConstraint", firstItem: firstItem?.model,
            firstAttribute: ViewProbeLayoutAttribute(rawValue: firstAttribute) ?? .notAnAttribute,
            relation: ViewProbeConstraint.Relation(rawValue: relation) ?? .equal, secondItem: secondItem?.model,
            secondAttribute: ViewProbeLayoutAttribute(rawValue: secondAttribute) ?? .notAnAttribute,
            multiplier: multiplier ?? 1, constant: constant ?? 0, priority: priority ?? 1000, isActive: active ?? true,
            identifier: identifier, axes: (axes ?? []).compactMap(ViewProbeAxis.init(rawValue:)),
            affectsLayout: affectsLayout ?? true)
    }
}

struct WireAxisPriorities: Decodable, Sendable {
    var horizontal: Float
    var vertical: Float

    var model: ViewProbeAxisPriorities { ViewProbeAxisPriorities(horizontal: horizontal, vertical: vertical) }
}

struct WireLayout: Decodable, Sendable {
    var translatesAutoresizingMaskIntoConstraints: Bool
    var autoresizingMask: UInt?
    var hasAmbiguousLayout: Bool?
    var intrinsicContentSize: [Double?]?
    var contentHugging: WireAxisPriorities
    var compressionResistance: WireAxisPriorities
    var alignmentRectInsets: [Double?]?
    var constraints: [WireConstraint]?

    var model: ViewProbeLayout {
        let intrinsic = intrinsicContentSize ?? []
        return ViewProbeLayout(
            translatesAutoresizingMaskIntoConstraints: translatesAutoresizingMaskIntoConstraints,
            autoresizingMask: autoresizingMask ?? 0, hasAmbiguousLayout: hasAmbiguousLayout ?? false,
            intrinsicWidth: intrinsic.count > 0 ? intrinsic[0] : nil, intrinsicHeight: intrinsic.count > 1 ? intrinsic[1] : nil,
            contentHugging: contentHugging.model, compressionResistance: compressionResistance.model,
            alignmentRectInsets: (alignmentRectInsets ?? [0, 0, 0, 0]).map { $0 ?? 0 },
            constraints: (constraints ?? []).map(\.model))
    }
}

struct WireDetails: Decodable, Sendable {
    var id: UInt64
    var layerID: UInt64?
    var kind: String?
    var className: String
    var classChain: [String]?
    var displayName: String?
    var superviewID: UInt64?
    var superlayerID: UInt64?
    var groups: [WireGroup]
    var layout: WireLayout?

    var model: ViewProbeDetails {
        ViewProbeDetails(
            id: id, layerID: layerID, kind: kind.flatMap(ViewProbeNode.Kind.init(rawValue:)) ?? .view, className: className,
            classChain: classChain ?? [], displayName: displayName, superviewID: superviewID, superlayerID: superlayerID,
            groups: groups.map { ViewProbePropertyGroup(title: $0.title, properties: $0.properties.map { ViewProbeProperty(key: $0.key, title: $0.title, value: $0.value) }) },
            layout: layout?.model)
    }
}

/// Conversions from the probe's JSON arrays. Nulls (the probe's NaN and infinities) read as 0.
enum Wire {
    static func at(_ values: [Double?], _ index: Int) -> Double {
        index < values.count ? values[index] ?? 0 : 0
    }

    static func rect(_ values: [Double?]) -> CGRect {
        CGRect(x: at(values, 0), y: at(values, 1), width: at(values, 2), height: at(values, 3))
    }

    static func color(_ values: [Double?]) -> ViewProbeColor? {
        guard values.count == 4 else { return nil }
        return ViewProbeColor(red: at(values, 0), green: at(values, 1), blue: at(values, 2), alpha: at(values, 3))
    }

    static func transform(_ values: [Double?]) -> ViewProbeTransform {
        ViewProbeTransform(matrix: values.map { $0 ?? 0 })
    }

    static func state(_ name: String?) -> ViewProbeApp.State {
        name.flatMap(ViewProbeApp.State.init(rawValue:)) ?? .unknown
    }
}
