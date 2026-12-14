import CoreAudio
import Foundation
import Synchronization
import Testing
import TetherCore
@testable import TetherSimulator

/// A simulator's sound capture over a stand-in for Core Audio: no test here creates a real tap,
/// which would ask this Mac for the System Audio Recording permission.
@Suite("Simulator sound")
struct SimulatorSoundTests {
    static let udid = "00000000-0000-0000-0000-00000000A001"

    static func table(apps: [pid_t] = [210], extra: [MacProcess] = []) -> [MacProcess] {
        [
            MacProcess(pid: 1, parent: 0, name: "launchd", arguments: []),
            MacProcess(pid: 100, parent: 1, name: "launchd_sim", arguments: [
                "launchd_sim", "/Users/someone/Library/Developer/CoreSimulator/Devices/\(udid)/data/var/run/launchd_bootstrap.plist",
            ]),
            MacProcess(pid: 300, parent: 1, name: "launchd_sim", arguments: [
                "launchd_sim", "/Users/someone/Library/Developer/CoreSimulator/Devices/00000000-0000-0000-0000-00000000A002/data/x",
            ]),
            MacProcess(pid: 110, parent: 100, name: "SpringBoard", arguments: []),
            MacProcess(pid: 310, parent: 300, name: "SpringBoard", arguments: []),
            MacProcess(pid: 400, parent: 1, name: "Music", arguments: []),
        ] + apps.map { MacProcess(pid: $0, parent: 110, name: "Lakeside", arguments: []) } + extra
    }

    @Test func findsOnlyTheSimulatorsOwnProcesses() {
        #expect(SimulatorProcesses.members(ofDevice: Self.udid, in: Self.table()) == [100, 110, 210])
        #expect(SimulatorProcesses.members(ofDevice: "00000000-0000-0000-0000-00000000A003", in: Self.table()).isEmpty)
    }

    @Test func tapsTheSimulatorMutedAndFollowsItsApps() async throws {
        let tapping = FakeTapping()
        let table = Mutex(Self.table())
        let capture = SimulatorSoundCapture(
            udid: Self.udid, name: "Test iPhone", tapping: tapping, processes: { table.withLock { $0 } },
            rescan: .milliseconds(10), silenceLimit: .seconds(60))
        #expect(capture.mutesTheMac)
        let heard = Mutex(0)
        let ended = Mutex<[String]>([])
        try await capture.start(deliver: { _ in heard.withLock { $0 += 1 } },
                                ended: { error in ended.withLock { $0.append(error?.localizedDescription ?? "") } })
        let tap = try #require(tapping.last)
        #expect(tap.processes == [100, 110, 210])
        tap.play([0.25, 0.25])
        #expect(heard.withLock { $0 } == 1)

        // An app starts: the tap takes it in.
        table.withLock { $0 = Self.table(apps: [210, 220]) }
        try await waitFor { tap.processes == [100, 110, 210, 220] }

        // The simulator shuts down: the capture ends and says why.
        table.withLock { $0 = [] }
        try await waitFor { !ended.withLock { $0 }.isEmpty }
        #expect(ended.withLock { $0 } == [SimulatorSoundWording.notRunning("Test iPhone")])
        #expect(tap.stopped)
    }

    @Test func stoppingRemovesTheTap() async throws {
        let tapping = FakeTapping()
        let capture = SimulatorSoundCapture(udid: Self.udid, name: "Test iPhone", tapping: tapping, processes: { Self.table() })
        try await capture.start(deliver: { _ in }, ended: { _ in })
        let tap = try #require(tapping.last)
        #expect(!tap.stopped)
        await capture.stop()
        #expect(tap.stopped)
    }

