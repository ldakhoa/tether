import CoreGraphics
import Foundation
import Testing

@testable import TetherViewInspector

@Suite struct LevelTests {
    typealias Item = ViewLevels.Item

    @Test func childrenGoAboveTheirParent() {
        let levels = ViewLevels.assign([
            Item(parent: nil, frame: CGRect(x: 0, y: 0, width: 100, height: 100), isVisible: true),
            Item(parent: 0, frame: CGRect(x: 10, y: 10, width: 50, height: 50), isVisible: true),
            Item(parent: 1, frame: CGRect(x: 20, y: 20, width: 10, height: 10), isVisible: true),
        ])
        #expect(levels == [0, 1, 2])
    }

    @Test func siblingsSideBySideShareALevel() {
        let levels = ViewLevels.assign([
            Item(parent: nil, frame: CGRect(x: 0, y: 0, width: 300, height: 100), isVisible: true),
            Item(parent: 0, frame: CGRect(x: 0, y: 0, width: 100, height: 100), isVisible: true),
            Item(parent: 0, frame: CGRect(x: 100, y: 0, width: 100, height: 100), isVisible: true),
            Item(parent: 0, frame: CGRect(x: 200, y: 0, width: 100, height: 100), isVisible: true),
        ])
        // Touching edges do not count as overlapping.
        #expect(levels == [0, 1, 1, 1])
    }

    @Test func aLaterOverlappingNodeGoesInFront() {
        // Two cards, each with a deep child; a badge drawn after both overlaps the first card's
        // child, so it goes above it although it is the root's direct child.
        let levels = ViewLevels.assign([
            Item(parent: nil, frame: CGRect(x: 0, y: 0, width: 400, height: 400), isVisible: true),  // 0
            Item(parent: 0, frame: CGRect(x: 0, y: 0, width: 200, height: 200), isVisible: true),  // 1 card
            Item(parent: 1, frame: CGRect(x: 10, y: 10, width: 100, height: 100), isVisible: true),  // 2 its child
            Item(parent: 2, frame: CGRect(x: 20, y: 20, width: 50, height: 50), isVisible: true),  // 3 grandchild
            Item(parent: 0, frame: CGRect(x: 200, y: 0, width: 200, height: 200), isVisible: true),  // 4 card
            Item(parent: 0, frame: CGRect(x: 30, y: 30, width: 20, height: 20), isVisible: true),  // 5 badge
        ])
        #expect(levels == [0, 1, 2, 3, 1, 4])
    }

    @Test func hiddenNodesDoNotPushLaterOnesUp() {
        let levels = ViewLevels.assign([
            Item(parent: nil, frame: CGRect(x: 0, y: 0, width: 100, height: 100), isVisible: true),
            Item(parent: 0, frame: CGRect(x: 0, y: 0, width: 100, height: 100), isVisible: false),
            Item(parent: 1, frame: CGRect(x: 0, y: 0, width: 100, height: 100), isVisible: false),
            Item(parent: 0, frame: CGRect(x: 0, y: 0, width: 100, height: 100), isVisible: true),
        ])
        // The hidden ones still get levels of their own, but the visible sibling is not pushed
        // above them.
        #expect(levels == [0, 1, 2, 1])
    }

    @Test func overlapIgnoresTouchingEdges() {
        let a = CGRect(x: 0, y: 0, width: 10, height: 10)
        #expect(!ViewLevels.overlaps(a, CGRect(x: 10, y: 0, width: 10, height: 10)))
        #expect(!ViewLevels.overlaps(a, CGRect(x: 0, y: 10, width: 10, height: 10)))
        #expect(ViewLevels.overlaps(a, CGRect(x: 9.5, y: 9.5, width: 10, height: 10)))
    }

