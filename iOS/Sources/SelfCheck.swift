import Darwin
import Foundation
import Network
import TetherRemoteClient
import UIKit

/// The live check, run by the app itself so that a real device needs no UI test runner (and so no
/// "Enable UI Automation" switch). Started only by the `-TetherSelfCheck` launch argument, never
/// from the UI. It does, in order: make sure the app is in front, find the Mac, pair with the code
/// (or the address given), open the device, wait for a frame, tap, scroll, press Home, read the
/// frame statistics, reconnect with only what was stored, and wait for a frame again. iOS suspends
/// an app that is not in front, and a suspended check prints nothing more, so leaving the front
/// ends the check at once with a line that says so. Each step prints one line to
/// standard output (`TETHER-CHECK <step> ok|failed <detail>`, see `SelfCheckLine`) and the run
/// ends with `TETHER-CHECK done passed|failed`, after which the process ends so that
/// `devicectl device process launch --console` and `simctl launch --console` return.
///
/// The sequencing, the timeouts and the line format are in `SelfCheckRunner`
/// (TetherRemoteClient, unit tested); this file holds the steps, which need a live Mac.
@MainActor
final class SelfCheck {
    private let model: AppModel
    private let launch: LaunchOptions
    private let began = ContinuousClock.now
    private let launchedAt = SelfCheck.processStart() ?? Date()

    private var endpoint: NWEndpoint?
    private var session: RemoteSession?
    private var mirror: MirrorModel?
    private var openedAt: ContinuousClock.Instant?
    private var reconnectedAt: ContinuousClock.Instant?
    private var backgroundObserver: (any NSObjectProtocol)?

    private static let frontAdvice = "Wake and unlock the device and leave Tether in front until the check ends, about a minute."

    init(model: AppModel) {
        self.model = model
        launch = model.launch
    }

    /// Runs every step, prints the last line, and ends the process.
    func runAndExit() async {
        // The check lasts about a minute: do not let the device's own timer lock the screen in it.
        UIApplication.shared.isIdleTimerDisabled = true
        endWhenSentToTheBackground()
        let runner = SelfCheckRunner(steps: steps(), emit: { line in
            print(line)
            fflush(stdout)
        })
        let passed = await runner.run()
        // Let the last line leave the process before it ends.
        try? await Task.sleep(for: .milliseconds(500))
        exit(passed ? 0 : 1)
    }

    /// A check that iOS has suspended looks, from the Mac, like one that hangs. So when the app is
    /// sent to the background, say that while there is still time, and end the process.
    private func endWhenSentToTheBackground() {
        let launchedAt = launchedAt
        let advice = Self.frontAdvice
        backgroundObserver = NotificationCenter.default.addObserver(
            forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main
        ) { _ in
            let after = String(format: "%.1f", Date().timeIntervalSince(launchedAt))
            let cause = "the device locked, its screen turned off, or another app was opened"
            let reason = "Tether left the front \(after) s after launch: \(cause). \(advice)"
            print(SelfCheckLine.failed("foreground", reason))
            print(SelfCheckLine.done(passed: false))
            fflush(stdout)
            exit(1)
        }
    }

    // MARK: Steps

    private func steps() -> [SelfCheckStep] {
        let pause = Duration.seconds(launch.selfCheckPause)
        let network: @Sendable () async -> String? = { [weak self] in
            await self?.networkRefusal(error: nil)
        }
        return [
            SelfCheckStep("foreground", timeout: .seconds(5)) { [self] in try await front() },
            SelfCheckStep("discover", timeout: .seconds(30), timeoutHint: network) { [self] in try await discover() },
            SelfCheckStep("pair", timeout: .seconds(25), timeoutHint: network) { [self] in try await pair() },
            SelfCheckStep("open", timeout: .seconds(20), timeoutHint: { "The Mac has not listed the device named with -TetherDevice." }) { [self] in
                try await openDevice()
            },
            SelfCheckStep("first-frame", timeout: .seconds(30), pauseAfter: .seconds(1)) { [self] in
                try await firstFrame(since: launchedAtInstant, text: "after launch")
            },
            SelfCheckStep("tap", timeout: .seconds(10), pauseAfter: pause) { [self] in try await tap() },
            SelfCheckStep("scroll", timeout: .seconds(40)) { [self] in try await scroll() },
            SelfCheckStep("home", timeout: .seconds(10), pauseAfter: pause) { [self] in try await home() },
            SelfCheckStep("stats", timeout: .seconds(10)) { [self] in try await statistics() },
            SelfCheckStep("reconnect", timeout: .seconds(60), timeoutHint: network) { [self] in try await reconnect() },
            SelfCheckStep("reconnect-frame", timeout: .seconds(30)) { [self] in
                try await firstFrame(since: reconnectedAt ?? began, text: "after reconnecting")
            },
        ]
    }

