import Foundation
import Synchronization
import Testing
import TetherCore

@testable import TetherSimulator

/// A simulator's volume as the buttons and CoreSimulator's settings file behave: SpringBoard keeps
/// a level in sixteenths that each press moves, and the file holds whole percent. Right after a
/// boot the file says 60 while SpringBoard's level is 0, until the first press.
final class FakeVolume: SimulatorVolumeControl {
    struct State {
        var springBoard: Int
        var file: Int?
        var presses: [Bool] = []
        var buttonsWork = true
    }

    let state: Mutex<State>

    init(springBoard: Int, file: Int?) {
        state = Mutex(State(springBoard: springBoard, file: file))
    }

    /// Just booted: the file has CoreSimulator's 60, SpringBoard is at 0.
    static func justBooted() -> FakeVolume { FakeVolume(springBoard: 0, file: 60) }

    func level() -> Double? {
        state.withLock { $0.file.map { Double($0) / 100 } }
    }

    func press(up: Bool) async throws {
        state.withLock { state in
            state.presses.append(up)
            guard state.buttonsWork else { return }
            state.springBoard = min(max(state.springBoard + (up ? 1 : -1), 0), 16)
            state.file = Int(Double(state.springBoard) / 16 * 100)
        }
    }

    var presses: [Bool] { state.withLock { $0.presses } }
}

struct SimulatorVolumeTests {
    private func set(_ value: Double, _ volume: FakeVolume) async throws {
        try await SimulatorVolume.set(value, control: volume, settle: .milliseconds(50), poll: .milliseconds(5))
    }

    @Test func readsTheSettingsFile() throws {
        let plist = try PropertyListSerialization.data(
            fromPropertyList: ["sim_volume": 60, "sim_ringer_state": 1, "sim_output_device_uid": "BuiltInSpeakerDevice"], format: .xml, options: 0)
        #expect(SimulatorVolume.level(fromSettings: plist) == 0.6)
        let muted = try PropertyListSerialization.data(fromPropertyList: ["sim_volume": 0], format: .xml, options: 0)
        #expect(SimulatorVolume.level(fromSettings: muted) == 0)
        let none = try PropertyListSerialization.data(fromPropertyList: ["sim_ringer_state": 1], format: .xml, options: 0)
        #expect(SimulatorVolume.level(fromSettings: none) == nil)
        #expect(SimulatorVolume.level(fromSettings: Data("not a plist".utf8)) == nil)
        #expect(SimulatorVolume.settingsFile(dataPath: "/Users/someone/data").path == "/Users/someone/data/var/run/simulatoraudio/audiosettings.plist")
    }

    @Test func roundsToAButtonStep() {
        #expect(SimulatorVolume.target(for: 0) == 0)
        #expect(SimulatorVolume.target(for: -1) == 0)
        #expect(SimulatorVolume.target(for: 0.02) == 0)
        #expect(SimulatorVolume.target(for: 0.5) == 0.5)
        #expect(SimulatorVolume.target(for: 0.6) == 10.0 / 16)
        #expect(SimulatorVolume.target(for: 3) == 1)
        // The file keeps whole percent: one sixteenth is written as 6.
        #expect(SimulatorVolume.matches(0.06, target: 1.0 / 16))
        #expect(!SimulatorVolume.matches(0.12, target: 1.0 / 16))
    }

    @Test func muteRightAfterBootTakesOnePress() async throws {
        let volume = FakeVolume.justBooted()
        try await set(0, volume)
        #expect(volume.level() == 0)
        #expect(volume.presses == [false])
    }

    @Test func raisingRightAfterBootFollowsTheFileNotTheFirstPress() async throws {
        // The first press up moves the file from 60 down to 6, then the presses climb.
        let volume = FakeVolume.justBooted()
        try await set(1, volume)
        #expect(volume.level() == 1)
        #expect(volume.presses == Array(repeating: true, count: 16))
    }

    @Test func movesBothWays() async throws {
        let volume = FakeVolume(springBoard: 8, file: 50)
        try await set(0.25, volume)
        #expect(volume.level() == 0.25)
        #expect(volume.presses == [false, false, false, false])
        try await set(0.75, volume)
        #expect(volume.level() == 0.75)
        #expect(volume.presses.filter { $0 }.count == 8)
    }

    @Test func alreadyThereNeedsNoPress() async throws {
        let volume = FakeVolume(springBoard: 0, file: 0)
        try await set(0, volume)
        #expect(volume.presses.isEmpty)
        let booted = FakeVolume.justBooted()
        try await set(0.6, booted)
        #expect(booted.presses.isEmpty)
    }

    @Test func buttonsThatChangeNothingFail() async throws {
        let volume = FakeVolume(springBoard: 8, file: 50)
        volume.state.withLock { $0.buttonsWork = false }
        await #expect(throws: DeviceError.operationFailed("The simulator's volume stayed at 50% after pressing volume down three times.")) {
            try await set(0, volume)
        }
        #expect(volume.presses.count == 3)
    }

    @Test func aSimulatorThatHasNotBootedHasNoVolume() async throws {
        let volume = FakeVolume(springBoard: 0, file: nil)
        await #expect(throws: DeviceError.self) { try await set(0, volume) }
        #expect(volume.presses.isEmpty)
    }

    @Test func aRecentSettingsReadAnswersForTheSupport() {
        var cache = SimulatorSettingsSupportCache()
        let start = ContinuousClock.now
        #expect(cache.support(at: start) == nil)
        let support = SimulatorSettings.support(state: DeviceSettingsState(volume: 0.5), audioAvailable: false, volumeAvailable: true, locationReason: nil)
        cache.record(support, at: start)
        #expect(cache.support(at: start + .seconds(2)) == support)
        #expect(cache.support(at: start + SimulatorSettingsSupportCache.lifetime) == nil)
        #expect(cache.support(at: start - .seconds(1)) == nil)
    }

    @Test func supportDependsOnButtonsAndTheSettingsFile() {
        var state = DeviceSettingsState()
        #expect(!SimulatorSettings.support(state: state, audioAvailable: true, volumeAvailable: true, locationReason: nil).isSupported(.volume))
        let watch = SimulatorSettings.support(state: state, audioAvailable: true, volumeAvailable: false, locationReason: nil)
        #expect(watch.reason(for: .volume)?.contains("volume buttons") == true)
        state.volume = 0
        #expect(SimulatorSettings.support(state: state, audioAvailable: false, volumeAvailable: true, locationReason: nil).isSupported(.volume))
    }
}
