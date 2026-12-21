import Foundation
import TetherCore

struct AndroidTouchMap: Sendable {
    static func keyboard(data: Data, geometry: AndroidAccessibility.Geometry) throws -> KeyboardLayout {
        let invalid = DeviceError.operationFailed("Could not verify the Android keyboard bounds.")
        let size = geometry.orientation.uprightSize(for: geometry.nativePixelSize)
        guard data.count <= 1024, let report = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              report.count == 5 else { throw invalid }
        func integer(_ name: String) -> Int? {
            guard let number = report[name] as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID() else { return nil }
            return number as? Int
        }
        guard let width = integer("width"), let height = integer("height"),
              (1...32768).contains(width), (1...32768).contains(height), size == CGSize(width: width, height: height),
              integer("rotation") == AndroidParsing.rotation(for: geometry.orientation)
        else { throw invalid }
        func rect(_ name: String, inside area: CGRect?) throws -> CGRect? {
            if report[name] is NSNull { return nil }
            guard let area, let text = report[name] as? String,
                  text.wholeMatch(of: /\[\d{1,5},\d{1,5}\]\[\d{1,5},\d{1,5}\]/) != nil,
                  let frame = AndroidAccessibility.bounds(text), frame.width > 0, frame.height > 0,
                  area.contains(frame), area != frame else { throw invalid }
            return frame
        }
        let keyboard = try rect("keyboard", inside: CGRect(origin: .zero, size: size))
        return try KeyboardLayout(screen: size, keyboard: keyboard, action: rect("action", inside: keyboard))
    }

    private struct Report: Decodable {
        struct Row: Decodable {
            let parent: Int
            let order: Int
            let attributes: [String: String]
        }

        let width: Int
        let height: Int
        let rotation: Int
        let nodes: [Row]
        let covers: [String]
    }

    private struct Node: Sendable {
        let element: UIElement
        /// Nil when the order among its siblings cannot be known (see `drawingOrders`).
        var order: Int?
        let depth: Int
        let clip: CGRect
        let takesTouches: Bool
        /// Whether something inside this node is a target. A node that is none and holds none is
        /// decoration. Compose puts such nodes inside every button and switch: one that only
        /// carries the role, or the thumb.
        var holdsTarget = false
        var children: [Int] = []

        /// Whether it takes touches or an agent can name it. Any other node is part of what it
        /// is drawn in.
        var isTarget: Bool { takesTouches || element.label != nil || element.identifier != nil }
        var isDecoration: Bool { !isTarget && !holdsTarget }
    }

    private let nodes: [Node]
    private let covers: [CGRect]
    let geometry: AndroidAccessibility.Geometry
    let sampled = ContinuousClock.now

