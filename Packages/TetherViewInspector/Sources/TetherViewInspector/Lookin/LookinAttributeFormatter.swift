import CoreGraphics
import Foundation
import TetherLookin

/// LookinServer's attribute groups as the inspector's sections, with readable titles.
///
/// LookinServer names built-in groups and attributes by short identifiers (`vl_v_h` is a view's
/// `hidden`); the group is the identifier's first part. Only identifiers whose meaning is known
/// (the ones Tether's agent tools read and change) get a title here; any other attribute keeps
/// the title the server sent, or its identifier.
enum LookinAttributeFormatter {
    static let groupTitles: [String: String] = [
        "l": "Layout",
        "vl": "View",
        "lb": "Label",
        "tf": "Text Field",
        "te": "Text View",
        "ct": "Control",
        "sv": "Scroll View",
        "usv": "Stack View",
    ]

    static let attributeTitles: [String: String] = [
        "l_f_f": "Frame",
        "l_b_b": "Bounds",
        "l_p_p": "Position",
        "vl_v_h": "Hidden",
        "vl_v_o": "Opacity",
        "vl_i_i": "User Interaction Enabled",
        "vl_i_m": "Clips to Bounds",
        "vl_c_r": "Corner Radius",
        "vl_b_b": "Background",
        "vl_b_c": "Border Color",
        "vl_b_w": "Border Width",
        "vl_s_c": "Shadow Color",
        "vl_s_o": "Shadow Opacity",
        "vl_s_r": "Shadow Radius",
        "vl_t_c": "Tint",
        "vl_t_t": "Tag",
        "lb_t_t": "Text",
        "lb_t_c": "Text Color",
        "lb_f_s": "Font Size",
        "lb_n_n": "Lines",
        "tf_t_t": "Text",
        "tf_p_p": "Placeholder",
        "te_t_t": "Text",
        "ct_e_e": "Enabled",
        "ct_e_s": "Selected",
        "sv_o_o": "Content Offset",
        "usv_spa_spa": "Spacing",
    ]

    static func sections(_ groups: [LookinAttributeGroup]) -> [ViewDetailSection] {
        var used: [String: Int] = [:]
        return groups.compactMap { group in
            let rows = group.sections.flatMap(\.attributes).map(row)
            guard !rows.isEmpty else { return nil }
            // Groups may repeat (an app's custom groups); keep ids unique.
            let count = used[group.identifier, default: 0]
            used[group.identifier] = count + 1
            let id = count == 0 ? group.identifier : "\(group.identifier)-\(count + 1)"
            let title = group.title.flatMap { $0.isEmpty ? nil : $0 } ?? groupTitles[group.identifier] ?? group.identifier
            return ViewDetailSection(id: id, title: title, rows: rows)
        }
    }

    static func row(_ attribute: LookinAttribute) -> ViewDetailRow {
        let title =
            attribute.title.flatMap { $0.isEmpty ? nil : $0 } ?? attributeTitles[attribute.identifier]
            ?? attribute.identifier
        var color: ViewDetailColor?
        if case .color(let value) = attribute.value {
            color = ViewDetailColor(red: value.red, green: value.green, blue: value.blue, alpha: value.alpha)
        }
        var rect: CGRect?
        if case .rect(let value) = attribute.value { rect = value }
        var flag: Bool?
        if case .bool(let value) = attribute.value { flag = value }
        return ViewDetailRow(
            id: attribute.identifier, title: title, value: text(attribute.value), color: color, rect: rect, flag: flag)
    }

    /// A value as the inspector shows it.
    static func text(_ value: LookinValue) -> String {
        switch value {
        case .none: return "None"
        case .bool(let flag): return flag ? "Yes" : "No"
        case .integer(let number): return String(number)
        case .number(let number): return ViewValueFormat.number(number)
        case .string(let text): return text.isEmpty ? "Empty" : text
        case .color(let color): return color.hex
        case .rect(let rect): return ViewValueFormat.rect(rect)
        case .point(let point): return ViewValueFormat.point(point)
        case .size(let size): return ViewValueFormat.size(size)
        case .insets(let top, let left, let bottom, let right):
            return [top, left, bottom, right].map(ViewValueFormat.number).joined(separator: ", ")
        case .list, .map, .data, .other: return value.summary
        }
    }
}

/// Numbers and geometry the way the inspector shows them: at most two decimals.
public enum ViewValueFormat {
    public static func number(_ value: Double) -> String {
        guard value.isFinite else { return String(value) }
        let rounded = (value * 100).rounded() / 100
        if rounded == rounded.rounded() { return String(Int64(rounded)) }
        return rounded.formatted(.number.precision(.fractionLength(0...2)).grouping(.never).locale(Locale(identifier: "en_US_POSIX")))
    }

    /// `(16, 100) 200 × 21`: origin, then size.
    public static func rect(_ rect: CGRect) -> String {
        "\(point(rect.origin)) \(size(rect.size))"
    }

    public static func point(_ point: CGPoint) -> String {
        "(\(number(point.x)), \(number(point.y)))"
    }

    public static func size(_ size: CGSize) -> String {
        "\(number(size.width)) × \(number(size.height))"
    }
}
