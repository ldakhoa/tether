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
    @Test func microphoneBuffersOnlyFreshAudioAndClearsOnStop() {
        let buffer = MicrophoneBuffer()
        let now = ContinuousClock.now
        func packet(_ high: UInt8) -> Data { Data(Array(repeating: [UInt8(0), high], count: MicrophonePCM.frames).joined()) }
        func render(_ frames: Int, after delay: Duration = .zero) -> [Float] {
            var result = [Float](repeating: 9, count: frames * 2)
            result.withUnsafeMutableBufferPointer { buffer.render($0, now: now + delay) }
            return result
        }
        #expect(!buffer.offer(Data(count: 1919), now: now))
        #expect(render(1) == [0, 0])
        for high: UInt8 in [32, 64, 128, 192] { #expect(buffer.offer(packet(high), now: now)) }
        #expect(render(1) == [0.5, 0.5])
        _ = render(958)
        #expect(render(2) == [0.5, 0.5, -1, -1])
        _ = render(959)
        #expect(render(1) == [-0.5, -0.5])
        #expect(render(2, after: .milliseconds(120)) == [0, 0, 0, 0])
        #expect(buffer.offer(packet(64), now: now))
        buffer.stop()
        #expect(!buffer.offer(packet(64), now: now))
        #expect(render(1) == [0, 0])
    }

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
        // A worker's device set has a folder name of its own.
        let own = "00000000-0000-0000-0000-00000000A004"
        let table = Self.table(extra: [
            MacProcess(pid: 500, parent: 1, name: "launchd_sim", arguments: [
                "launchd_sim", "/Users/someone/worker/FleetDevices/\(own)/data/var/run/launchd_bootstrap.plist",
            ]),
            MacProcess(pid: 510, parent: 500, name: "SpringBoard", arguments: []),
        ])
        #expect(SimulatorProcesses.members(ofDevice: own, in: table) == [500, 510])
        #expect(SimulatorProcesses.members(ofDevice: Self.udid, in: table) == [100, 110, 210])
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

    @Test func aProcessCanStartPlayingLaterAndAnOldTapCannotDeliverAfterRestart() async throws {
        let tapping = FakeTapping(), heard = Mutex<[Float]>([])
        let capture = SimulatorSoundCapture(
            udid: Self.udid, name: "Test iPhone", tapping: tapping, processes: { Self.table() }, rescan: .milliseconds(10))
        let deliver: @Sendable (SoundSamples) -> Void = { samples in heard.withLock { $0 += samples.samples } }
        try await capture.start(deliver: deliver, ended: { _ in })
        let original = try #require(tapping.last)
        try await waitFor { original.updates.withLock { $0 } > 0 }
        try await capture.start(deliver: deliver, ended: { _ in })
        let replacement = try #require(tapping.last)
        #expect(original.stopped)
        original.play([1, 1])
        replacement.play([0.5, 0.5])
        await capture.stop()
        replacement.play([1, 1])
        #expect(heard.withLock { $0 } == [0.5, 0.5])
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
    let updates = Mutex(0)
    private let deliver: @Sendable (SoundSamples) -> Void

    init(processes: [pid_t], deliver: @escaping @Sendable (SoundSamples) -> Void) {
        state = Mutex((processes, false))
        self.deliver = deliver
    }

    var processes: [pid_t] { state.withLock { $0.processes } }
    var stopped: Bool { state.withLock { $0.stopped } }
    var isAnyProcessPlaying: Bool { playing.withLock { $0 } }

    func update(processes: [pid_t]) throws {
        state.withLock { $0.processes = processes }
        updates.withLock { $0 += 1 }
    }
    func stop() { state.withLock { $0.stopped = true } }
    func play(_ samples: [Float]) { deliver(SoundSamples(sampleRate: 48000, channels: 2, samples: samples)) }
}
