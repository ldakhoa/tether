import CoreGraphics
import Testing
import TetherCore
@testable import TetherPrompts

/// Trees the live check captured from an iPhone 17 simulator on iOS 26.3.
struct CapturedTests {
    struct Expected: Sendable, CustomTestStringConvertible {
        var fixture: String
        var kind: PromptKind
        var permission: PromptPermission?
        var app: String?
        var buttons: [(String, PromptButtonRole)]
        var layout: PromptLayout
        var accept: String?
        var dismiss: String
        var testDescription: String { fixture }
    }

    static let fixture = "Prompts Fixture"

    static let prompts: [Expected] = [
        Expected(fixture: "notifications", kind: .permission, permission: .notifications, app: fixture,
                 buttons: [("Don’t Allow", .dontAllow), ("Allow", .allow)], layout: .pair, accept: "Allow", dismiss: "Don’t Allow"),
        Expected(fixture: "camera", kind: .permission, permission: .camera, app: fixture,
                 buttons: [("Don’t Allow", .dontAllow), ("Allow", .allow)], layout: .pair, accept: "Allow", dismiss: "Don’t Allow"),
        Expected(fixture: "microphone", kind: .permission, permission: .microphone, app: fixture,
                 buttons: [("Don’t Allow", .dontAllow), ("Allow", .allow)], layout: .pair, accept: "Allow", dismiss: "Don’t Allow"),
        Expected(fixture: "photos", kind: .permission, permission: .photos, app: fixture,
                 buttons: [("Limit Access…", .limitAccess), ("Allow Full Access", .allowFullAccess), ("Don’t Allow", .dontAllow)],
                 layout: .stack, accept: "Allow Full Access", dismiss: "Don’t Allow"),
        Expected(fixture: "photos-add-only", kind: .permission, permission: .photosAddOnly, app: fixture,
                 buttons: [("Don’t Allow", .dontAllow), ("Allow", .allow)], layout: .pair, accept: "Allow", dismiss: "Don’t Allow"),
        Expected(fixture: "contacts", kind: .permission, permission: .contacts, app: fixture,
                 buttons: [("Don’t Allow", .dontAllow), ("Continue", .continue)], layout: .pair, accept: "Continue", dismiss: "Don’t Allow"),
        Expected(fixture: "contacts-step2", kind: .permission, permission: .contacts, app: nil,
                 buttons: [("Select Contacts", .limitAccess), ("Share All 6 Contacts", .allowFullAccess)], layout: .sheet,
                 accept: "Share All 6 Contacts", dismiss: "Select Contacts"),
        Expected(fixture: "calendars", kind: .permission, permission: .calendars, app: fixture,
                 buttons: [("Allow Full Access", .allowFullAccess), ("Don’t Allow", .dontAllow)], layout: .stack,
                 accept: "Allow Full Access", dismiss: "Don’t Allow"),
        Expected(fixture: "reminders", kind: .permission, permission: .reminders, app: fixture,
                 buttons: [("Don’t Allow", .dontAllow), ("Allow", .allow)], layout: .pair, accept: "Allow", dismiss: "Don’t Allow"),
        Expected(fixture: "tracking", kind: .permission, permission: .tracking, app: fixture,
                 buttons: [("Ask App Not to Track", .dontAllow), ("Allow", .allow)], layout: .stack, accept: "Allow", dismiss: "Ask App Not to Track"),
        Expected(fixture: "speech", kind: .permission, permission: .speechRecognition, app: fixture,
                 buttons: [("Don’t Allow", .dontAllow), ("Allow", .allow)], layout: .pair, accept: "Allow", dismiss: "Don’t Allow"),
        Expected(fixture: "media-library", kind: .permission, permission: .mediaLibrary, app: fixture,
                 buttons: [("Don’t Allow", .dontAllow), ("Allow", .allow)], layout: .pair, accept: "Allow", dismiss: "Don’t Allow"),
        Expected(fixture: "location", kind: .permission, permission: .location, app: fixture,
                 buttons: [("Allow Once", .allowOnce), ("Allow While Using App", .allowWhileUsing), ("Don’t Allow", .dontAllow)],
                 layout: .stack, accept: "Allow While Using App", dismiss: "Don’t Allow"),
        Expected(fixture: "open-in-app", kind: .openInApp, permission: nil, app: fixture,
                 buttons: [("Cancel", .cancel), ("Open", .open)], layout: .pair, accept: "Open", dismiss: "Cancel"),
        Expected(fixture: "app-alert-two-buttons", kind: .appAlert, permission: nil, app: fixture,
                 buttons: [("Cancel", .cancel), ("Delete", .delete)], layout: .pair, accept: "Delete", dismiss: "Cancel"),
        Expected(fixture: "app-alert-three-buttons", kind: .appAlert, permission: nil, app: fixture,
                 buttons: [("Save", .other), ("Don't Save", .other), ("Cancel", .cancel)], layout: .stack, accept: nil, dismiss: "Cancel"),
        Expected(fixture: "app-action-sheet", kind: .appActionSheet, permission: nil, app: fixture,
                 buttons: [("Copy Link", .other), ("Email", .other), (PromptButton.dismissAreaLabel, .cancel)], layout: .sheet,
                 accept: nil, dismiss: PromptButton.dismissAreaLabel),
    ]

