import CoreGraphics
import Testing
import TetherCore
@testable import TetherPrompts

/// Prompts a simulator cannot raise (passcode, Apple Account, purchase, Allow Paste, VPN,
/// profile, the Face ID permission), recognised from made-up trees in SpringBoard's alert shape
/// with the system's English wording. None of these trees was captured.
struct TextOnlyTests {
    let recognizer = PromptRecognizer()

    @Test func passcodeKeypadIsRecognisedByStructure() throws {
        var keys: [UIElement] = []
        let labels = ["1", "2 ABC", "3 DEF", "4 GHI", "5 JKL", "6 MNO", "7 PQRS", "8 TUV", "9 WXYZ", "0"]
        for (index, label) in labels.enumerated() {
            let column = index == 9 ? 1 : index % 3
            let row = index == 9 ? 3 : index / 3
            keys.append(UIElement(role: "Button", label: label, frame: CGRect(x: 60 + CGFloat(column) * 100, y: 400 + CGFloat(row) * 95, width: 80, height: 80)))
        }
        // In a language the vocabulary lacks: still a passcode, from the keypad alone.
        let title = UIElement(role: "StaticText", label: "Code eingeben", frame: CGRect(x: 120, y: 200, width: 160, height: 24))
        let tree = UIElement(role: "Application", frame: Trees.screen, children: [title] + keys + Trees.statusBar())
        let prompt = try #require(recognizer.recognize(tree))
        #expect(prompt.kind == .passcode)
        #expect(prompt.layout == .keypad)
        #expect(prompt.needsPerson)
        #expect(!prompt.matchedText)
        #expect(throws: PromptError.needsPerson(prompt)) { try prompt.button(for: .accept) }
    }

    @Test func passwordFieldInASystemPromptIsAnAccountSignIn() throws {
        let field = UIElement(role: "SecureTextField", label: "Password", frame: CGRect(x: 71, y: 455, width: 260, height: 26))
        // Unknown language, so only the secure field says what it is.
        let tree = Trees.systemAlert(["Connexion requise", "Saisissez le mot de passe."], buttons: ["Annuler", "Connexion"], extra: [field])
        let prompt = try #require(recognizer.recognize(tree))
        #expect(prompt.kind == .appleAccount)
        #expect(prompt.needsPerson)
        #expect(throws: PromptError.needsPerson(prompt)) { try prompt.button(for: .dismiss) }
    }

    @Test func appleAccountSignInByText() throws {
        let tree = Trees.systemAlert(["Sign In to the App Store", "Enter the password for your Apple Account."], buttons: ["Cancel", "Sign In"])
        let prompt = try #require(recognizer.recognize(tree))
        #expect(prompt.kind == .appleAccount)
        #expect(prompt.buttons.map(\.role) == [.cancel, .signIn])
        #expect(prompt.needsPerson)
    }

    @Test func purchaseSheetByText() throws {
        // The App Store's sheet: no alert-shaped buttons, just its text over SpringBoard.
        let text = UIElement(role: "StaticText", label: "Confirm with Side Button", frame: CGRect(x: 100, y: 760, width: 200, height: 22))
        let tree = UIElement(role: "Application", frame: Trees.screen, children: [text] + Trees.statusBar())
        let prompt = try #require(recognizer.recognize(tree))
        #expect(prompt.kind == .purchase)
        #expect(prompt.needsPerson)
    }

    @Test func faceIDScanByTextOnADeviceThatShowsIt() throws {
        let text = UIElement(role: "StaticText", label: "Face ID", frame: CGRect(x: 150, y: 400, width: 100, height: 30))
        let tree = UIElement(role: "Application", frame: Trees.screen, children: [text] + Trees.statusBar())
        let prompt = try #require(recognizer.recognize(tree))
        #expect(prompt.kind == .biometric)
        #expect(prompt.needsPerson)
    }

    @Test func faceIDPermissionIsAPermissionNotAScan() throws {
        let tree = Trees.systemAlert(["Do you want to allow “Bank” to use Face ID?", "Sign in quickly."], buttons: ["Don’t Allow", "OK"])
        let prompt = try #require(recognizer.recognize(tree))
        #expect(prompt.kind == .permission)
        #expect(prompt.permission == .faceID)
        #expect(prompt.app == "Bank")
        #expect(!prompt.needsPerson)
        #expect(try prompt.button(for: .accept).label == "OK")
    }

    @Test func anAppTalkingAboutFaceIDIsItsOwnAlert() throws {
        let tree = Trees.systemAlert(["Turn on Face ID?", "Unlock the app with your face."], buttons: ["Not Now", "Turn On"], appLabel: "Bank")
        let prompt = try #require(recognizer.recognize(tree))
        #expect(prompt.kind == .appAlert)
        #expect(!prompt.needsPerson)
        #expect(try prompt.button(for: .accept).label == "Turn On")
        #expect(try prompt.button(for: .dismiss).label == "Not Now")
    }

    @Test func allowPaste() throws {
        let tree = Trees.systemAlert(["“Notes” would like to paste from “Safari”", "Do you want to allow this?"], buttons: ["Don’t Allow Paste", "Allow Paste"], pair: false)
        let prompt = try #require(recognizer.recognize(tree))
        #expect(prompt.kind == .allowPaste)
        #expect(prompt.app == "Notes")
        #expect(try prompt.button(for: .accept).label == "Allow Paste")
        #expect(try prompt.button(for: .dismiss).label == "Don’t Allow Paste")
    }

