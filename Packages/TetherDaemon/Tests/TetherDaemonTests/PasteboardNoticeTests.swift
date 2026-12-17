import Testing
@testable import TetherDaemonCore

/// A Mac that gives each device to one person says once, as it starts, that Simulator shares this
/// Mac's clipboard with every simulator, when it does.
@Suite("Simulator's pasteboard sync on a Mac with sessions")
struct PasteboardNoticeTests {
    @Test func aMacWithSessionsAndTheSyncOnSaysSo() throws {
        let options = try DaemonOptions.parse(["--device-sessions"], environment: [:])
        let notice = try #require(DaemonPasteboardNotice.notice(options: options, syncs: { true }))
        #expect(notice.contains("can paste what was last copied on this Mac"))
        #expect(notice.contains("Automatically Sync Pasteboard"))
        #expect(notice.contains("PasteboardAutomaticSync -bool false"))
        #expect(notice.contains("Tether does not change it."))
    }

    @Test func nothingIsSaidWithTheSyncOffWithoutSessionsOrWithoutSimulators() throws {
        let sessions = try DaemonOptions.parse(["--device-sessions"], environment: [:])
        #expect(DaemonPasteboardNotice.notice(options: sessions, syncs: { false }) == nil)
        let alone = try DaemonOptions.parse([], environment: [:])
        #expect(DaemonPasteboardNotice.notice(options: alone, syncs: { true }) == nil)
        let android = try DaemonOptions.parse(["--device-sessions", "--android-only"], environment: [:])
        #expect(DaemonPasteboardNotice.notice(options: android, syncs: { true }) == nil)
        let demo = try DaemonOptions.parse(["--device-sessions", "--demo"], environment: [:])
        #expect(DaemonPasteboardNotice.notice(options: demo, syncs: { true }) == nil)
    }
}

/// What `tether serve` says about device sound as it starts.
@Suite("Device sound at the start")
struct SoundNoticeTests {
    @Test func soundIsOffUnlessAskedForAndTheStartSaysWhich() throws {
        let plain = try DaemonOptions.parse(["--web"], environment: [:])
        #expect(!plain.deviceSound)
        #expect(!plain.browserMicrophone)
        let input = try DaemonOptions.parse(["--web", "--browser-microphone"], environment: [:])
        #expect(input.browserMicrophone && !input.deviceSound)
        #expect(DaemonSoundNotice.notice(options: plain)?.hasPrefix("Device sound is off") == true)
        let on = try DaemonOptions.parse(["--web", "--device-sound"], environment: [:])
        #expect(on.deviceSound)
        #expect(!on.browserMicrophone)
        let notice = try #require(DaemonSoundNotice.notice(options: on))
        #expect(notice.hasPrefix("Device sound is on"))
        #expect(notice.contains("System Audio Recording Only"))
        #expect(try DaemonOptions.parse(["--web", "--device-sound", "--no-device-sound"], environment: [:]).deviceSound == false)
    }

    @Test func sessionsAndAndroidChangeWhatIsSaid() throws {
        let sessions = try DaemonOptions.parse(["--web", "--device-sound", "--device-sessions"], environment: [:])
        #expect(DaemonSoundNotice.notice(options: sessions)?.contains("only the person who holds it") == true)
        let android = try DaemonOptions.parse(["--web", "--device-sound", "--android-only"], environment: [:])
        #expect(DaemonSoundNotice.notice(options: android)?.contains("System Audio Recording") == false)
        // Without the page there is nobody to hear it, and nothing is said.
        #expect(DaemonSoundNotice.notice(options: try DaemonOptions.parse(["--device-sound"], environment: [:])) == nil)
    }
}