    @Test func snapshotsPlaceNodesAndAssignLevels() {
        let snapshot = ViewSnapshot(
            appName: "Test", screenSize: CGSize(width: 100, height: 200), scale: 2, captureDate: Date(),
            roots: [
                ViewSnapshotNode(
                    id: "w", className: "UIWindow", frame: CGRect(x: 0, y: 0, width: 100, height: 200),
                    children: [
                        ViewSnapshotNode(
                            id: "s", className: "UIScrollView", frame: CGRect(x: 0, y: 50, width: 100, height: 100),
                            boundsOrigin: CGPoint(x: 0, y: 30),
                            children: [
                                ViewSnapshotNode(id: "a", className: "UILabel", frame: CGRect(x: 10, y: 40, width: 50, height: 20)),
                                ViewSnapshotNode(id: "a", className: "UILabel", frame: CGRect(x: 60, y: 40, width: 30, height: 20)),
                            ]),
                        ViewSnapshotNode(
                            id: "h", className: "UIView", frame: CGRect(x: 0, y: 0, width: 100, height: 200), isHidden: true,
                            children: [ViewSnapshotNode(id: "hc", className: "UIView", frame: CGRect(x: 0, y: 0, width: 5, height: 5))]),
                    ])
            ])
        #expect(snapshot.nodes.map(\.id) == ["w", "s", "a", "a#2", "h", "hc"])
        #expect(snapshot.nodes.map(\.drawOrder) == [0, 1, 2, 3, 4, 5])
        #expect(snapshot.node(id: "a")?.screenFrame == CGRect(x: 10, y: 60, width: 50, height: 20))
        #expect(snapshot.node(id: "a#2")?.parentID == "s")
        #expect(snapshot.node(id: "s")?.childIDs == ["a", "a#2"])
        #expect(snapshot.node(id: "hc")?.isEffectivelyHidden == true)
        #expect(snapshot.node(id: "hc")?.isHidden == false)
        #expect(snapshot.node(id: "a")?.level == 2)
        #expect(snapshot.node(id: "a#2")?.level == 2)
        #expect(snapshot.ancestors(of: "a").map(\.id) == ["s", "w"])
        #expect(snapshot.subtree(of: "s").map(\.id) == ["s", "a", "a#2"])
        #expect(snapshot.maxLevel == snapshot.nodes.map(\.level).max())
    }

    // MARK: Containers that draw nothing

    @Test func containersThatDrawNothingStayAtTheirParentsLevel() {
        let screen = CGRect(x: 0, y: 0, width: 100, height: 100)
        let levels = ViewLevels.assign([
            Item(parent: nil, frame: screen, isVisible: true, drawsContent: false),  // window
            Item(parent: 0, frame: screen, isVisible: true, drawsContent: false),  // container
            Item(parent: 1, frame: screen, isVisible: true, drawsContent: false),  // container
            Item(parent: 2, frame: screen, isVisible: true),  // a white background
            Item(parent: 3, frame: screen, isVisible: true, drawsContent: false),  // container in it
            Item(parent: 4, frame: CGRect(x: 10, y: 10, width: 50, height: 20), isVisible: true),  // a label
        ])
        // The containers cost nothing; what a drawing node holds is one above it.
        #expect(levels == [0, 0, 0, 0, 1, 1])
    }

    @Test func containersThatDrawNothingPushNothingUp() {
        let screen = CGRect(x: 0, y: 0, width: 100, height: 100)
        let levels = ViewLevels.assign([
            Item(parent: nil, frame: screen, isVisible: true),
            Item(parent: 0, frame: screen, isVisible: true, drawsContent: false),
            Item(parent: 0, frame: CGRect(x: 10, y: 10, width: 20, height: 20), isVisible: true),
        ])
        #expect(levels == [0, 1, 1])
    }

