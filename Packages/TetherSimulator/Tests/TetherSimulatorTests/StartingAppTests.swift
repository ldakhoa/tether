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

    @Test func anAppTheServiceHasNamedIsNotAwaited() {
        // Launched from the Home Screen: named once, then the system's permission question over
        // it makes the service name SpringBoard, older than the app, again.
        let home = Process(pid: 10, started: now - 600, isApplication: true)
        let launched = Process(pid: 20, started: now - 1, isApplication: true)
        #expect(SimulatorSession.newerApplication(than: 10, among: [home, launched], now: now, named: [10]) != nil)
        #expect(SimulatorSession.newerApplication(than: 10, among: [home, launched], now: now, named: [10, 20]) == nil)
        // An app named before does not hide a newer one the service has not named yet.
        let next = Process(pid: 30, started: now - 0.2, isApplication: true)
        #expect(SimulatorSession.newerApplication(than: 20, among: [home, launched, next], now: now, named: [20])?.pid == 30)
    }

    private func front(
        read: Int32, launchedAt: TimeInterval? = nil, namedSince: TimeInterval? = nil,
        coveredBy: (pid: Int32, at: TimeInterval)? = nil, focal: Bool = true, systemInput: TimeInterval = -.infinity
    ) -> Int32 {
        SimulatorSession.frontApplication(
            read: read, launched: launchedAt.map { (20, $0) }, namedSince: namedSince, coveredBy: coveredBy,
            launchedIsFocal: focal, systemInput: systemInput)
    }

    @Test func aProcessFoundOnTopOfTheLaunchedAppStandsForIt() {
        // The question came up before the service ever named the app, or was there before the
        // launch: the process the service names answered hit tests well after the launch.
        #expect(front(read: 10, launchedAt: now - 2, coveredBy: (10, now - 0.5)) == 20)
        // Another process than the one read, or found before the launch or right after it, when
        // the app in front before still answers.
        #expect(front(read: 10, launchedAt: now - 2, coveredBy: (11, now - 0.5)) == 10)
        #expect(front(read: 10, launchedAt: now - 2, coveredBy: (10, now - 3)) == 10)
        #expect(front(read: 10, launchedAt: now - 2, coveredBy: (10, now - 1.9)) == 10)
        // Not once the app has left the front.
        #expect(front(read: 10, launchedAt: now - 2, coveredBy: (10, now - 0.5), focal: false) == 10)
    }

    @Test func onlyAProcessOnTopWellAfterTheLaunchMayCoverIt() {
        let launch: (pid: Int32, at: TimeInterval) = (20, now - 2)
        #expect(SimulatorSession.mayCover(10, launched: launch, now: now, systemInput: -.infinity))
        // Right after the request the app in front before still answers hit tests.
        #expect(!SimulatorSession.mayCover(10, launched: (20, now - 0.3), now: now, systemInput: -.infinity))
        // Long after, the launch is no longer waited on.
        #expect(!SimulatorSession.mayCover(10, launched: (20, now - 30), now: now, systemInput: -.infinity))
        // Home or the end of an app since the launch; the app itself; no process named.
        #expect(!SimulatorSession.mayCover(10, launched: launch, now: now, systemInput: now - 1))
        #expect(!SimulatorSession.mayCover(20, launched: launch, now: now, systemInput: -.infinity))
        #expect(!SimulatorSession.mayCover(0, launched: launch, now: now, systemInput: -.infinity))
    }

    @Test func anotherProcessOverTheLaunchedAppStandsForIt() {
        // The service named the launched app after the launch, and names the system's process now.
        #expect(front(read: 10, launchedAt: now - 2, namedSince: now - 1) == 20)
        #expect(front(read: 20, launchedAt: now - 2, namedSince: now - 1) == 20)
    }

    @Test func aReadBeforeTheServiceCaughtUpIsOfTheAppItNames() {
        // Not named since the launch: the service may still name the app in front before, as when
        // an app in the background is brought back and the Home Screen is still named.
        #expect(front(read: 10, launchedAt: now - 2) == 10)
        #expect(front(read: 10, launchedAt: now - 2, namedSince: now - 30) == 10)
        // Nothing launched by this session.
        #expect(front(read: 10) == 10)
    }

    @Test func anAppThatLeftTheFrontIsNotStoodFor() {
        // Home, by the session or by a swipe, or the end of an app since the launch.
        #expect(front(read: 10, launchedAt: now - 2, namedSince: now - 1, systemInput: now - 0.5) == 10)
        #expect(front(read: 10, launchedAt: now - 2, namedSince: now - 1, focal: false) == 10)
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