    /// The monotonic instant the process started, derived from its start date.
    private var launchedAtInstant: ContinuousClock.Instant {
        .now - .seconds(max(0, Date().timeIntervalSince(launchedAt)))
    }

    private func credentials() throws -> ClientCredentials {
        guard let credentials = model.credentials else {
            throw SelfCheckFailure("the app could not start: \(model.setupError ?? "no credentials")")
        }
        return credentials
    }

    /// The check only runs while Tether is in front. A launch on a device whose screen is off, or
    /// under another app, starts the app in the background, where iOS suspends it within seconds:
    /// so this step decides within one second, while the app can still say what is wrong.
    private func front() async throws -> String {
        let started = ContinuousClock.now
        let first = UIApplication.shared.applicationState
        for _ in 0..<20 {
            if UIApplication.shared.applicationState == .active {
                return "Tether is in front (\(seconds(since: started)) s after the check began)"
            }
            try await Task.sleep(for: .milliseconds(50))
        }
        let now = UIApplication.shared.applicationState
        throw SelfCheckFailure("Tether was launched but is not in front (state \(Self.name(now)), at first \(Self.name(first))). \(Self.frontAdvice)")
    }

    private static func name(_ state: UIApplication.State) -> String {
        switch state {
        case .active: "active"
        case .inactive: "inactive"
        case .background: "background"
        @unknown default: "unknown"
        }
    }

    private func discover() async throws -> String {
        _ = try credentials()
        guard launch.device != nil else { throw SelfCheckFailure("no -TetherDevice was given") }
        if let host = launch.host {
            endpoint = host
            return "address given with -TetherHost, no discovery needed"
        }
        guard let name = launch.selfCheckMac else {
            throw SelfCheckFailure("give either -TetherHost <address> or -TetherSelfCheckMac <name>")
        }
        let started = ContinuousClock.now
        while true {
            if let mac = model.discovered.first(where: { $0.name == name }) {
                endpoint = mac.endpoint
                return "found over Bonjour after \(seconds(since: started)) s"
            }
            try await Task.sleep(for: .milliseconds(100))
        }
    }

    private func pair() async throws -> String {
        guard let code = launch.pairCode else { throw SelfCheckFailure("no -TetherPairCode was given") }
        guard let endpoint else { throw SelfCheckFailure("no Mac was found to pair with") }
        let started = ContinuousClock.now
        do {
            session = try await RemoteSession.pair(code: remoteNormalizeCode(input: code), at: endpoint, credentials: try credentials())
        } catch {
            throw SelfCheckFailure(describe(error))
        }
        return "paired in \(seconds(since: started)) s"
    }

    private func openDevice() async throws -> String {
        guard let session, let wanted = launch.device else { throw SelfCheckFailure("there is no session") }
        var found: RemoteDevice?
        for await devices in session.deviceUpdates() {
            if let device = devices.first(where: { $0.id == wanted || $0.name == wanted }) {
                found = device
                break
            }
        }
        guard let device = found else { throw SelfCheckFailure("the Mac does not list the device named with -TetherDevice") }
        guard device.state == .booted else { throw SelfCheckFailure("the device is not booted (\(device.state.title))") }
        let mirror = MirrorModel(deviceID: device.id)
        self.mirror = mirror
        openedAt = .now
        await mirror.start(session: session)
        if case .ended(let reason) = mirror.status { throw SelfCheckFailure("the stream did not start: \(reason)") }
        return "stream started"
    }

    /// Waits for the first keyframe to be displayed; the time is counted from `since`.
    private func firstFrame(since: ContinuousClock.Instant, text: String) async throws -> String {
        guard let mirror else { throw SelfCheckFailure("no device is open") }
        let opened = openedAt ?? began
        while true {
            switch mirror.status {
            case .live:
                return "\(seconds(since: since)) s \(text), \(seconds(since: opened)) s after the stream was opened"
            case .ended(let reason):
                throw SelfCheckFailure("the picture stopped: \(reason)")
            case .starting:
                try await Task.sleep(for: .milliseconds(50))
            }
        }
    }

    private func tap() async throws -> String {
        guard let mirror else { throw SelfCheckFailure("no device is open") }
        let point = launch.selfCheckTap
        mirror.send([MirrorGeometry.touch(finger: 0, phase: .began, at: point)])
        try await Task.sleep(for: .milliseconds(80))
        mirror.send([MirrorGeometry.touch(finger: 0, phase: .ended, at: point)])
        return String(format: "tapped at %.3f,%.3f", point.x, point.y)
    }

