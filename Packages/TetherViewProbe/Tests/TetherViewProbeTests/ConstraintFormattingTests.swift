import Testing

@testable import TetherViewProbe

@Suite("Constraint formatting")
struct ConstraintFormattingTests {
    static let viewID: UInt64 = 75
    static let superviewID: UInt64 = 72
    static let me = ViewProbeLayoutItem(kind: .view, id: viewID, className: "UILabel")
    static let parent = ViewProbeLayoutItem(kind: .view, id: superviewID, className: "_TtC7Fixture8CardView", displayName: "CardView")
    static let sibling = ViewProbeLayoutItem(kind: .view, id: 12, className: "_TtC7Fixture5Badge", displayName: "Badge")

    func line(_ constraint: ViewProbeConstraint) -> String {
        constraint.readableDescription(for: Self.viewID, superviewID: Self.superviewID)
    }

    @Test("The view is self, its superview is superview, others are class and id")
    func names() {
        let constraint = ViewProbeConstraint(
            id: 1, firstItem: Self.me, firstAttribute: .leading, secondItem: Self.parent, secondAttribute: .leading, constant: 16)
        #expect(line(constraint) == "self.leading = superview.leading + 16")
        let toSibling = ViewProbeConstraint(
            id: 2, firstItem: Self.me, firstAttribute: .top, secondItem: Self.sibling, secondAttribute: .bottom, constant: 8)
        #expect(line(toSibling) == "self.top = Badge#12.bottom + 8")
        let other = ViewProbeLayoutItem(kind: .other, id: 9, className: "NSISEngineVariable")
        let toOther = ViewProbeConstraint(id: 3, firstItem: other, firstAttribute: .width, constant: 1)
        #expect(line(toOther) == "NSISEngineVariable#9.width = 1")
    }

    @Test("Relations, negative constants, multipliers and priorities")
    func arithmetic() {
        let trailing = ViewProbeConstraint(
            id: 1, firstItem: Self.me, firstAttribute: .trailing, relation: .lessThanOrEqual, secondItem: Self.parent,
            secondAttribute: .trailing, constant: -16)
        #expect(line(trailing) == "self.trailing <= superview.trailing - 16")
        let minimum = ViewProbeConstraint(
            id: 2, firstItem: Self.me, firstAttribute: .width, relation: .greaterThanOrEqual, constant: 100, priority: 750)
        #expect(line(minimum) == "self.width >= 100 @750")
        let half = ViewProbeConstraint(
            id: 3, firstItem: Self.me, firstAttribute: .width, secondItem: Self.sibling, secondAttribute: .width,
            multiplier: 0.5, constant: 4.333333)
        #expect(line(half) == "self.width = Badge#12.width * 0.5 + 4.33")
        let required = ViewProbeConstraint(id: 4, firstItem: Self.me, firstAttribute: .height, constant: 0, priority: 1000)
        #expect(line(required) == "self.height = 0")
    }

    @Test("Inactive constraints say so")
    func inactive() {
        let constraint = ViewProbeConstraint(id: 1, firstItem: Self.me, firstAttribute: .height, constant: 44, isActive: false)
        #expect(line(constraint) == "self.height = 44 (inactive)")
    }

    @Test("Layout guides are named by their owner and the property that holds them")
    func guides() {
        let safeArea = ViewProbeLayoutItem(
            kind: .layoutGuide, id: 40, className: "UILayoutGuide", identifier: "UIViewSafeAreaLayoutGuide",
            owningViewID: Self.superviewID, owningViewClassName: "CardView")
        let top = ViewProbeConstraint(id: 1, firstItem: Self.me, firstAttribute: .top, secondItem: safeArea, secondAttribute: .top)
        #expect(line(top) == "self.top = superview.safeAreaLayoutGuide.top")

        let margins = ViewProbeLayoutItem(
            kind: .layoutGuide, id: 41, className: "UILayoutGuide", identifier: "UIViewLayoutMarginsGuide",
            owningViewID: Self.viewID, owningViewClassName: "UILabel")
        let leading = ViewProbeConstraint(
            id: 2, firstItem: margins, firstAttribute: .leading, secondItem: Self.parent, secondAttribute: .leading, constant: 8)
        #expect(line(leading) == "self.layoutMarginsGuide.leading = superview.leading + 8")

        let frameGuide = ViewProbeLayoutItem(
            kind: .layoutGuide, id: 42, className: "_UIScrollViewLayoutGuide", identifier: "UIScrollView-frameLayoutGuide",
            owningViewID: 26, owningViewClassName: "UIScrollView")
        let width = ViewProbeConstraint(
            id: 3, firstItem: Self.me, firstAttribute: .width, secondItem: frameGuide, secondAttribute: .width, constant: -32)
        #expect(line(width) == "self.width = UIScrollView#26.guide(\"UIScrollView-frameLayoutGuide\").width - 32")

        let anonymous = ViewProbeLayoutItem(kind: .layoutGuide, id: 43, className: "UILayoutGuide")
        let centre = ViewProbeConstraint(
            id: 4, firstItem: Self.me, firstAttribute: .centerX, secondItem: anonymous, secondAttribute: .centerX)
        #expect(line(centre) == "self.centerX = UILayoutGuide#43.centerX")
    }

    @Test("Constraints UIKit made are recognised by class")
    func madeByUIKit() {
        let autoresizing = ViewProbeConstraint(
            id: 1, className: "NSAutoresizingMaskLayoutConstraint", firstItem: Self.me, firstAttribute: .width, constant: 10)
        #expect(autoresizing.isFromAutoresizingMask)
        #expect(!autoresizing.isFromContentSize)
        let contentSize = ViewProbeConstraint(
            id: 2, className: "NSContentSizeLayoutConstraint", firstItem: Self.me, firstAttribute: .height, constant: 20.33)
        #expect(contentSize.isFromContentSize)
        #expect(line(contentSize) == "self.height = 20.33")
    }

    @Test("A constraint whose first item is missing still prints")
    func missingItem() {
        let constraint = ViewProbeConstraint(id: 1, firstItem: nil, firstAttribute: .width, constant: 3)
        #expect(line(constraint) == "nil.width = 3")
    }
}