    /// A hierarchy shaped like a real UIKit app's (the view probe's fixture): a long chain of
    /// full-screen containers that draw nothing, a white background, a scroll view's content,
    /// buttons whose backgrounds and titles sit in containers of their own, and a tab bar drawn
    /// last over the bottom of everything, again inside chains of containers.
    static func appShapedItems() -> [Item] {
        let screen = CGRect(x: 0, y: 0, width: 402, height: 874)
        var items: [Item] = []
        func add(_ parent: Int?, _ frame: CGRect, draws: Bool = false, visible: Bool = true) -> Int {
            items.append(Item(parent: parent, frame: frame, isVisible: visible, drawsContent: draws))
            return items.count - 1
        }
        var container = add(nil, screen)  // UIWindow
        for _ in 0..<4 { container = add(container, screen) }  // transition and wrapper views
        let background = add(container, screen, draws: true)  // UILayoutContainerView, white
        container = background
        for _ in 0..<5 { container = add(container, screen) }
        let controllerView = add(container, screen, draws: true)  // the controller's view, white
        let scroll = add(controllerView, screen)
        let stack = add(scroll, CGRect(x: 16, y: 92, width: 370, height: 782))  // clipped to the screen
        _ = add(stack, CGRect(x: 16, y: 92, width: 370, height: 28), draws: true)  // label
        let button = add(stack, CGRect(x: 16, y: 132, width: 370, height: 38), draws: true)
        let buttonBackground = add(button, CGRect(x: 16, y: 132, width: 370, height: 38))
        _ = add(buttonBackground, CGRect(x: 16, y: 132, width: 370, height: 38), draws: true)  // blue
        let titleContainer = add(buttonBackground, CGRect(x: 16, y: 132, width: 370, height: 38))
        _ = add(titleContainer, CGRect(x: 173, y: 139, width: 56, height: 24), draws: true)  // title
        let card = add(stack, CGRect(x: 16, y: 274, width: 370, height: 44), draws: true)
        _ = add(card, CGRect(x: 16, y: 274, width: 370, height: 44), draws: true)  // gradient layer
        _ = add(card, CGRect(x: 32, y: 286, width: 174, height: 20), draws: true)  // label
        _ = add(stack, CGRect(x: 16, y: 387, width: 370, height: 487), draws: true)  // tall content
        // The tab bar: containers, then glass, then buttons in containers, over the content.
        container = add(background, screen)
        for _ in 0..<3 { container = add(container, CGRect(x: 0, y: 791, width: 402, height: 83)) }
        let bar = add(container, CGRect(x: 0, y: 791, width: 402, height: 83), draws: true)
        for index in 0..<2 {
            var inner = add(bar, CGRect(x: 111 + 86 * Double(index), y: 795, width: 94, height: 54))
            for _ in 0..<6 { inner = add(inner, CGRect(x: 111 + 86 * Double(index), y: 795, width: 94, height: 54)) }
            _ = add(inner, CGRect(x: 143 + 86 * Double(index), y: 798, width: 29, height: 32), draws: true)  // icon
            _ = add(inner, CGRect(x: 124 + 86 * Double(index), y: 830, width: 68, height: 12), draws: true)  // title
        }
        return items
    }

    @Test func anAppShapedHierarchyMakesACompactStack() {
        let items = Self.appShapedItems()
        let levels = ViewLevels.assign(items)
        #expect(items.count > 40)
        #expect(levels.max()! <= 8, "levels \(levels)")
        // Painter's order: a drawing node is in front of every drawing node drawn before it that
        // it overlaps, and in front of its nearest drawing ancestor.
        for later in items.indices where items[later].drawsContent {
            for earlier in 0..<later where items[earlier].drawsContent && items[earlier].isVisible {
                if ViewLevels.overlaps(items[earlier].frame, items[later].frame) {
                    #expect(levels[later] > levels[earlier], "\(later) over \(earlier)")
                }
            }
            var ancestor = items[later].parent
            while let index = ancestor, !items[index].drawsContent { ancestor = items[index].parent }
            if let ancestor { #expect(levels[later] > levels[ancestor]) }
        }
        // Every node draws at or above its parent.
        for index in items.indices {
            if let parent = items[index].parent { #expect(levels[index] >= levels[parent]) }
        }
    }

    @Test func theOldRuleSpreadTheSameHierarchyFarDeeper() {
        // Every node taken as drawing, as before: one level per container in the chains.
        let items = Self.appShapedItems().map { item in
            var copy = item
            copy.drawsContent = true
            return copy
        }
        #expect(ViewLevels.assign(items).max()! > 25)
    }

    @Test func clippedNodesPushNothingUp() {
        let screen = CGRect(x: 0, y: 0, width: 100, height: 100)
        let levels = ViewLevels.assign([
            Item(parent: nil, frame: screen, isVisible: true),
            Item(parent: 0, frame: .zero, isVisible: false),  // clipped away
            Item(parent: 0, frame: screen, isVisible: true),
        ])
        #expect(levels == [0, 1, 1])
    }

    @Test func whatDrawsIsToldFromKindBackgroundAndText() {
        func draws(_ kind: ViewNodeKind, _ className: String = "UIView", background: Double? = nil, text: Bool = false)
            -> Bool
        {
            ViewSnapshotNode.likelyDrawsContent(kind: kind, className: className, backgroundAlpha: background, hasText: text)
        }
        #expect(!draws(.view))
        #expect(!draws(.window, "UIWindow"))
        #expect(!draws(.scrollView, "UIScrollView"))
        #expect(!draws(.view, background: 0))  // clear
        #expect(draws(.view, background: 1))
        #expect(draws(.view, text: true))
        #expect(draws(.label, "UILabel"))
        #expect(draws(.image, "UIImageView"))
        #expect(draws(.layer, "CAGradientLayer"))
        #expect(!draws(.layer, "CALayer"))
        #expect(!draws(.layer, "_UIMultiLayer"))
        #expect(draws(.layer, "CALayer", background: 0.1))
        #expect(draws(.swiftUI, "_UIHostingView"))
    }
}
