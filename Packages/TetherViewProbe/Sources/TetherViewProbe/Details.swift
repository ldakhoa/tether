import CoreGraphics
import Foundation

/// A property value as the probe typed it.
public indirect enum ViewProbeValue: Sendable, Equatable {
    case none
    case bool(Bool)
    case number(Double)
    case string(String)
    case color(ViewProbeColor)
    case point(CGPoint)
    case size(CGSize)
    case rect(CGRect)
    /// top, left, bottom, right.
    case insets(top: Double, left: Double, bottom: Double, right: Double)
    /// An enum case by name, e.g. "scaleAspectFit", with its raw value.
    case enumeration(name: String, rawValue: Int)
    case font(name: String, pointSize: Double)
    case transform(ViewProbeTransform)
    case object(ViewProbeObjectReference)
    case objects([ViewProbeObjectReference])
    /// A type this client does not know, as text.
    case other(String)

    /// One line for people and agents.
    public var summary: String {
        let number = ViewProbeFormat.number
        switch self {
        case .none: return "nil"
        case .bool(let value): return value ? "true" : "false"
        case .number(let value): return number(value)
        case .string(let value): return "\"\(value)\""
        case .color(let value): return value.hex
        case .point(let value): return "(\(number(value.x)), \(number(value.y)))"
        case .size(let value): return "\(number(value.width))×\(number(value.height))"
        case .rect(let value):
            return "(\(number(value.minX)), \(number(value.minY)), \(number(value.width)), \(number(value.height)))"
        case .insets(let top, let left, let bottom, let right):
            return "(top \(number(top)), left \(number(left)), bottom \(number(bottom)), right \(number(right)))"
        case .enumeration(let name, _): return name
        case .font(let name, let size): return "\(name) \(number(size)) pt"
        case .transform(let transform):
            if let affine = transform.affine {
                return "[\([affine.a, affine.b, affine.c, affine.d, affine.tx, affine.ty].map(number).joined(separator: ", "))]"
            }
            return "3D [\(transform.matrix.map(number).joined(separator: ", "))]"
        case .object(let reference): return "\(reference.name)#\(reference.id)"
        case .objects(let references): return "[" + references.map { "\($0.name)#\($0.id)" }.joined(separator: ", ") + "]"
        case .other(let text): return text
        }
    }
}

public struct ViewProbeProperty: Sendable, Equatable {
    /// The UIKit or Core Animation property name, e.g. `cornerRadius`.
    public var key: String
    /// A title for people, e.g. "Corner Radius".
    public var title: String
    public var value: ViewProbeValue

    public init(key: String, title: String, value: ViewProbeValue) {
        self.key = key
        self.title = title
        self.value = value
    }
}

/// The properties of one class, e.g. "Label" or "Layer".
public struct ViewProbePropertyGroup: Sendable, Equatable {
    public var title: String
    public var properties: [ViewProbeProperty]

    public init(title: String, properties: [ViewProbeProperty]) {
        self.title = title
        self.properties = properties
    }
}

/// Content hugging or compression resistance priorities.
public struct ViewProbeAxisPriorities: Hashable, Sendable {
    public var horizontal: Float
    public var vertical: Float

    public init(horizontal: Float, vertical: Float) {
        self.horizontal = horizontal
        self.vertical = vertical
    }
}

public enum ViewProbeAxis: String, Hashable, Sendable {
    case horizontal
    case vertical
}

/// `NSLayoutConstraint.Attribute`, by name.
public enum ViewProbeLayoutAttribute: String, Hashable, Sendable, CaseIterable {
    case left, right, top, bottom, leading, trailing, width, height, centerX, centerY
    case lastBaseline, firstBaseline
    case leftMargin, rightMargin, topMargin, bottomMargin, leadingMargin, trailingMargin
    case centerXWithinMargins, centerYWithinMargins
    case notAnAttribute
}

/// What a constraint's item is.
public struct ViewProbeLayoutItem: Hashable, Sendable {
    public enum Kind: String, Hashable, Sendable {
        case view
        case layoutGuide
        case other
    }

    public var kind: Kind
    public var id: UInt64
    public var className: String
    /// A readable name for a Swift class, without its module.
    public var displayName: String?
    /// A view's accessibility identifier.
    public var accessibilityIdentifier: String?
    /// A layout guide's identifier, e.g. `UIViewSafeAreaLayoutGuide`.
    public var identifier: String?
    /// The view a layout guide belongs to, and its class (readable when it is Swift).
    public var owningViewID: UInt64?
    public var owningViewClassName: String?

    public init(
        kind: Kind, id: UInt64, className: String, displayName: String? = nil, accessibilityIdentifier: String? = nil,
        identifier: String? = nil, owningViewID: UInt64? = nil, owningViewClassName: String? = nil
    ) {
        self.kind = kind
        self.id = id
        self.className = className
        self.displayName = displayName
        self.accessibilityIdentifier = accessibilityIdentifier
        self.identifier = identifier
        self.owningViewID = owningViewID
        self.owningViewClassName = owningViewClassName
    }
}

