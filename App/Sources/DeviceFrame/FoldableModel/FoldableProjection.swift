import CoreGraphics
import simd

/// Where the posed model shows each point of the flat device drawing, as a grid: the screen layer
/// is warped with it, and pointer input is mapped back through it.
///
/// The grid's lines are in the 2D drawing's canvas (`MirrorGeometry`: native orientation, device
/// points). They run along the screen's edges and across it, closer together across the hinge
/// where the inner panel bends, and out to the canvas's edges so the bezel and buttons beside the
/// screen map too. Within a cell, points are interpolated bilinearly both ways, so mapping a point
/// to the view and back returns it.
struct FoldableProjection: Equatable, Sendable {
    /// The grid's columns and rows in canvas points, increasing.
    let xs: [CGFloat]
    let ys: [CGFloat]
    /// Each grid point's place in the view (top-left origin), row by row.
    let points: [CGPoint]
    /// Each grid point's distance from the camera; nearer wins where the device overlaps itself.
    let depths: [Float]
    /// The indices in `xs` and `ys` of the screen's edges.
    let screenColumns: ClosedRange<Int>
    let screenRows: ClosedRange<Int>
    /// The model's hardware buttons as seen, for the ones the 2D drawing has.
    var buttons: [FoldableButtonOutline] = []

    private func point(_ column: Int, _ row: Int) -> CGPoint { points[row * xs.count + column] }

    /// Where a canvas point of the flat drawing is seen.
    func viewPoint(forFlat flat: CGPoint) -> CGPoint {
        let (column, s) = Self.cell(flat.x, in: xs)
        let (row, t) = Self.cell(flat.y, in: ys)
        return bilinear(column, row, s, t)
    }

    /// The canvas point of the flat drawing seen at a view point. Beside the drawing, the nearest
    /// cell is carried on, so what lies off the device maps off it.
    func flatPoint(forView view: CGPoint) -> CGPoint {
        var best: (column: Int, row: Int, s: CGFloat, t: CGFloat, depth: Float)?
        var nearest: (column: Int, row: Int, distance: CGFloat) = (0, 0, .infinity)
        for row in 0..<(ys.count - 1) {
            for column in 0..<(xs.count - 1) {
                let a = point(column, row), b = point(column + 1, row), c = point(column, row + 1), d = point(column + 1, row + 1)
                let minX = min(a.x, b.x, c.x, d.x), maxX = max(a.x, b.x, c.x, d.x)
                let minY = min(a.y, b.y, c.y, d.y), maxY = max(a.y, b.y, c.y, d.y)
                let centre = CGPoint(x: (minX + maxX) / 2, y: (minY + maxY) / 2)
                let distance = hypot(view.x - centre.x, view.y - centre.y)
                if distance < nearest.distance { nearest = (column, row, distance) }
                guard view.x >= minX - 0.01, view.x <= maxX + 0.01, view.y >= minY - 0.01, view.y <= maxY + 0.01,
                      let (s, t) = Self.invertBilinear(view, a, b, c, d),
                      s >= -1e-4, s <= 1 + 1e-4, t >= -1e-4, t <= 1 + 1e-4
                else { continue }
                let i = row * xs.count + column
                let depth = (depths[i] + depths[i + 1] + depths[i + xs.count] + depths[i + xs.count + 1]) / 4
                if best == nil || depth < best!.depth { best = (column, row, s, t, depth) }
            }
        }
        if let best { return flat(best.column, best.row, best.s, best.t) }
        let (column, row) = (nearest.column, nearest.row)
        let (s, t) = Self.invertBilinear(view, point(column, row), point(column + 1, row), point(column, row + 1), point(column + 1, row + 1)) ?? (0.5, 0.5)
        return flat(column, row, s, t)
    }

    private func flat(_ column: Int, _ row: Int, _ s: CGFloat, _ t: CGFloat) -> CGPoint {
        CGPoint(x: xs[column] + s * (xs[column + 1] - xs[column]), y: ys[row] + t * (ys[row + 1] - ys[row]))
    }

