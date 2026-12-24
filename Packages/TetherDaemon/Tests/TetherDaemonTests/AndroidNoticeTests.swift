import Testing
import TetherCore

@testable import TetherDaemonCore

/// `tether serve --android-only` warns once, as it starts, when the Android SDK cannot run
/// emulators, and says nothing when Android is not asked for or the SDK is fine.
@Suite("Android SDK at the start")
struct AndroidNoticeTests {
    private let missing: [(backend: String, availability: BackendAvailability)] = [
        (
            "Android",
            .unavailable(
                reason: "The Android SDK at /Users/someone/empty has no emulator.",
                recovery: "Install the Android Emulator from Android Studio's SDK Manager.")
        ),
        ("Android devices", .available),
    ]

    @Test func anAndroidOnlyMacWithoutAnEmulatorNamesTheFirstMissingPieceAndTheDoctor() throws {
        let options = try DaemonOptions.parse(["--android-only"], environment: [:])
        let notice = try #require(DaemonAndroidNotice.notice(options: options, availability: missing, ignoredSetting: nil))
        #expect(notice.hasPrefix("The Android SDK at /Users/someone/empty has no emulator."))
        #expect(notice.contains("Install the Android Emulator from Android Studio's SDK Manager."))
        #expect(notice.contains("tether-fleet doctor android"))
    }

    @Test func nothingIsSaidWhenTheSDKIsFineOrAndroidIsNotAskedFor() throws {
        let android = try DaemonOptions.parse(["--android-only"], environment: [:])
        #expect(DaemonAndroidNotice.notice(options: android, availability: [("Android", .available)], ignoredSetting: nil) == nil)
        let everything = try DaemonOptions.parse([], environment: [:])
        #expect(DaemonAndroidNotice.notice(options: everything, availability: missing, ignoredSetting: "ANDROID_HOME names /x.") == nil)
        let demo = try DaemonOptions.parse(["--android-only", "--demo"], environment: [:])
        #expect(DaemonAndroidNotice.notice(options: demo, availability: missing, ignoredSetting: "ANDROID_HOME names /x.") == nil)
    }

    @Test func aNamedAdbThatCannotRunIsSaidWhereAndroidIsServed() throws {
        let problem = (reason: "It cannot run.", recovery: "Correct it.")
        let mac = try DaemonOptions.parse([], environment: [:])
        #expect(DaemonAndroidNotice.adbNotice(options: mac, problem: problem) == "It cannot run. Correct it.")
        #expect(DaemonAndroidNotice.adbNotice(options: mac, problem: nil) == nil)
        for arguments in [["--demo"], ["--platforms", "ios"]] {
            let options = try DaemonOptions.parse(arguments, environment: [:])
            #expect(DaemonAndroidNotice.adbNotice(options: options, problem: problem) == nil)
        }
    }

    @Test func aVariableNamingAFolderWithoutAnEmulatorIsSaidWhenAnotherSDKIsUsed() throws {
        let options = try DaemonOptions.parse(["--android-only"], environment: [:])
        let note = "ANDROID_HOME names /Users/someone/empty, which has no emulator, so Tether uses the Android SDK at /Users/someone/Library/Android/sdk instead."
        let notice = try #require(DaemonAndroidNotice.notice(options: options, availability: [("Android", .available)], ignoredSetting: note))
        #expect(notice.hasPrefix(note))
        #expect(notice.hasSuffix("tether-fleet doctor android to see everything Android needs on this Mac."))
    }
}