    /// Three slow swipes up and down, then the statistics of the seconds in which frames arrived.
    private func scroll() async throws -> String {
        guard let mirror else { throw SelfCheckFailure("no device is open") }
        let low = CGPoint(x: 0.5, y: 0.72)
        let high = CGPoint(x: 0.5, y: 0.28)
        for _ in 0..<3 {
            try await swipe(from: low, to: high, on: mirror)
            try await swipe(from: high, to: low, on: mirror)
        }
        // The statistics are read once a second; let the last second be counted.
        try await Task.sleep(for: .milliseconds(1300))
        guard let summary = mirror.activity.summary else {
            throw SelfCheckFailure("no frames arrived while scrolling")
        }
        return summary.text
    }

    private func swipe(from start: CGPoint, to end: CGPoint, on mirror: MirrorModel) async throws {
        mirror.send([MirrorGeometry.touch(finger: 0, phase: .began, at: start)])
        try await Task.sleep(for: .milliseconds(100))
        let moves = 25
        for step in 1...moves {
            let t = Double(step) / Double(moves)
            let point = CGPoint(x: start.x + (end.x - start.x) * t, y: start.y + (end.y - start.y) * t)
            mirror.send([MirrorGeometry.touch(finger: 0, phase: .moved, at: point)])
            try await Task.sleep(for: .milliseconds(40))
        }
        mirror.send([MirrorGeometry.touch(finger: 0, phase: .ended, at: end)])
        try await Task.sleep(for: .milliseconds(300))
    }

    private func home() async throws -> String {
        guard let mirror else { throw SelfCheckFailure("no device is open") }
        mirror.press(.home)
        return "pressed Home"
    }

    private func statistics() async throws -> String {
        guard let mirror else { throw SelfCheckFailure("no device is open") }
        // Let the second after Home be counted.
        try await Task.sleep(for: .milliseconds(1300))
        return mirror.activity.summary?.text ?? "no frames in the last seconds"
    }

    /// Closes the session and opens a new one with only what the first one stored: no code.
    private func reconnect() async throws -> String {
        guard let session, let wanted = launch.device else { throw SelfCheckFailure("there is no session") }
        let credentials = try credentials()
        let macID = session.mac.id
        mirror?.stop()
        session.close()
        self.session = nil
        mirror = nil
        try await Task.sleep(for: .milliseconds(500))

        guard let mac = credentials.pairedMac(id: macID) else {
            throw SelfCheckFailure("the pairing was not stored, so there is nothing to reconnect with")
        }
        let started = ContinuousClock.now
        let address: NWEndpoint
        if let host = launch.host {
            address = host
        } else {
            // The Mac's service may need a moment to show up again.
            var found: NWEndpoint?
            while found == nil {
                found = model.discovered.first { $0.id == macID }?.endpoint
                if found == nil { try await Task.sleep(for: .milliseconds(100)) }
            }
            address = found!
        }
        let reopened: RemoteSession
        do {
            reopened = try await RemoteSession.connect(to: mac, at: address, credentials: credentials)
        } catch {
            throw SelfCheckFailure(describe(error))
        }
        self.session = reopened
        reconnectedAt = started

        var device: RemoteDevice?
        for await devices in reopened.deviceUpdates() {
            if let match = devices.first(where: { $0.id == wanted || $0.name == wanted }) { device = match; break }
        }
        guard let device else { throw SelfCheckFailure("the Mac does not list the device after reconnecting") }
        let reopenedMirror = MirrorModel(deviceID: device.id)
        mirror = reopenedMirror
        openedAt = .now
        await reopenedMirror.start(session: reopened)
        if case .ended(let reason) = reopenedMirror.status { throw SelfCheckFailure("the stream did not start: \(reason)") }
        return "reconnected with the stored pairing and no code in \(seconds(since: started)) s"
    }

    // MARK: Helpers

    /// An error as a reason, with the local-network advice when that may be the cause.
    private func describe(_ error: any Error) -> String {
        let text = error.localizedDescription
        if let advice = networkRefusal(error: text) { return "\(text) \(advice)" }
        return text
    }

    private func networkRefusal(error: String?) -> String? {
        SelfCheckLine.networkRefusal(browserProblem: model.browserProblem, error: error)
    }

    /// Seconds since `instant`, to a tenth.
    private func seconds(since instant: ContinuousClock.Instant) -> String {
        let elapsed = ContinuousClock.now - instant
        return String(format: "%.1f", Double(elapsed.components.seconds) + Double(elapsed.components.attoseconds) / 1e18)
    }

    /// When this process started, so the first frame can be timed from launch.
    private static func processStart() -> Date? {
        var info = kinfo_proc()
        var size = MemoryLayout<kinfo_proc>.stride
        var name: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_PID, getpid()]
        guard sysctl(&name, UInt32(name.count), &info, &size, nil, 0) == 0 else { return nil }
        let start = info.kp_proc.p_un.__p_starttime
        return Date(timeIntervalSince1970: Double(start.tv_sec) + Double(start.tv_usec) / 1_000_000)
    }
}