    private func bilinear(_ column: Int, _ row: Int, _ s: CGFloat, _ t: CGFloat) -> CGPoint {
        let a = point(column, row), b = point(column + 1, row), c = point(column, row + 1), d = point(column + 1, row + 1)
        return CGPoint(x: (1 - t) * ((1 - s) * a.x + s * b.x) + t * ((1 - s) * c.x + s * d.x),
                       y: (1 - t) * ((1 - s) * a.y + s * b.y) + t * ((1 - s) * c.y + s * d.y))
    }

    /// The cell of `lines` holding `value` and the fraction across it; beyond the ends, the end
    /// cell carried on.
    static func cell(_ value: CGFloat, in lines: [CGFloat]) -> (Int, CGFloat) {
        var low = 0, high = lines.count - 1
        while high - low > 1 {
            let middle = (low + high) / 2
            if lines[middle] <= value { low = middle } else { high = middle }
        }
        let width = lines[low + 1] - lines[low]
        return (low, width > 0 ? (value - lines[low]) / width : 0)
    }

    /// The (s, t) at which the bilinear patch over a, b (top) and c, d (bottom) reaches `p`.
    static func invertBilinear(_ p: CGPoint, _ a: CGPoint, _ b: CGPoint, _ c: CGPoint, _ d: CGPoint) -> (CGFloat, CGFloat)? {
        var s: CGFloat = 0.5, t: CGFloat = 0.5
        for _ in 0..<12 {
            let x = (1 - t) * ((1 - s) * a.x + s * b.x) + t * ((1 - s) * c.x + s * d.x) - p.x
            let y = (1 - t) * ((1 - s) * a.y + s * b.y) + t * ((1 - s) * c.y + s * d.y) - p.y
            let dxs = (1 - t) * (b.x - a.x) + t * (d.x - c.x), dys = (1 - t) * (b.y - a.y) + t * (d.y - c.y)
            let dxt = (1 - s) * (c.x - a.x) + s * (d.x - b.x), dyt = (1 - s) * (c.y - a.y) + s * (d.y - b.y)
            let det = dxs * dyt - dxt * dys
            guard abs(det) > 1e-12 else { return nil }
            let ds = (x * dyt - y * dxt) / det, dt = (dxs * y - dys * x) / det
            s -= ds
            t -= dt
            if abs(ds) < 1e-9, abs(dt) < 1e-9 { break }
        }
        return s.isFinite && t.isFinite ? (s, t) : nil
    }

    /// Twice the signed area, in square view points, of the quadrilateral through the screen's
    /// four corners: its sign flips when the panel turns its back on the camera.
    var screenSignedArea: CGFloat {
        let corners = [point(screenColumns.lowerBound, screenRows.lowerBound), point(screenColumns.upperBound, screenRows.lowerBound),
                       point(screenColumns.upperBound, screenRows.upperBound), point(screenColumns.lowerBound, screenRows.upperBound)]
        return corners.indices.reduce(0) { sum, i in
            let a = corners[i], b = corners[(i + 1) % corners.count]
            return sum + (a.x * b.y - b.x * a.y)
        }
    }

    // MARK: The screen layer's mesh

    /// The screen part of the grid as a mesh for a layer showing the display's picture across
    /// `bounds` (view points): each vertex's place in the picture (0…1, top-left origin) and in
    /// the layer (0…1 of `bounds`), with quads by vertex index.
    func screenMesh(in bounds: CGRect) -> (vertices: [(from: CGPoint, to: CGPoint)], faces: [(UInt32, UInt32, UInt32, UInt32)]) {
        let columns = Array(screenColumns), rows = Array(screenRows)
        let left = xs[screenColumns.lowerBound], width = xs[screenColumns.upperBound] - left
        let top = ys[screenRows.lowerBound], height = ys[screenRows.upperBound] - top
        var vertices: [(from: CGPoint, to: CGPoint)] = []
        vertices.reserveCapacity(columns.count * rows.count)
        for row in rows {
            for column in columns {
                let view = point(column, row)
                vertices.append((CGPoint(x: (xs[column] - left) / width, y: (ys[row] - top) / height),
                                 CGPoint(x: (view.x - bounds.minX) / bounds.width, y: (view.y - bounds.minY) / bounds.height)))
            }
        }
        var faces: [(UInt32, UInt32, UInt32, UInt32)] = []
        let stride = columns.count
        for row in 0..<(rows.count - 1) {
            for column in 0..<(columns.count - 1) {
                let i = UInt32(row * stride + column)
                faces.append((i, i + 1, i + UInt32(stride) + 1, i + UInt32(stride)))
            }
        }
        return (vertices, faces)
    }
}