    init(data: Data, geometry: AndroidAccessibility.Geometry) throws {
        let invalid = DeviceError.operationFailed("Could not validate the Android touch map. Read the screen again.")
        guard data.count <= 2 * 1024 * 1024, let report = try? JSONDecoder().decode(Report.self, from: data),
              (1...3000).contains(report.nodes.count), report.covers.count <= 1024,
              report.width > 0, report.height > 0, geometry.scale.isFinite, geometry.scale > 0,
              report.rotation == AndroidParsing.rotation(for: geometry.orientation),
              geometry.orientation.uprightSize(for: geometry.nativePixelSize) == CGSize(width: report.width, height: report.height)
        else { throw invalid }
        self.geometry = geometry
        let screen = CGRect(origin: .zero, size: CGSize(
            width: geometry.nativePixelSize.width / geometry.scale, height: geometry.nativePixelSize.height / geometry.scale))
        func bounds(_ value: String?, within clip: CGRect) throws -> CGRect {
            guard let value, value.wholeMatch(of: /\[-?\d{1,10},-?\d{1,10}\]\[-?\d{1,10},-?\d{1,10}\]/) != nil,
                  let rect = AndroidAccessibility.bounds(value),
                  rect.minX.isFinite, rect.minY.isFinite, rect.maxX.isFinite, rect.maxY.isFinite else { throw invalid }
            let frame = geometry.nativePoints(forShownPixels: rect)
            return clip.contains(frame) ? frame : frame.intersection(clip)
        }
        covers = try report.covers.map { try bounds($0, within: screen) }
        var mapped: [Node] = []
        for (index, row) in report.nodes.enumerated() {
            guard index == 0 ? row.parent == -1 : mapped.indices.contains(row.parent), row.order >= 0 else { throw invalid }
            let depth = index == 0 ? 0 : mapped[row.parent].depth + 1
            guard depth <= 60 else { throw invalid }
            let clip = index == 0 ? screen : mapped[row.parent].clip
            var element = AndroidAccessibility.element(attributes: row.attributes, geometry: geometry)
            element.frame = try bounds(row.attributes["bounds"], within: clip)
            let childClip = row.attributes["scrollable"] == "true" ? element.frame : clip
            let takesTouches = row.attributes["clickable"] == "true" || row.attributes["scrollable"] == "true"
                || ["Slider", "TextField", "SecureTextField", "WebArea"].contains(element.role)
            mapped.append(Node(
                element: element, order: row.order, depth: depth, clip: childClip,
                takesTouches: takesTouches))
            if index != 0 { mapped[row.parent].children.append(index) }
        }
        for parent in mapped.indices {
            let children = mapped[parent].children
            let orders = AndroidAccessibility.drawingOrders(children.map { mapped[$0].order })
            for (child, order) in zip(children, orders) { mapped[child].order = order }
        }
        for index in mapped.indices.dropFirst().reversed() where !mapped[index].isDecoration {
            mapped[report.nodes[index].parent].holdsTarget = true
        }
        nodes = mapped
    }

    /// The child drawn in front among `children`, and whether another is drawn at the same height.
    private func frontmost(_ children: [Int]) -> (node: Node?, tied: Bool) {
        // A child whose place among the others is unknown leaves the order unclear.
        if children.count > 1, children.contains(where: { nodes[$0].order == nil }) { return (nil, true) }
        var winner: Node?
        var tied = false
        for child in children.map({ nodes[$0] }) {
            let order = child.order ?? 0
            if order > (winner?.order ?? -1) {
                winner = child
                tied = false
            } else if order == winner?.order {
                tied = true
            }
        }
        return (winner, tied)
    }

    /// What a touch at `point` is for, or nil when its destination cannot be verified.
    func hit(at point: CGPoint) -> UIElement? {
        // Input is rounded to a physical pixel. Leave room for rounding on either axis so a
        // clipped control, or a control beside an overlay, cannot verify a point on its edge.
        let pixel = 1 / geometry.scale
        let radius = pixel / 2
        let footprint = CGRect(x: point.x - radius, y: point.y - radius, width: pixel, height: pixel)
        func containsTouch(_ frame: CGRect) -> Bool {
            point.x > frame.minX + radius && point.x < frame.maxX - radius
                && point.y > frame.minY + radius && point.y < frame.maxY - radius
        }
        if let cover = covers.first(where: { $0.intersects(footprint) }) {
            guard cover.contains(point) else { return nil }
            return UIElement(role: "Window", label: nil, frame: cover)
        }
        var front = nodes[0]
        guard containsTouch(front.element.frame) else { return nil }
        var owner = front
        while true {
            let under = front.children.filter { nodes[$0].element.frame.intersects(footprint) }
            let (top, tied) = frontmost(under)
            guard !tied else { return nil }
            guard var winner = top else { return owner.element }
            guard containsTouch(winner.element.frame) else { return nil }
            if winner.isDecoration, owner.takesTouches,
               // A button's own decoration does not cover its text.
               case let (text?, false) = frontmost(under.filter { !nodes[$0].isDecoration }),
               !text.takesTouches, containsTouch(text.element.frame) {
                winner = text
            }
            front = winner
            if winner.isTarget { owner = winner }
        }
    }
}
