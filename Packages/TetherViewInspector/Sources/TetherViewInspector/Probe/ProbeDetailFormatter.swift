import CoreGraphics
import Foundation
public import TetherViewProbe

/// The view probe's details as the inspector's sections: its property groups, then for a view
/// its Auto Layout state and its constraints, grouped by the axis they decide.
public enum ProbeDetailFormatter {
    /// The node id of an object the probe names by its id, when the snapshot has it.
    public typealias NodeID = (UInt64) -> String?

    public static func sections(_ details: ViewProbeDetails, nodeID: NodeID) -> [ViewDetailSection] {
        var sections: [ViewDetailSection] = []
        var used: [String: Int] = [:]
        for group in details.groups {
            let rows = group.properties.map { row($0, nodeID: nodeID) }
            guard !rows.isEmpty else { continue }
            let count = used[group.title, default: 0]
            used[group.title] = count + 1
            let id = "group-" + (count == 0 ? group.title : "\(group.title)-\(count + 1)")
            sections.append(ViewDetailSection(id: id, title: group.title, rows: rows))
        }
        if let layout = details.layout {
            sections += constraintSections(
                layout, viewID: details.id, superviewID: details.superviewID, nodeID: nodeID)
        }
        return sections
    }

    static func row(_ property: ViewProbeProperty, nodeID: NodeID) -> ViewDetailRow {
        var color: ViewDetailColor?
        var linked: String?
        if case .color(let value) = property.value {
            color = ViewDetailColor(red: value.red, green: value.green, blue: value.blue, alpha: value.alpha)
        }
        if case .object(let reference) = property.value { linked = nodeID(reference.id) }
        var rect: CGRect?
        if case .rect(let value) = property.value { rect = value }
        var flag: Bool?
        if case .bool(let value) = property.value { flag = value }
        return ViewDetailRow(
            id: property.key, title: property.title, value: text(property.value), color: color, linkedNodeID: linked,
            rect: rect, flag: flag)
    }

    /// A value as the inspector shows it.
    static func text(_ value: ViewProbeValue) -> String {
        switch value {
        case .none: return "None"
        case .bool(let flag): return flag ? "Yes" : "No"
        case .number(let number): return ViewValueFormat.number(number)
        case .string(let text): return text.isEmpty ? "Empty" : text
        case .rect(let rect): return ViewValueFormat.rect(rect)
        case .point(let point): return ViewValueFormat.point(point)
        case .size(let size): return ViewValueFormat.size(size)
        case .insets(let top, let left, let bottom, let right):
            return [top, left, bottom, right].map(ViewValueFormat.number).joined(separator: ", ")
        case .object(let reference): return reference.name
        default: return value.summary
        }
    }

    // MARK: Constraints

    /// "Constraints" (priorities, intrinsic size, and a warning for an ambiguous layout), then the
    /// constraints deciding the view's frame, horizontal and vertical, then those that name the
    /// view without deciding its frame (dimmed). Each constraint is one line of code; one that
    /// names another view links to it, and each carries what the canvas draws for it.
    public static func constraintSections(
        _ layout: ViewProbeLayout, viewID: UInt64, superviewID: UInt64?, nodeID: NodeID
    ) -> [ViewDetailSection] {
        func priorities(_ value: ViewProbeAxisPriorities) -> String {
            "H \(ViewValueFormat.number(Double(value.horizontal))) · V \(ViewValueFormat.number(Double(value.vertical)))"
        }
        var rows: [ViewDetailRow] = []
        if layout.hasAmbiguousLayout {
            rows.append(
                ViewDetailRow(
                    id: "ambiguous", title: "Ambiguous Layout", value: "More than one frame fits", style: .warning))
        }
        rows += [
            ViewDetailRow(id: "hugging", title: "Content Hugging", value: priorities(layout.contentHugging)),
            ViewDetailRow(
                id: "compression", title: "Compression Resistance", value: priorities(layout.compressionResistance)),
            ViewDetailRow(id: "intrinsic", title: "Intrinsic Size", value: intrinsicSize(layout)),
            ViewDetailRow(
                id: "autoresizing", title: "Autoresizing Constraints",
                value: layout.translatesAutoresizingMaskIntoConstraints ? "Yes" : "No", flag: layout.translatesAutoresizingMaskIntoConstraints),
        ]
        var sections = [ViewDetailSection(id: "constraints", title: "Constraints", rows: rows)]
        var horizontal: [ViewDetailRow] = []
        var vertical: [ViewDetailRow] = []
        var other: [ViewDetailRow] = []
        for constraint in layout.constraints {
            let deciding = constraint.affectsLayout
            let row = constraintRow(
                constraint, viewID: viewID, superviewID: superviewID, nodeID: nodeID, dimmed: !deciding)
            if !deciding {
                other.append(row)
            } else if axis(of: constraint) == .vertical {
                vertical.append(row)
            } else {
                horizontal.append(row)
            }
        }
        if !horizontal.isEmpty {
            sections.append(ViewDetailSection(id: "constraints-horizontal", title: "Horizontal Constraints", rows: horizontal))
        }
        if !vertical.isEmpty {
            sections.append(ViewDetailSection(id: "constraints-vertical", title: "Vertical Constraints", rows: vertical))
        }
        if !other.isEmpty {
            sections.append(
                ViewDetailSection(id: "constraints-other", title: "Constraints Not Deciding the Frame", rows: other))
        }
        return sections
    }

