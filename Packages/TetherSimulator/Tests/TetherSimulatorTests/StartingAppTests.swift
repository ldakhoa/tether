import Foundation
import Testing

@testable import TetherSimulator

/// A launched app is on screen before the accessibility service names it, and a read in between
/// gets the app that was in front before.
struct StartingAppTests {
    private typealias Process = SimulatorSession.GuestProcess
    private let now: TimeInterval = 1_000_000

    private func newer(than shown: Int32, _ processes: [Process]) -> Int32? {
        SimulatorSession.newerApplication(than: shown, among: processes, now: now)?.pid
    }

    @Test func anAppStartedAfterTheOneReadIsAwaited() {
        let old = Process(pid: 10, started: now - 60, isApplication: true)
        let launched = Process(pid: 20, started: now - 0.5, isApplication: true)
        #expect(newer(than: 10, [old, launched]) == 20)
        // The service names no app yet.
        #expect(newer(than: 0, [old, launched]) == 20)
        let remaining = SimulatorSession.newerApplication(than: 10, among: [old, launched], now: now)?.remaining
        #expect(remaining == .milliseconds(7500))
    }

    @Test func theAppReadIsTheNewestOrNoneStartedLately() {
        let old = Process(pid: 10, started: now - 60, isApplication: true)
        let launched = Process(pid: 20, started: now - 0.5, isApplication: true)
        #expect(newer(than: 20, [old, launched]) == nil)
        #expect(newer(than: 10, [old]) == nil)
        // Started long enough ago that it is not starting any more: its tree may just be empty.
        #expect(newer(than: 10, [old, Process(pid: 30, started: now - 9, isApplication: true)]) == nil)
        // Background processes that are not apps never hold a read up.
        #expect(newer(than: 10, [old, Process(pid: 40, started: now - 0.1, isApplication: false)]) == nil)
    }

    @Test func anAppStartedBeforeTheOneReadIsNotAwaited() {
        let earlier = Process(pid: 10, started: now - 2, isApplication: true)
        let shown = Process(pid: 20, started: now - 1, isApplication: true)
        #expect(newer(than: 20, [earlier, shown]) == nil)
    }

    @Test func onlyAnAppComingToTheFrontIsAwaited() {
        let shown = Process(pid: 10, started: now - 60, isApplication: true)
        // Started in the background, for a notification or on its own after boot.
        #expect(newer(than: 10, [shown, Process(pid: 20, started: now - 0.5, isApplication: true, isFocal: false)]) == nil)
        // A view service presented over the app being read: the share sheet, the photo picker.
        #expect(newer(than: 10, [shown, Process(pid: 30, started: now - 0.5, isApplication: true, isHidden: true)]) == nil)
    }

    @Test func anAppStartedBeforeHomeOrTheEndOfAnAppIsNotAwaited() {
        // Launched, then Home: the Home Screen is older than the app, which is still focal for a
        // moment after the press.
        let home = Process(pid: 10, started: now - 600, isApplication: true)
        let launched = Process(pid: 20, started: now - 1.5, isApplication: true)
        let after = { (input: TimeInterval) in
            SimulatorSession.newerApplication(than: 10, among: [home, launched], now: self.now, systemInput: input)?.pid
        }
        #expect(after(now - 0.5) == nil)
        // A press before the app began does not count against it.
        #expect(after(now - 2) == 20)
    }

    @Test func onlyAnAppsOwnExecutableCounts() {
        #expect(SimulatorSession.isApplicationExecutable("/Runtime/Applications/Preferences.app/Preferences"))
        #expect(SimulatorSession.isApplicationExecutable("/data/Containers/Bundle/Application/X/Demo.app/Demo"))
        #expect(!SimulatorSession.isApplicationExecutable("/data/Demo.app/PlugIns/Widget.appex/Widget"))
        #expect(!SimulatorSession.isApplicationExecutable("/System/Library/Frameworks/WebKit.framework/XPCServices/com.apple.WebKit.WebContent.xpc/com.apple.WebKit.WebContent"))
        #expect(!SimulatorSession.isApplicationExecutable("/usr/libexec/backboardd"))
        #expect(!SimulatorSession.isApplicationExecutable(nil))
    }

    @Test func viewServicesAreHidden() {
        #expect(SimulatorSession.isHidden(info: ["SBAppTags": ["hidden"]]))
        #expect(!SimulatorSession.isHidden(info: ["CFBundleIdentifier": "com.example.Demo"]))
        #expect(!SimulatorSession.isHidden(info: ["SBAppTags": ["other"]]))
    }

    @Test func processesOutsideASimulatorAreNone() {
        #expect(SimulatorSession.guestProcesses(near: getpid()).isEmpty)
        #expect(SimulatorSession.guestProcesses(near: 0).isEmpty)
    }
}