/// One `NSLayoutConstraint`: `first.attribute relation second.attribute × multiplier + constant`.
public struct ViewProbeConstraint: Hashable, Sendable, Identifiable {
    public enum Relation: String, Hashable, Sendable {
        case lessThanOrEqual
        case equal
        case greaterThanOrEqual

        public var symbol: String {
            switch self {
            case .lessThanOrEqual: "<="
            case .equal: "="
            case .greaterThanOrEqual: ">="
            }
        }
    }

    public var id: UInt64
    /// `NSLayoutConstraint`, or a subclass UIKit makes itself such as
    /// `NSAutoresizingMaskLayoutConstraint` or `NSContentSizeLayoutConstraint`.
    public var className: String
    public var firstItem: ViewProbeLayoutItem?
    public var firstAttribute: ViewProbeLayoutAttribute
    public var relation: Relation
    public var secondItem: ViewProbeLayoutItem?
    public var secondAttribute: ViewProbeLayoutAttribute
    public var multiplier: Double
    public var constant: Double
    public var priority: Float
    public var isActive: Bool
    public var identifier: String?
    /// The axes along which it affects the inspected view's layout.
    public var axes: [ViewProbeAxis]
    /// UIKit's `constraintsAffectingLayout(for:)` named it. False for a constraint that mentions
    /// the view but does not decide its current frame (a satisfied inequality, say).
    public var affectsLayout: Bool

    public init(
        id: UInt64, className: String = "NSLayoutConstraint", firstItem: ViewProbeLayoutItem?,
        firstAttribute: ViewProbeLayoutAttribute, relation: Relation = .equal, secondItem: ViewProbeLayoutItem? = nil,
        secondAttribute: ViewProbeLayoutAttribute = .notAnAttribute, multiplier: Double = 1, constant: Double = 0,
        priority: Float = 1000, isActive: Bool = true, identifier: String? = nil, axes: [ViewProbeAxis] = [],
        affectsLayout: Bool = true
    ) {
        self.id = id
        self.className = className
        self.firstItem = firstItem
        self.firstAttribute = firstAttribute
        self.relation = relation
        self.secondItem = secondItem
        self.secondAttribute = secondAttribute
        self.multiplier = multiplier
        self.constant = constant
        self.priority = priority
        self.isActive = isActive
        self.identifier = identifier
        self.axes = axes
        self.affectsLayout = affectsLayout
    }

    /// UIKit made it from the view's autoresizing mask.
    public var isFromAutoresizingMask: Bool { className.contains("AutoresizingMask") }
    /// UIKit made it from the view's intrinsic content size (hugging or compression resistance).
    public var isFromContentSize: Bool { className.contains("ContentSize") }

    /// One line for people, seen from the view `viewID` whose superview is `superviewID`:
    /// `self.leading = superview.layoutMarginsGuide.leading + 16`, `self.height >= 44 @750`.
    /// Other views are named by class and id (`UILabel#12`); layout guides by their owner.
    public func readableDescription(for viewID: UInt64, superviewID: UInt64?) -> String {
        func name(ofView id: UInt64, className: String, displayName: String?) -> String {
            if id == viewID { return "self" }
            if id == superviewID { return "superview" }
            return "\(displayName ?? className)#\(id)"
        }
        func name(of item: ViewProbeLayoutItem) -> String {
            switch item.kind {
            case .view:
                return name(ofView: item.id, className: item.className, displayName: item.displayName)
            case .layoutGuide:
                let guide = Self.guideNames[item.identifier ?? ""] ?? item.identifier.map { "guide(\"\($0)\")" }
                    ?? "\(item.className)#\(item.id)"
                guard let owner = item.owningViewID else { return guide }
                return name(ofView: owner, className: item.owningViewClassName ?? "UIView", displayName: nil) + "." + guide
            case .other:
                return "\(item.displayName ?? item.className)#\(item.id)"
            }
        }
        let number = ViewProbeFormat.number
        let left = "\(firstItem.map(name(of:)) ?? "nil").\(firstAttribute.rawValue)"
        var right: String
        if let secondItem, secondAttribute != .notAnAttribute {
            right = "\(name(of: secondItem)).\(secondAttribute.rawValue)"
            if multiplier != 1 { right += " * \(number(multiplier))" }
            if constant > 0 { right += " + \(number(constant))" }
            if constant < 0 { right += " - \(number(-constant))" }
        } else {
            right = number(constant)
        }
        var line = "\(left) \(relation.symbol) \(right)"
        if priority < 1000 { line += " @\(number(Double(priority)))" }
        if !isActive { line += " (inactive)" }
        return line
    }

