import CoreGraphics
import Testing
import TetherCore
import TetherPrompts
import TetherPromptsTesting

struct AndroidPermissionTests {
    private let recognizer = PromptRecognizer()

    private func dialog(
        _ title: String, owner: String = "com.android.permissioncontroller",
        buttons: [(String, String)] = [("allow", "Allow"), ("deny", "Don’t allow")]
    ) -> UIElement {
        var children = [
            UIElement(role: "StaticText", label: title, identifier: "\(owner):id/permission_message",
                      frame: CGRect(x: 55, y: 150, width: 290, height: 100))
        ]
        for (index, button) in buttons.enumerated() {
            let (id, label) = button
            children.append(UIElement(
                role: "Button", label: label, identifier: "\(owner):id/permission_\(id)_button",
                frame: CGRect(x: 55, y: 300 + 60 * index, width: 290, height: 48)))
        }
        return UIElement(role: "Application", identifier: owner, frame: Trees.screen, children: children)
    }

    @Test func identifiesCommonPermissionsByTheirRequestAndNamesTheApp() throws {
        for (request, permission) in [
            ("access this device’s location", PromptPermission.location), ("take pictures and record video", .camera),
            ("record audio", .microphone), ("send you notifications", .notifications), ("access your contacts", .contacts),
            ("access photos and videos on this device", .photos), ("access your calendar", .calendars),
            ("access your physical activity", .motion), ("access music and audio on this device", .mediaLibrary),
            ("access photos, media, and files on your device", .storage), ("access nearby devices", .nearbyInteraction),
            ("access your phone call logs", .callLog), ("make and manage phone calls", .phone),
            ("send and view SMS messages", .sms), ("access sensor data about your vital signs", .bodySensors),
        ] {
            let tree = dialog("Allow Location Guide to \(request)?")
            let prompt = try #require(recognizer.recognize(tree, platform: .android))
            #expect(prompt.kind == .permission)
            #expect(prompt.permission == permission)
            #expect(prompt.app == "Location Guide")
            #expect(!prompt.needsPerson)
            #expect(try prompt.button(for: .accept).role == .allow)
            #expect(try prompt.button(for: .dismiss).role == .dontAllow)
        }
    }

    @Test func translatedButtonsUseResourceIDsRegardlessOfPosition() throws {
        let tree = dialog(
            "Autoriser Test à enregistrer des contenus audio ?", owner: "com.google.android.permissioncontroller",
            buttons: [("deny", "Refuser"), ("allow_one_time", "Cette fois-ci"), ("allow_foreground_only", "Lorsque l’appli est active")])
        let prompt = try #require(recognizer.recognize(tree, platform: .android))
        #expect(prompt.permission == .other)
        #expect(try prompt.button(for: .accept).role == .allowWhileUsing)
        #expect(try prompt.button(for: .dismiss).label == "Refuser")
        #expect(try prompt.button(for: .role(.allowOnce)).label == "Cette fois-ci")
        #expect(try prompt.button(for: .button("Cette fois-ci")).role == .allowOnce)
    }

    @Test func limitsPhotoAccessOnlyWhenRequested() throws {
        let tree = dialog("Allow Test to access photos and videos on this device?", buttons: [
            ("allow_selected", "Select photos"), ("allow_all", "Allow all"), ("deny", "Don’t allow"),
        ])
        let prompt = try #require(recognizer.recognize(tree, platform: .android))
        #expect(try prompt.button(for: .accept).role == .allowFullAccess)
        #expect(try prompt.button(for: .role(.limitAccess)).label == "Select photos")
        #expect(try prompt.button(for: .dismiss).role == .dontAllow)
    }

    @Test func aDisabledOrMissingDenyButtonCannotTurnDismissIntoAGrant() throws {
        var tree = dialog("Allow Test to record audio?", owner: "com.android.packageinstaller")
        tree.children[2].isEnabled = false
        let prompt = try #require(recognizer.recognize(tree, platform: .android))
        #expect(!prompt.buttons[1].isEnabled)
        #expect(throws: PromptError.noMatchingButton(.dismiss, prompt)) { try prompt.button(for: .dismiss) }
        tree.children.removeLast()
        let single = try #require(recognizer.recognize(tree, platform: .android))
        #expect(throws: PromptError.noMatchingButton(.dismiss, single)) { try single.button(for: .dismiss) }
    }

    @Test func rejectsAppImitationsOrdinaryAlertsAndUnknownActions() async {
        var spoofed = dialog("Allow Test to send you notifications?")
        spoofed.identifier = "dev.example.test"
        var secure = dialog("Allow Test to record audio?")
        secure.children.append(UIElement(role: "SecureTextField", frame: Trees.screen))
        var invalid = dialog("Allow Test to record audio?")
        invalid.children[1].frame = .zero
        invalid.children[2].frame.origin.y = -400
        for tree in [
            spoofed, secure, invalid, dialog("Allow Test to record audio?", buttons: [("unknown", "Allow")]),
            Trees.systemAlert(["Allow Test to record audio?"], buttons: ["Don’t allow", "Allow"]),
        ] {
            let session = ScriptedPromptSession(screens: [tree], platform: .android)
            await #expect(throws: PromptError.noPrompt) { try await PromptResponder(session: session).answer(.accept) }
            #expect(session.taps.isEmpty)
        }
    }

    @Test func confirmsTheTapUsingOnlyAndroidPermissionDialogs() async throws {
        let first = dialog("Allow Test to record audio?")
        let next = dialog("Allow Test to send you notifications?")
        let app = Trees.systemAlert(["Continue?"], buttons: ["No", "Yes"])
        let session = ScriptedPromptSession(screens: [first, next, app], platform: .android) { _, index in index + 1 }
        let responder = PromptResponder(session: session, settleTimeout: .seconds(1), checkInterval: .milliseconds(50)) { _ in }
        let answer = try await responder.answer(.accept)
        #expect(answer.next?.permission == .notifications)
        let dismiss = try await responder.answer(.dismiss)
        #expect(dismiss.next == nil)
        #expect(session.taps == [first.children[1].center, next.children[2].center])
    }
}
