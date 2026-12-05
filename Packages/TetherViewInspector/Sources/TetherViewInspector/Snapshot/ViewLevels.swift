public import CoreGraphics

/// Which plane of the exploded stack each node goes on.
///
/// Not the depth in the tree. Walking nodes back to front:
///
/// - A node starts at its parent's level, one above it when the parent draws something itself:
///   whatever a view holds is drawn over the view's own background.
/// - A node that draws something (`Item.drawsContent`) then goes above every node drawn before
///   it that draws something and that it visibly overlaps: frames are the parts the app shows,
///   after clipping, and hidden or clipped nodes push nothing up.
/// - A node that draws nothing (a plain container with no background) stays where it starts and
///   pushes nothing up: it is only an outline, and it does not cost the nodes after it a level.
///
/// So a long chain of full-screen containers costs nothing, siblings side by side share a level,
/// and anything drawn over something else is always in front of it. Within a level the canvas
/// keeps the app's draw order, so a node wrongly taken for a container is still drawn in the
/// right order, only less spread out.
public enum ViewLevels {
    public struct Item: Sendable, Equatable {
        /// The parent's index in the list; nil for a root.
        public var parent: Int?
        /// In screen points: the part of the node the app shows.
        public var frame: CGRect
        /// Hidden (or clipped) items get a level but do not push later items up.
        public var isVisible: Bool
        /// Draws something itself (a background, text, an image), rather than only holding
        /// other nodes.
        public var drawsContent: Bool

        public init(parent: Int?, frame: CGRect, isVisible: Bool, drawsContent: Bool = true) {
            self.parent = parent
            self.frame = frame
            self.isVisible = isVisible
            self.drawsContent = drawsContent
        }
    }

    /// Each item's level, for items in draw order (parents before children).
    public static func assign(_ items: [Item]) -> [Int] {
        var levels = [Int](repeating: 0, count: items.count)
        // The visible, drawing items placed so far.
        var placed: [(frame: CGRect, level: Int)] = []
        placed.reserveCapacity(items.count)
        for (index, item) in items.enumerated() {
            var level = 0
            if let parent = item.parent, parent < index {
                level = levels[parent] + (items[parent].drawsContent ? 1 : 0)
            }
            if item.drawsContent {
                for earlier in placed where earlier.level >= level && overlaps(earlier.frame, item.frame) {
                    level = earlier.level + 1  // the highest overlapping level, plus one
                }
                if item.isVisible { placed.append((item.frame, level)) }
            }
            levels[index] = level
        }
        return levels
    }

    /// Whether two rectangles share some area; touching edges do not count.
    static func overlaps(_ a: CGRect, _ b: CGRect) -> Bool {
        a.minX < b.maxX && b.minX < a.maxX && a.minY < b.maxY && b.minY < a.maxY
    }
}