/// How each point of a `FoldableProjection`'s grid is attached to the model's panel: worked out
/// once per layout, then posed every frame.
struct FoldableGridBinding: Sendable {
    private enum Anchor: Sendable {
        /// On the panel: a triangle and the point's weights for its corners.
        case triangle(Int, SIMD3<Float>)
        /// Beside it: its rest position, moved like the nearest panel vertex.
        case beside(SIMD3<Float>, vertex: Int)
    }

    let display: FoldableDisplay
    let xs: [CGFloat]
    let ys: [CGFloat]
    let screenColumns: ClosedRange<Int>
    let screenRows: ClosedRange<Int>
    private let anchors: [Anchor]

    /// Cells across the screen; rows across the inner screen are finer near the hinge.
    static let screenColumnCount = 16
    static let screenRowCount = 24
    static let hingeBand: CGFloat = 0.12
    static let hingeRowCount = 24

    init(rig: FoldableRig, display: FoldableDisplay, displaySize: CGSize, screenInCanvas screen: CGRect, canvasSize: CGSize) {
        self.display = display
        let panel = display == .inner ? rig.inner : rig.cover
        func lines(_ start: CGFloat, _ length: CGFloat, _ canvas: CGFloat, fractions: [CGFloat]) -> ([CGFloat], ClosedRange<Int>) {
            var values: [CGFloat] = start > 0 ? [0] : []
            let first = values.count
            values += fractions.map { start + $0 * length }
            let last = values.count - 1
            if start + length < canvas { values.append(canvas) }
            return (values, first...last)
        }
        let columnFractions = (0...Self.screenColumnCount).map { CGFloat($0) / CGFloat(Self.screenColumnCount) }
        var rowFractions: [CGFloat]
        if display == .inner {
            // The hinge crosses the inner screen's native middle: fine rows in a band around it.
            let band = Self.hingeBand
            let outer = (0...Self.screenRowCount / 2).map { CGFloat($0) / CGFloat(Self.screenRowCount / 2) * (0.5 - band) }
            let inner = (1..<Self.hingeRowCount).map { 0.5 - band + 2 * band * CGFloat($0) / CGFloat(Self.hingeRowCount) }
            rowFractions = outer + inner + outer.reversed().map { 1 - $0 }
        } else {
            rowFractions = (0...Self.screenRowCount).map { CGFloat($0) / CGFloat(Self.screenRowCount) }
        }
        (xs, screenColumns) = lines(screen.minX, screen.width, canvasSize.width, fractions: columnFractions)
        (ys, screenRows) = lines(screen.minY, screen.height, canvasSize.height, fractions: rowFractions)

        var anchors: [Anchor] = []
        anchors.reserveCapacity(xs.count * ys.count)
        let buckets = TriangleBuckets(panel)
        for y in ys {
            for x in xs {
                let uv = display.panelUV(forDisplayPoint: CGPoint(x: x - screen.minX, y: y - screen.minY), displaySize: displaySize)
                if let (triangle, weights) = Self.triangle(containing: uv, in: panel, buckets: buckets) {
                    anchors.append(.triangle(triangle, weights))
                } else {
                    let rest = panel.restPosition(u: uv.x, v: uv.y)
                    anchors.append(.beside(rest, vertex: panel.nearestVertex(to: rest)))
                }
            }
        }
        self.anchors = anchors
    }

    /// The panel's triangles sorted into a square grid of cells across its texture, each cell
    /// listing, in order, the triangles whose bounds reach into it: finding the triangle under a
    /// point then looks at a handful of triangles rather than all of them.
    private struct TriangleBuckets {
        static let cells = 32
        private var lists: [[Int]]