    @Test(arguments: prompts)
    func recognisesCapturedPrompt(_ expected: Expected) throws {
        let prompt = try #require(PromptRecognizer().recognize(try Trees.captured(expected.fixture)))
        #expect(prompt.kind == expected.kind)
        #expect(prompt.permission == expected.permission)
        #expect(prompt.app == expected.app)
        #expect(prompt.buttons.map(\.label) == expected.buttons.map(\.0))
        #expect(prompt.buttons.map(\.role) == expected.buttons.map(\.1))
        #expect(prompt.layout == expected.layout)
        #expect(prompt.title != nil)
        #expect(!prompt.needsPerson)
        // Every button's centre is on screen and inside the prompt, for tapping.
        for button in prompt.buttons where !button.isSynthetic {
            #expect(Trees.screen.contains(button.center))
            #expect(prompt.frame.contains(button.center))
        }
    }

    @Test(arguments: prompts)
    func acceptAndDismissPickTheRightButton(_ expected: Expected) throws {
        let prompt = try #require(PromptRecognizer().recognize(try Trees.captured(expected.fixture)))
        if let accept = expected.accept {
            #expect(try prompt.button(for: .accept).label == accept)
        } else {
            #expect(throws: PromptError.ambiguous(.accept, prompt)) { try prompt.button(for: .accept) }
        }
        #expect(try prompt.button(for: .dismiss).label == expected.dismiss)
    }

    @Test func titlesAndMessagesComeFromTheAlertText() throws {
        let camera = try #require(PromptRecognizer().recognize(try Trees.captured("camera")))
        #expect(camera.title == "“Prompts Fixture” would like to access the Camera.")
        #expect(camera.message == "The fixture asks for the camera to test the camera prompt.")
        #expect(camera.matchedText)

        // The photo preview's own texts sit outside the alert's width and are left out.
        let photos = try #require(PromptRecognizer().recognize(try Trees.captured("photos")))
        #expect(photos.title == "“Prompts Fixture” would like full access to your Photo Library.")
        #expect(photos.message == "The fixture asks for your photos to test the photos prompt.")

        let contacts = try #require(PromptRecognizer().recognize(try Trees.captured("contacts-step2")))
        #expect(contacts.title == "How do you want to share contacts?")

        let alert = try #require(PromptRecognizer().recognize(try Trees.captured("app-alert-two-buttons")))
        #expect(alert.title == "Delete Draft?")
        #expect(alert.message == "This draft will be removed from this device.")
    }

    @Test func locationChoicesByRole() throws {
        let prompt = try #require(PromptRecognizer().recognize(try Trees.captured("location")))
        #expect(try prompt.button(for: .role(.allowOnce)).label == "Allow Once")
        #expect(try prompt.button(for: PromptChoice("allowOnce")).label == "Allow Once")
        #expect(try prompt.button(for: .button("allow once")).label == "Allow Once")
        #expect(try prompt.button(for: .button("Don't Allow")).label == "Don’t Allow")
    }

    @Test func actionSheetDismissTapsOutsideTheMenu() throws {
        let prompt = try #require(PromptRecognizer().recognize(try Trees.captured("app-action-sheet")))
        let dismiss = try prompt.button(for: .dismiss)
        #expect(!prompt.frame.contains(dismiss.center))
        #expect(dismiss.center.y > Recognizer.statusBarHeight)
        #expect(try prompt.button(for: .button("Email")).label == "Email")
    }

    /// The same prompts captured again in later rounds of the live check.
    @Test(arguments: [
        ("location-once", PromptKind.permission), ("location-denied", .permission),
        ("app-alert-three-buttons-dismiss", .appAlert), ("app-action-sheet-dismiss", .appActionSheet),
    ])
    func recognisesRepeatCaptures(_ fixture: String, _ kind: PromptKind) throws {
        let prompt = try #require(PromptRecognizer().recognize(try Trees.captured(fixture)))
        #expect(prompt.kind == kind)
        #expect(try prompt.button(for: .dismiss).role == .cancel || prompt.button(for: .dismiss).role == .dontAllow)
    }

    @Test(arguments: ["none-home", "none-app", "face-id-scan"])
    func reportsNothingWhereNoPromptShows(_ fixture: String) throws {
        // face-id-scan: the simulator's Face ID scan is not in its accessibility tree at all;
        // only the app's uncovered elements are.
        #expect(PromptRecognizer().recognize(try Trees.captured(fixture)) == nil)
    }
}

typealias Recognizer = PromptRecognizer
