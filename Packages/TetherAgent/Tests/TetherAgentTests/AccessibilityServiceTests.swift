import CoreGraphics
import Foundation
import Testing
import TetherAgent
import TetherCore
import TetherCoreTesting

/// The app's accessibility service runs the Rust core through the FFI; these check the trip
/// both ways on a fake device. The checks themselves are tested in the core.
@Suite("Accessibility service")
struct AccessibilityServiceTests {
    /// A 402×874 pt screen with an unlabeled icon button, a 30×30 button and two "Edit" buttons.
    private func makeSession() -> FakeSession {
        let session = FakeSession(device: FakeBackend.sampleDevices(backendID: "fake")[0], pixelSize: CGSize(width: 1206, height: 2622), scale: 3)
        session.setUITree(
            UIElement(
                role: "Application", label: "Planted", frame: CGRect(x: 0, y: 0, width: 402, height: 874),
                children: [
                    UIElement(role: "Button", identifier: "close", frame: CGRect(x: 346, y: 62, width: 44, height: 44)),
                    UIElement(role: "StaticText", label: "Profile", frame: CGRect(x: 24, y: 120, width: 200, height: 34), traits: ["header"]),
                    UIElement(role: "Button", label: "Edit", frame: CGRect(x: 300, y: 200, width: 78, height: 44)),
                    UIElement(role: "Button", label: "Edit", frame: CGRect(x: 300, y: 260, width: 78, height: 44)),
                    UIElement(role: "Button", label: "Help", frame: CGRect(x: 24, y: 400, width: 30, height: 30)),
                ]
            )
        )
        return session
    }

    @Test func theAuditFindsThePlantedProblems() async throws {
        let report = try await LiveAccessibilityService().audit(
            makeSession(), options: AccessibilityAuditOptions(contrast: false, largestText: false)
        )
        #expect(report.issues.map(\.id) == ["label-1", "duplicate-label-1", "touch-target-1"])
        let label = try #require(report.issues.first)
        #expect(label.severity == .error)
        #expect(label.elements == [AccessibilityAuditElement(role: "Button", identifier: "close", frame: CGRect(x: 346, y: 62, width: 44, height: 44))])
        #expect(report.issues[1].elements.count == 2)
        #expect(report.elementsChecked > 0)
        #expect(report.text.hasPrefix("Accessibility audit: 1 error"))
    }

    @Test func theNavigatorReadsInOrderAndActivatesWithATap() async throws {
        let session = makeSession()
        let service = LiveAccessibilityService()
        let stops = try await service.voiceOverStops(session)
        #expect(stops.map(\.announcement) == ["Button", "Profile, Heading", "Edit, Button", "Edit, Button", "Help, Button"])
        #expect(stops[1].isHeading)
        #expect(stops[4].activationPoint == CGPoint(x: 39, y: 415))

        try await service.activate(session, at: stops[4].activationPoint)
        #expect(session.events.contains(.touch(.began, CGPoint(x: 39, y: 415))))
    }

}
