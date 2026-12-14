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
        let order: Int
        let depth: Int
        let clip: CGRect
        var children: [Int] = []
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
            mapped.append(Node(element: element, order: row.order, depth: depth, clip: childClip))
            if index != 0 { mapped[row.parent].children.append(index) }
        }
        nodes = mapped
    }

    func hit(at point: CGPoint) -> UIElement? {
        if let cover = covers.first(where: { $0.contains(point) }) {
            return UIElement(role: "Window", label: nil, frame: cover)
        }
        var front = nodes[0]
        guard front.element.frame.contains(point) else { return nil }
        while true {
            var winner: Node?
            var tied = false
            for index in front.children {
                let child = nodes[index]
                guard child.element.frame.contains(point) else { continue }
                if child.order > (winner?.order ?? -1) {
                    winner = child
                    tied = false
                } else if child.order == winner?.order {
                    tied = true
                }
            }
            guard !tied else { return nil }
            guard let winner else { return front.element }
            front = winner
        }
    }
}
