import CoreGraphics
import Foundation
import Testing
import TetherCore
import TetherCoreTesting
import TetherInspector
import TetherInspectorTesting

@MainActor
@Suite struct AccessibilityModelTests {
    func makeModel(
        _ service: FakeAccessibilityService = .demo(), session: (any DeviceSession)? = nil
    ) -> (AccessibilityModel, RecordingSpeaker) {
        let speaker = RecordingSpeaker()
        let model = AccessibilityModel(
            session: session ?? makeFakeSession(), service: service, speaker: speaker, settleDelay: .zero
        )
        return (model, speaker)
    }

    @Test func anAuditShowsTheReportAndOutlinesTheSelectedIssue() async {
        let service = FakeAccessibilityService.demo()
        let (model, _) = makeModel(service)
        #expect(model.highlights.isEmpty)
        await model.runAudit()
        #expect(service.audits == [AccessibilityAuditOptions(contrast: true, largestText: false)])
        #expect(model.report?.count(.error) == 2)
        #expect(model.highlights.isEmpty)

        let duplicate = model.report!.issues.first { $0.check == "duplicate-label" }!
        model.select(duplicate)
        #expect(model.highlights.map(\.id) == ["duplicate-label-1/0", "duplicate-label-1/1"])
        #expect(model.highlights.map(\.kind) == [.issue(.warning), .issue(.warning)])
        #expect(model.highlights[0].frame == CGRect(x: 300, y: 200, width: 78, height: 44))
        // Selecting it again clears the selection.
        model.select(duplicate)
        #expect(model.selectedIssue == nil)

        model.showsAllIssues = true
        #expect(model.highlights.count == 5)
        #expect(Set(model.highlights.map(\.label)) == ["label-1", "contrast-1", "duplicate-label-1", "touch-target-1"])
    }

    @Test func showingAllGivesAnElementWithSeveralIssuesOneOutline() async {
        let edit = AccessibilityAuditElement(role: "Button", label: "Edit", frame: CGRect(x: 300, y: 200, width: 78, height: 44))
        func issue(_ id: String, _ severity: AccessibilitySeverity) -> AccessibilityIssue {
            AccessibilityIssue(id: id, check: "x", severity: severity, elements: [edit], title: id, why: "", fix: "")
        }
        let service = FakeAccessibilityService(
            report: AccessibilityAuditReport(issues: [issue("contrast-1", .error), issue("duplicate-label-1", .warning)], elementsChecked: 2)
        )
        let (model, _) = makeModel(service)
        await model.runAudit()
        model.showsAllIssues = true
        #expect(model.highlights.count == 1)
        #expect(model.highlights.first?.label == "contrast-1, duplicate-label-1")
        #expect(model.highlights.first?.kind == .issue(.error))
    }

    @Test func theLargestTextCheckIsPassedOnAndFailuresAreShown() async {
        let service = FakeAccessibilityService.demo()
        let (model, _) = makeModel(service)
        model.checksLargestText = true
        await model.runAudit()
        #expect(service.audits.last?.largestText == true)

        service.fail(with: "The screen could not be read.")
        await model.runAudit()
        #expect(model.errorMessage == "The screen could not be read.")
        // The earlier report stays on screen.
        #expect(model.report != nil)
    }

    @Test func aNewReportDropsASelectionThatIsGone() async {
        let service = FakeAccessibilityService.demo()
        let (model, _) = makeModel(service)
        await model.runAudit()
        model.select(model.report!.issues[0])
        service.setReport(AccessibilityAuditReport(issues: [], elementsChecked: 3))
        await model.runAudit()
        #expect(model.selectedIssueID == nil)
        #expect(model.highlights.isEmpty)
    }

    @Test func theNavigatorStepsJumpsByHeadingsAndOutlinesTheCurrentElement() async {
        let (model, _) = makeModel()
        model.section = .voiceOver
        await model.refreshStops()
        #expect(model.currentIndex == 0)
        #expect(model.current?.announcement == "Button")
        model.previous()
        #expect(model.currentIndex == 0)
        model.next()
        #expect(model.current?.announcement == "Welcome back, Heading")
        #expect(model.highlights == [
            AccessibilityHighlight(
                id: "voiceover/1", frame: CGRect(x: 24, y: 120, width: 200, height: 34),
                label: "Welcome back, Heading", kind: .voiceOver
            )
        ])
        model.last()
        #expect(model.current?.label == "By signing in you agree to the terms.")
        model.next()
        #expect(model.currentIndex == 8)
        model.previousHeading()
        #expect(model.currentIndex == 1)
        model.previousHeading()
        #expect(model.currentIndex == 1)
        model.first()
        model.nextHeading()
        #expect(model.currentIndex == 1)
        model.nextHeading()
        #expect(model.currentIndex == 1)
        model.select(stopAt: 6)
        #expect(model.current?.hint == "Double tap to toggle.")
        // The audit's outlines are not shown while the navigator is.
        model.section = .audit
        #expect(model.highlights.isEmpty)
    }

    @Test func activateTapsTheCentreAndReadsTheNewScreen() async {
        let service = FakeAccessibilityService.demo()
        let (model, _) = makeModel(service)
        model.section = .voiceOver
        await model.refreshStops()
        model.select(stopAt: 7)
        let opened = [VoiceOverStop(role: "Heading", frame: CGRect(x: 0, y: 100, width: 200, height: 40), label: "Help", announcement: "Help, Heading", isHeading: true)]
        service.openOnActivation(opened)
        await model.activate()
        #expect(service.activations == [CGPoint(x: 39, y: 415)])
        #expect(model.stops == opened)
        #expect(model.currentIndex == 0)
    }

    @Test func refreshKeepsTheCurrentElementWhenItIsStillThere() async {
        let service = FakeAccessibilityService.demo()
        let (model, _) = makeModel(service)
        model.section = .voiceOver
        await model.refreshStops()
        model.select(stopAt: 3)
        await model.refreshStops()
        #expect(model.currentIndex == 3)
    }

    @Test func speakReadsEachAnnouncementWhileOn() async {
        let (model, speaker) = makeModel()
        model.section = .voiceOver
        await model.refreshStops()
        model.next()
        #expect(speaker.spoken.isEmpty)
        model.speaks = true
        #expect(speaker.spoken == ["Welcome back, Heading"])
        model.next()
        #expect(speaker.spoken.last == "Name")
        model.speaks = false
        model.next()
        #expect(speaker.spoken.count == 2)
        #expect(speaker.stops >= 1)
    }

    @Test func aDeviceWithoutAnAccessibilityTreeSaysWhy() {
        let session = ScriptedSession(base: makeFakeSession(), capabilities: [.display, .touch])
        let (model, _) = makeModel(session: session)
        #expect(model.unsupportedReason?.contains("can’t read the accessibility elements") == true)
        let (supported, _) = makeModel()
        #expect(supported.unsupportedReason == nil)
    }
}