    /// Layout guides UIKit makes for every view, by identifier, named as the view's property.
    static let guideNames: [String: String] = [
        "UIViewSafeAreaLayoutGuide": "safeAreaLayoutGuide",
        "UIViewLayoutMarginsGuide": "layoutMarginsGuide",
        "UIViewReadableContentGuide": "readableContentGuide",
        "UIViewKeyboardLayoutGuide": "keyboardLayoutGuide",
        "UIKeyboardLayoutGuide": "keyboardLayoutGuide",
    ]
}

/// A view's Auto Layout state.
public struct ViewProbeLayout: Sendable, Equatable {
    public var translatesAutoresizingMaskIntoConstraints: Bool
    /// `UIView.AutoresizingMask` bits.
    public var autoresizingMask: UInt
    /// `hasAmbiguousLayout`: the constraints allow more than one frame.
    public var hasAmbiguousLayout: Bool
    /// Nil for a dimension without an intrinsic size (`UIView.noIntrinsicMetric`).
    public var intrinsicWidth: Double?
    public var intrinsicHeight: Double?
    public var contentHugging: ViewProbeAxisPriorities
    public var compressionResistance: ViewProbeAxisPriorities
    /// top, left, bottom, right.
    public var alignmentRectInsets: [Double]
    /// `constraintsAffectingLayout(for:)` for both axes, merged, then the other active
    /// constraints that mention the view or its layout guides (`affectsLayout` false).
    public var constraints: [ViewProbeConstraint]

    public init(
        translatesAutoresizingMaskIntoConstraints: Bool, autoresizingMask: UInt = 0, hasAmbiguousLayout: Bool = false,
        intrinsicWidth: Double? = nil, intrinsicHeight: Double? = nil,
        contentHugging: ViewProbeAxisPriorities = .init(horizontal: 250, vertical: 250),
        compressionResistance: ViewProbeAxisPriorities = .init(horizontal: 750, vertical: 750),
        alignmentRectInsets: [Double] = [0, 0, 0, 0], constraints: [ViewProbeConstraint] = []
    ) {
        self.translatesAutoresizingMaskIntoConstraints = translatesAutoresizingMaskIntoConstraints
        self.autoresizingMask = autoresizingMask
        self.hasAmbiguousLayout = hasAmbiguousLayout
        self.intrinsicWidth = intrinsicWidth
        self.intrinsicHeight = intrinsicHeight
        self.contentHugging = contentHugging
        self.compressionResistance = compressionResistance
        self.alignmentRectInsets = alignmentRectInsets
        self.constraints = constraints
    }
}

/// A view's or layer's details.
public struct ViewProbeDetails: Sendable, Equatable {
    public var id: UInt64
    public var layerID: UInt64
    public var kind: ViewProbeNode.Kind
    public var className: String
    public var classChain: [String]
    public var displayName: String?
    public var superviewID: UInt64?
    /// For a layer that has no view.
    public var superlayerID: UInt64?
    /// Most specific class first ("Label", …, "View", "Layer", "Accessibility").
    public var groups: [ViewProbePropertyGroup]
    /// Nil for a layer that has no view.
    public var layout: ViewProbeLayout?

    public init(
        id: UInt64, layerID: UInt64? = nil, kind: ViewProbeNode.Kind = .view, className: String, classChain: [String] = [],
        displayName: String? = nil, superviewID: UInt64? = nil, superlayerID: UInt64? = nil,
        groups: [ViewProbePropertyGroup] = [], layout: ViewProbeLayout? = nil
    ) {
        self.id = id
        self.layerID = layerID ?? id
        self.kind = kind
        self.className = className
        self.classChain = classChain.isEmpty ? [className] : classChain
        self.displayName = displayName
        self.superviewID = superviewID
        self.superlayerID = superlayerID
        self.groups = groups
        self.layout = layout
    }

    /// The first property with this key, searching groups in order.
    public func property(_ key: String, in group: String? = nil) -> ViewProbeProperty? {
        for candidate in groups where group == nil || candidate.title == group {
            if let property = candidate.properties.first(where: { $0.key == key }) { return property }
        }
        return nil
    }

    /// Each constraint as one line, seen from this view.
    public var constraintDescriptions: [String] {
        (layout?.constraints ?? []).map { $0.readableDescription(for: id, superviewID: superviewID) }
    }
}

enum ViewProbeFormat {
    /// `16`, `0.5`, `16.33`: integers without a fraction, others to two decimals at most.
    static func number(_ value: Double) -> String {
        guard value.isFinite else { return value.isNaN ? "nan" : (value > 0 ? "inf" : "-inf") }
        if value.rounded() == value, abs(value) < 1e15 { return String(Int64(value)) }
        var text = String(format: "%.2f", value)
        while text.hasSuffix("0") { text.removeLast() }
        if text.hasSuffix(".") { text.removeLast() }
        return text == "-0" ? "0" : text
    }
}