    @Test func aSimulatorThatIsNotRunningGivesNoSound() async {
        let capture = SimulatorSoundCapture(udid: Self.udid, name: "Test iPhone", tapping: FakeTapping(), processes: { [] })
        await #expect(throws: SoundCaptureError.unavailable(SimulatorSoundWording.notRunning("Test iPhone"))) {
            try await capture.start(deliver: { _ in }, ended: { _ in })
        }
    }

    @Test func aRefusedPermissionSaysHowToAllowIt() async {
        let tapping = FakeTapping()
        tapping.failure.withLock { $0 = CoreAudioProcessTapping.Failure(step: "Starting the capture", status: kAudioDevicePermissionsError) }
        let capture = SimulatorSoundCapture(udid: Self.udid, name: "Test iPhone", tapping: tapping, processes: { Self.table() })
        await #expect(throws: SoundCaptureError.permissionMissing(SimulatorSoundWording.permissionMissing)) {
            try await capture.start(deliver: { _ in }, ended: { _ in })
        }
    }

    /// macOS hands a tap it has not allowed only silence. Silence while Core Audio says the
    /// simulator plays ends the capture as a missing permission.
    @Test func silenceWhileTheSimulatorPlaysMeansThePermissionIsMissing() async throws {
        let tapping = FakeTapping()
        let capture = SimulatorSoundCapture(
            udid: Self.udid, name: "Test iPhone", tapping: tapping, processes: { Self.table() },
            rescan: .milliseconds(10), silenceLimit: .milliseconds(50))
        let ended = Mutex<[SoundCaptureError]>([])
        try await capture.start(deliver: { _ in },
                                ended: { error in ended.withLock { $0.append(error as! SoundCaptureError) } })
        let tap = try #require(tapping.last)
        tap.playing.withLock { $0 = true }
        tap.play([0, 0, 0, 0])
        try await waitFor { !ended.withLock { $0 }.isEmpty }
        #expect(ended.withLock { $0 } == [.permissionMissing(SimulatorSoundWording.permissionMissing)])
        #expect(tap.stopped)

        // Sound that is heard is not mistaken for it.
        try await capture.start(deliver: { _ in }, ended: { error in ended.withLock { $0.append(error as! SoundCaptureError) } })
        let second = try #require(tapping.last)
        second.playing.withLock { $0 = true }
        second.play([0.1, 0.1])
        try await Task.sleep(for: .milliseconds(150))
        #expect(ended.withLock { $0 }.count == 1)
        await capture.stop()
    }

    private func waitFor(_ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(5)
        while !condition() {
            guard ContinuousClock.now < deadline else { throw CancellationError() }
            try await Task.sleep(for: .milliseconds(10))
        }
    }
}

private final class FakeTapping: AudioProcessTapping {
    let taps = Mutex<[FakeTap]>([])
    let failure = Mutex<(any Error & Sendable)?>(nil)
    var last: FakeTap? { taps.withLock { $0.last } }

    func tap(processes: [pid_t], deliver: @escaping @Sendable (SoundSamples) -> Void) throws -> any AudioProcessTap {
        if let failure = failure.withLock({ $0 }) { throw failure }
        let tap = FakeTap(processes: processes, deliver: deliver)
        taps.withLock { $0.append(tap) }
        return tap
    }
}

private final class FakeTap: AudioProcessTap {
    private let state: Mutex<(processes: [pid_t], stopped: Bool)>
    let playing = Mutex(false)
    private let deliver: @Sendable (SoundSamples) -> Void

    init(processes: [pid_t], deliver: @escaping @Sendable (SoundSamples) -> Void) {
        state = Mutex((processes, false))
        self.deliver = deliver
    }

    var processes: [pid_t] { state.withLock { $0.processes } }
    var stopped: Bool { state.withLock { $0.stopped } }
    var isAnyProcessPlaying: Bool { playing.withLock { $0 } }

    func update(processes: [pid_t]) throws { state.withLock { $0.processes = processes } }
    func stop() { state.withLock { $0.stopped = true } }
    func play(_ samples: [Float]) { deliver(SoundSamples(sampleRate: 48000, channels: 2, samples: samples)) }
}