    static func intrinsicSize(_ layout: ViewProbeLayout) -> String {
        switch (layout.intrinsicWidth, layout.intrinsicHeight) {
        case (nil, nil): return "None"
        case (let width, let height):
            let w = width.map(ViewValueFormat.number) ?? "none"
            let h = height.map(ViewValueFormat.number) ?? "none"
            return "\(w) × \(h)"
        }
    }

    /// The axis the probe gives, else the one the first attribute is on.
    static func axis(of constraint: ViewProbeConstraint) -> ViewProbeAxis {
        if let axis = constraint.axes.first { return axis }
        return attribute(constraint.firstAttribute)?.isHorizontal == false ? .vertical : .horizontal
    }

    static func constraintRow(
        _ constraint: ViewProbeConstraint, viewID: UInt64, superviewID: UInt64?, nodeID: NodeID, dimmed: Bool
    ) -> ViewDetailRow {
        let line = constraint.readableDescription(for: viewID, superviewID: superviewID)
        // The other view the constraint names (a layout guide stands for the view it belongs to).
        let others = [constraint.firstItem, constraint.secondItem].compactMap { $0 }.compactMap(viewID(of:))
            .filter { $0 != viewID }
        return ViewDetailRow(
            id: "constraint-\(constraint.id)", title: line, value: "", style: dimmed ? .dimmedCode : .code,
            linkedNodeID: others.first.flatMap(nodeID), constraint: drawing(of: constraint, nodeID: nodeID))
    }

    static func viewID(of item: ViewProbeLayoutItem) -> UInt64? {
        switch item.kind {
        case .view: item.id
        case .layoutGuide: item.owningViewID
        case .other: nil
        }
    }

    /// What the canvas draws for the constraint; nil when its first item is not in the snapshot.
    static func drawing(of constraint: ViewProbeConstraint, nodeID: NodeID) -> ViewConstraintDrawing? {
        guard let firstItem = constraint.firstItem, let firstID = viewID(of: firstItem).flatMap(nodeID),
            let firstAttribute = attribute(constraint.firstAttribute)
        else { return nil }
        var second: ViewConstraintDrawing.Anchor?
        if let secondItem = constraint.secondItem, let secondID = viewID(of: secondItem).flatMap(nodeID),
            let secondAttribute = attribute(constraint.secondAttribute)
        {
            second = ViewConstraintDrawing.Anchor(nodeID: secondID, attribute: secondAttribute)
        }
        let hasSecond = constraint.secondItem != nil && constraint.secondAttribute != .notAnAttribute
        return ViewConstraintDrawing(
            first: ViewConstraintDrawing.Anchor(nodeID: firstID, attribute: firstAttribute), second: second,
            label: label(of: constraint, hasSecond: hasSecond))
    }

    /// e.g. "16", "≥ 44", "× 0.5": what is drawn beside the line.
    static func label(of constraint: ViewProbeConstraint, hasSecond: Bool) -> String {
        let relation: String =
            switch constraint.relation {
            case .equal: ""
            case .lessThanOrEqual: "≤ "
            case .greaterThanOrEqual: "≥ "
            }
        guard hasSecond else { return relation + ViewValueFormat.number(constraint.constant) }
        var parts: [String] = []
        if constraint.multiplier != 1 { parts.append("× " + ViewValueFormat.number(constraint.multiplier)) }
        if constraint.constant != 0 { parts.append(ViewValueFormat.number(abs(constraint.constant))) }
        let text = parts.joined(separator: " ")
        return text.isEmpty ? (relation.isEmpty ? "=" : relation.trimmingCharacters(in: .whitespaces)) : relation + text
    }

    /// The edge, centre or size the canvas draws for an attribute (leading and trailing as left
    /// and right; margins as the edges they are inset from; baselines as the top or bottom).
    static func attribute(_ attribute: ViewProbeLayoutAttribute) -> ViewConstraintDrawing.Attribute? {
        switch attribute {
        case .left, .leading, .leftMargin, .leadingMargin: .left
        case .right, .trailing, .rightMargin, .trailingMargin: .right
        case .top, .topMargin, .firstBaseline: .top
        case .bottom, .bottomMargin, .lastBaseline: .bottom
        case .centerX, .centerXWithinMargins: .centerX
        case .centerY, .centerYWithinMargins: .centerY
        case .width: .width
        case .height: .height
        case .notAnAttribute: nil
        }
    }
}