    @Test func vpnAndProfile() throws {
        let vpn = try #require(recognizer.recognize(Trees.systemAlert(["“Tunnel” Would Like to Add VPN Configurations", "All network activity may be filtered."], buttons: ["Allow", "Don’t Allow"])))
        #expect(vpn.kind == .vpn)
        #expect(try vpn.button(for: .accept).label == "Allow")
        #expect(try vpn.button(for: .dismiss).label == "Don’t Allow")

        let profile = try #require(recognizer.recognize(Trees.systemAlert(["This website is trying to download a configuration profile. Do you want to allow this?"], buttons: ["Ignore", "Allow"])))
        #expect(profile.kind == .profile)
        #expect(try profile.button(for: .dismiss).label == "Ignore")
    }

    @Test func otherPermissionsByText() throws {
        let cases: [(String, PromptPermission)] = [
            ("Allow “Maps” to also use your location even when you are not using the app?", .locationAlways),
            ("“Radio” would like to find and connect to devices on your local network.", .localNetwork),
            ("“Watch” would like to use Bluetooth", .bluetooth),
            ("“Steps” would like to access your Motion & Fitness Activity", .motion),
            ("“Alarm” Would Like to Send You Critical Alerts", .criticalAlerts),
            ("“Photos” would like to add to your Photos", .photosAddOnly),
        ]
        for (title, permission) in cases {
            let prompt = try #require(recognizer.recognize(Trees.systemAlert([title, "Why the app asks."], buttons: ["Don’t Allow", "Allow"])))
            #expect(prompt.kind == .permission)
            #expect(prompt.permission == permission, "\(title)")
        }
    }

    @Test func unknownLanguageSystemPromptFallsBackToPositions() throws {
        let pair = try #require(recognizer.recognize(Trees.systemAlert(["„App“ möchte auf die Kamera zugreifen", "Grund."], buttons: ["Nicht erlauben", "Erlauben"])))
        #expect(pair.kind == .systemAlert)
        #expect(!pair.matchedText)
        #expect(pair.buttons.allSatisfy { $0.role == .other })
        #expect(try pair.button(for: .accept).label == "Erlauben")
        #expect(try pair.button(for: .dismiss).label == "Nicht erlauben")

        let column = try #require(recognizer.recognize(Trees.systemAlert(["Standort?", "Grund."], buttons: ["Einmal erlauben", "Beim Verwenden der App erlauben", "Nicht erlauben"])))
        #expect(column.layout == .stack)
        #expect(throws: PromptError.ambiguous(.accept, column)) { try column.button(for: .accept) }
        #expect(try column.button(for: .dismiss).label == "Nicht erlauben")
    }

    @Test func unknownLanguageAppAlertNeedsALabelToAccept() throws {
        let prompt = try #require(recognizer.recognize(Trees.systemAlert(["Entwurf löschen?", "Text."], buttons: ["Abbrechen", "Löschen"], appLabel: "Notes")))
        #expect(prompt.kind == .appAlert)
        #expect(prompt.app == "Notes")
        // Two buttons with unknown roles: accept cannot tell which; dismiss uses the left one.
        #expect(throws: PromptError.ambiguous(.accept, prompt)) { try prompt.button(for: .accept) }
        #expect(try prompt.button(for: .dismiss).label == "Abbrechen")
    }

    @Test func singleButtonAlertDismissesWithItsButton() throws {
        let prompt = try #require(recognizer.recognize(Trees.systemAlert(["Saved", "Your file was saved."], buttons: ["OK"], appLabel: "Files")))
        #expect(try prompt.button(for: .accept).label == "OK")
        #expect(try prompt.button(for: .dismiss).label == "OK")
    }

    @Test func appFullWidthButtonsAreNotAnAlert() throws {
        // An onboarding screen: a centred "Continue" under centred text, the width of the screen.
        let text = UIElement(role: "StaticText", label: "Welcome", frame: CGRect(x: 141, y: 650, width: 120, height: 30))
        let button = UIElement(role: "Button", label: "Continue", frame: CGRect(x: 20, y: 700, width: 362, height: 50))
        let tree = UIElement(role: "Application", label: "Onboarding", frame: Trees.screen, children: [text, button])
        #expect(recognizer.recognize(tree) == nil)
    }

    @Test func vocabularyNormalisesApostrophesAndEllipses() {
        let english = PromptVocabulary.english
        #expect(english.role(ofButton: "Don’t Allow") == .dontAllow)
        #expect(english.role(ofButton: "DON'T ALLOW") == .dontAllow)
        #expect(english.role(ofButton: "Limit Access…") == .limitAccess)
        #expect(english.role(ofButton: "Share All 1,204 Contacts") == .allowFullAccess)
        #expect(english.role(ofButton: "Frobnicate") == nil)
    }

    @Test func choiceParsing() {
        #expect(PromptChoice("accept") == .accept)
        #expect(PromptChoice("Dismiss") == .dismiss)
        #expect(PromptChoice("allowOnce") == .role(.allowOnce))
        #expect(PromptChoice("Allow Once") == .button("Allow Once"))
    }
}
