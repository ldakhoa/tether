import CoreGraphics
import Foundation
import Testing
import TetherViewProbe

@testable import TetherViewInspector

/// Auto Layout in the inspector: the Constraints sections, their rows, and what the canvas draws.
@MainActor @Suite struct ConstraintTests {
    func sections() throws -> [ViewDetailSection] {
        let details = ProbeSample.buttonDetails()
        let layout = try #require(details.layout)
        return ProbeDetailFormatter.constraintSections(layout, viewID: 30, superviewID: 10) { id in
            [1, 10, 20, 30, 40, 41].contains(id) ? String(id) : nil
        }
    }

    @Test func theLayoutSummaryComesFirst() throws {
        let summary = try #require(try sections().first)
        #expect(summary.title == "Constraints")
        #expect(summary.rows.map(\.title) == [
            "Ambiguous Layout", "Content Hugging", "Compression Resistance", "Intrinsic Size", "Autoresizing Constraints",
        ])
        #expect(summary.rows[0].style == .warning)
        #expect(summary.rows[1].value == "H 250 · V 250")
        #expect(summary.rows[2].value == "H 750 · V 750")
        #expect(summary.rows[3].value == "88 × 44")
        #expect(summary.rows[4].value == "No")
    }

    @Test func noWarningWithoutAnAmbiguousLayout() throws {
        var layout = try #require(ProbeSample.buttonDetails().layout)
        layout.hasAmbiguousLayout = false
        let sections = ProbeDetailFormatter.constraintSections(layout, viewID: 30, superviewID: 10) { String($0) }
        #expect(!sections[0].rows.contains { $0.style == .warning })
    }

    @Test func constraintsAreGroupedByAxisAndWhetherTheyDecideTheFrame() throws {
        let sections = try sections()
        let horizontal = try #require(sections.first { $0.id == "constraints-horizontal" })
        let vertical = try #require(sections.first { $0.id == "constraints-vertical" })
        let other = try #require(sections.first { $0.id == "constraints-other" })
        #expect(horizontal.rows.map(\.id) == ["constraint-501", "constraint-505"])
        #expect(vertical.rows.map(\.id) == ["constraint-502", "constraint-503"])
        #expect(other.rows.map(\.id) == ["constraint-504"])
        #expect(horizontal.rows.allSatisfy { $0.style == .code })
        #expect(other.rows.allSatisfy { $0.style == .dimmedCode })
        // Each is its readable line.
        for row in horizontal.rows + vertical.rows + other.rows {
            #expect(!row.title.isEmpty)
            #expect(row.value.isEmpty)
        }
    }

    @Test func aConstraintNamingAnotherViewLinksToIt() throws {
        let rows = try sections().flatMap(\.rows)
        let row = { (id: String) in rows.first { $0.id == id } }
        // A layout guide stands for the view it belongs to.
        #expect(row("constraint-501")?.linkedNodeID == "10")
        #expect(row("constraint-502")?.linkedNodeID == "20")
        #expect(row("constraint-505")?.linkedNodeID == "10")
        #expect(row("constraint-503")?.linkedNodeID == nil)
    }

    @Test func eachConstraintSaysWhatToDraw() throws {
        let rows = try sections().flatMap(\.rows)
        let drawing = { (id: String) in rows.first { $0.id == id }?.constraint }
        #expect(
            drawing("constraint-501")
                == ViewConstraintDrawing(
                    first: .init(nodeID: "30", attribute: .left), second: .init(nodeID: "10", attribute: .left),
                    label: "16"))
        #expect(
            drawing("constraint-502")
                == ViewConstraintDrawing(
                    first: .init(nodeID: "30", attribute: .top), second: .init(nodeID: "20", attribute: .bottom),
                    label: "12"))
        #expect(drawing("constraint-503") == ViewConstraintDrawing(first: .init(nodeID: "30", attribute: .height), label: "44"))
        #expect(drawing("constraint-504")?.label == "≥ 44")
        #expect(drawing("constraint-505")?.label == "≥ 20")
    }

    @Test func labels() {
        let view = ViewProbeLayoutItem(kind: .view, id: 1, className: "UIView")
        let other = ViewProbeLayoutItem(kind: .view, id: 2, className: "UIView")
        func label(_ constraint: ViewProbeConstraint) -> String {
            ProbeDetailFormatter.label(of: constraint, hasSecond: constraint.secondItem != nil)
        }
        #expect(label(ViewProbeConstraint(id: 1, firstItem: view, firstAttribute: .width, constant: 120)) == "120")
        #expect(
            label(ViewProbeConstraint(
                id: 2, firstItem: view, firstAttribute: .width, secondItem: other, secondAttribute: .width, multiplier: 0.5))
                == "× 0.5")
        #expect(
            label(ViewProbeConstraint(
                id: 3, firstItem: view, firstAttribute: .centerX, secondItem: other, secondAttribute: .centerX)) == "=")
        #expect(
            label(ViewProbeConstraint(
                id: 4, firstItem: view, firstAttribute: .top, relation: .lessThanOrEqual, secondItem: other,
                secondAttribute: .top, constant: -8)) == "≤ 8")
    }

    // MARK: Geometry

    let frames: [String: CGRect] = [
        "superview": CGRect(x: 0, y: 0, width: 400, height: 800),
        "label": CGRect(x: 16, y: 100, width: 200, height: 28),
        "button": CGRect(x: 16, y: 140, width: 120, height: 44),
        "side": CGRect(x: 300, y: 150, width: 80, height: 20),
    ]

    func figure(_ drawing: ViewConstraintDrawing) -> ConstraintFigure? {
        ConstraintFigure(drawing) { frames[$0] }
    }

    @Test func aGapBetweenEdgesIsALineAcrossIt() throws {
        // button.top = label.bottom + 12: down from the label to the button, where they overlap.
        let vertical = try #require(
            figure(.init(first: .init(nodeID: "button", attribute: .top), second: .init(nodeID: "label", attribute: .bottom), label: "12")))
        #expect(vertical.start == CGPoint(x: 76, y: 140))
        #expect(vertical.end == CGPoint(x: 76, y: 128))
        #expect(vertical.labelPoint == CGPoint(x: 76, y: 134))
        #expect(vertical.secondFrame == frames["label"])
        // side.left = button.right + 164: across, at the middle of where they overlap vertically.
        let horizontal = try #require(
            figure(.init(first: .init(nodeID: "side", attribute: .left), second: .init(nodeID: "button", attribute: .right), label: "164")))
        #expect(horizontal.start == CGPoint(x: 300, y: 160))
        #expect(horizontal.end == CGPoint(x: 136, y: 160))
    }

    @Test func aSizeIsABarAcrossTheView() throws {
        let width = try #require(figure(.init(first: .init(nodeID: "button", attribute: .width), label: "120")))
        #expect(width.start == CGPoint(x: 16, y: 162))
        #expect(width.end == CGPoint(x: 136, y: 162))
        #expect(width.secondFrame == nil)
        let height = try #require(figure(.init(first: .init(nodeID: "button", attribute: .height), label: "44")))
        #expect(height.start == CGPoint(x: 76, y: 140))
        #expect(height.end == CGPoint(x: 76, y: 184))
    }

    @Test func edgesThatLineUpAreAGuideAlongThem() throws {
        let aligned = try #require(
            figure(.init(first: .init(nodeID: "button", attribute: .left), second: .init(nodeID: "label", attribute: .left), label: "=")))
        #expect(aligned.start == CGPoint(x: 16, y: 100))
        #expect(aligned.end == CGPoint(x: 16, y: 184))
    }

    @Test func nothingIsDrawnForViewsNotOnTheCanvas() {
        #expect(figure(.init(first: .init(nodeID: "gone", attribute: .width), label: "1")) == nil)
        #expect(
            figure(.init(first: .init(nodeID: "button", attribute: .top), second: .init(nodeID: "gone", attribute: .top), label: "1"))
                == nil)
        // An edge related to nothing.
        #expect(figure(.init(first: .init(nodeID: "button", attribute: .top), label: "1")) == nil)
    }

    // MARK: In the window

    func demoModel() async -> ViewInspectorModel {
        let model = ViewInspectorModel(source: ViewSnapshot.demoSource, deviceName: "iPhone 17 Pro")
        model.animatesCamera = false
        await model.load()
        return model
    }

    func loadedSections(_ model: ViewInspectorModel) async -> [ViewDetailSection] {
        await waitUntil { if case .loaded = model.details { true } else { false } }
        guard case .loaded(let sections) = model.details else { return [] }
        return sections
    }

    @Test func theDemoShowsConstraints() async throws {
        let model = await demoModel()
        let button = try #require(model.snapshot?.nodes.first { $0.className == "UIButton" && $0.subtitle == "Open" })
        model.select(button.id)
        let titles = await loadedSections(model).map(\.title)
        #expect(titles.contains("Constraints"))
        #expect(titles.contains("Horizontal Constraints"))
        #expect(titles.contains("Vertical Constraints"))
        #expect(titles.contains("Constraints Not Deciding the Frame"))
        let heading = try #require(model.snapshot?.nodes.first { $0.className == "UILabel" && $0.subtitle == "Release checklist" })
        model.select(heading.id)
        let rows = await loadedSections(model).flatMap(\.rows)
        #expect(rows.contains { $0.style == .warning })
        model.stop()
    }

    @Test func hoveringAndClickingARowDrawsItsConstraint() async throws {
        let model = await demoModel()
        let button = try #require(model.snapshot?.nodes.first { $0.className == "UIButton" && $0.subtitle == "Open" })
        model.select(button.id)
        let rows = await loadedSections(model).flatMap(\.rows).filter { $0.constraint != nil }
        let first = try #require(rows.first { $0.linkedNodeID != nil })
        let second = try #require(rows.first { $0.id != first.id })
        #expect(model.drawnConstraint == nil)
        // Hovering draws it and highlights the other view.
        model.hoverRow(first)
        #expect(model.drawnConstraint == first.constraint)
        #expect(model.hoveredID == first.linkedNodeID)
        model.hoverRow(nil)
        #expect(model.drawnConstraint == nil)
        #expect(model.hoveredID == nil)
        // Clicking keeps it; hovering another shows that one meanwhile.
        model.toggleConstraint(first.id)
        #expect(model.drawnConstraint == first.constraint)
        model.hoverRow(second)
        #expect(model.drawnConstraint == second.constraint)
        model.hoverRow(nil)
        #expect(model.drawnConstraint == first.constraint)
        model.toggleConstraint(first.id)
        #expect(model.drawnConstraint == nil)
        model.stop()
    }

    @Test func followingALinkSelectsTheOtherView() async throws {
        let model = await demoModel()
        let button = try #require(model.snapshot?.nodes.first { $0.className == "UIButton" && $0.subtitle == "Open" })
        model.select(button.id)
        let row = try #require(await loadedSections(model).flatMap(\.rows).first { $0.linkedNodeID != nil })
        model.toggleConstraint(row.id)
        let linked = try #require(row.linkedNodeID)
        model.select(linked)
        #expect(model.selectedID == linked)
        #expect(model.snapshot?.node(id: linked)?.subtitle == "contentView")
        // The next view's details are loaded; the old pin goes with the old details.
        _ = await loadedSections(model)
        #expect(model.pinnedConstraintRowID == nil)
        model.stop()
    }

    @Test func theCanvasDrawsTheConstraintOnTheSelectedPlane() async throws {
        let model = await demoModel()
        let button = try #require(model.snapshot?.nodes.first { $0.className == "UIButton" && $0.subtitle == "Open" })
        model.select(button.id)
        let row = try #require(await loadedSections(model).flatMap(\.rows).first { $0.constraint != nil })
        model.toggleConstraint(row.id)
        let canvas = LayerCanvasView(frame: CGRect(x: 0, y: 0, width: 800, height: 600))
        canvas.update(
            content: .init(items: model.scene, contentSize: model.contentSize), images: [:], imageGeneration: 0,
            visibleLevels: model.levelRange, selectedID: model.selectedID, hoveredID: nil,
            constraint: model.drawnConstraint)
        #expect(canvas.constraint == row.constraint)
        model.stop()
    }
}