        init(_ panel: FoldableRig.Panel) {
            lists = Array(repeating: [], count: Self.cells * Self.cells)
            for (index, triangle) in panel.triangles.enumerated() {
                let a = panel.uvs[Int(triangle.x)], b = panel.uvs[Int(triangle.y)], c = panel.uvs[Int(triangle.z)]
                let low = Self.cell(pointwiseMin(pointwiseMin(a, b), c) - 1e-4), high = Self.cell(pointwiseMax(pointwiseMax(a, b), c) + 1e-4)
                for row in low.y...high.y {
                    for column in low.x...high.x { lists[row * Self.cells + column].append(index) }
                }
            }
        }

        private static func cell(_ uv: SIMD2<Float>) -> (x: Int, y: Int) {
            let last = Float(cells - 1)
            return (Int(min(max(uv.x * Float(cells), 0), last)), Int(min(max(uv.y * Float(cells), 0), last)))
        }

        func triangles(near uv: SIMD2<Float>) -> [Int] {
            let cell = Self.cell(uv)
            return lists[cell.y * Self.cells + cell.x]
        }
    }

    private static func triangle(containing uv: SIMD2<Float>, in panel: FoldableRig.Panel, buckets: TriangleBuckets) -> (Int, SIMD3<Float>)? {
        guard uv.x >= -1e-4, uv.x <= 1 + 1e-4, uv.y >= -1e-4, uv.y <= 1 + 1e-4 else { return nil }
        for index in buckets.triangles(near: uv) {
            let triangle = panel.triangles[index]
            let a = panel.uvs[Int(triangle.x)], b = panel.uvs[Int(triangle.y)], c = panel.uvs[Int(triangle.z)]
            guard uv.x >= min(a.x, b.x, c.x) - 1e-5, uv.x <= max(a.x, b.x, c.x) + 1e-5,
                  uv.y >= min(a.y, b.y, c.y) - 1e-5, uv.y <= max(a.y, b.y, c.y) + 1e-5 else { continue }
            let v0 = b - a, v1 = c - a, v2 = uv - a
            let det = v0.x * v1.y - v1.x * v0.y
            guard abs(det) > 1e-12 else { continue }
            let w1 = (v2.x * v1.y - v1.x * v2.y) / det
            let w2 = (v0.x * v2.y - v2.x * v0.y) / det
            let w0 = 1 - w1 - w2
            if w0 >= -1e-5, w1 >= -1e-5, w2 >= -1e-5 { return (index, SIMD3(w0, w1, w2)) }
        }
        return nil
    }

    /// The grid seen with the model folded `opening` degrees apart, turned by `orientation`,
    /// through `camera`.
    func project(rig: FoldableRig, opening: Double, orientation: simd_quatf, camera: FoldableCamera) -> FoldableProjection {
        let panel = display == .inner ? rig.inner : rig.cover
        let skin = rig.skinMatrices(for: rig.localPoses(atClipTime: rig.clipTime(forOpening: opening)))
        var skinned: [Int: SIMD3<Float>] = [:]
        func vertex(_ index: Int) -> SIMD3<Float> {
            if let known = skinned[index] { return known }
            let posed = rig.skinnedVertex(index, of: panel, skin: skin)
            skinned[index] = posed
            return posed
        }
        var points: [CGPoint] = []
        var depths: [Float] = []
        points.reserveCapacity(anchors.count)
        depths.reserveCapacity(anchors.count)
        for anchor in anchors {
            let root: SIMD3<Float>
            switch anchor {
            case .triangle(let index, let weights):
                let triangle = panel.triangles[index]
                root = weights.x * vertex(Int(triangle.x)) + weights.y * vertex(Int(triangle.y)) + weights.z * vertex(Int(triangle.z))
            case .beside(let rest, let nearest):
                root = rig.skinnedPoint(rest, like: nearest, of: panel, skin: skin)
            }
            let seen = camera.project(FoldableScene.worldPoint(root, opening: opening, orientation: orientation))
            points.append(seen.point)
            depths.append(seen.depth)
        }
        return FoldableProjection(xs: xs, ys: ys, points: points, depths: depths, screenColumns: screenColumns, screenRows: screenRows)
    }
}
