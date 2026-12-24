import Foundation
import Synchronization
import Testing
import TetherCore

@testable import TetherAndroid

/// A guest that has packages, turns them off and on, and keeps one setting.
private final class FakeGuest: AdbTransport {
    struct State {
        var installed: Set<String>
        var disabled: Set<String>
        var note: String?
        var commands: [String] = []
    }

    static let youtube = "com.google.android.youtube"
    static let maps = "com.google.android.apps.maps"
    static let mail = "com.google.android.gm"
    static let launcher = "com.google.android.apps.nexuslauncher"
    static let notes = "com.example.notes"

    let isClosed = false
    private let home: String
    private let others: String
    /// Packages that stay as they are, whatever the shell is told.
    private let stubborn: Set<String>
    private let state: Mutex<State>

    init(
        installed: Set<String> = [youtube, maps, mail, launcher, notes], disabled: Set<String> = [], note: String? = nil,
        home: String = "priority=0 preferredOrder=0\n\(launcher)/.NexusLauncherActivity", others: String = "", stubborn: Set<String> = []
    ) {
        self.home = home
        self.others = others
        self.stubborn = stubborn
        state = Mutex(State(installed: installed, disabled: disabled, note: note))
    }

    var disabled: Set<String> { state.withLock { $0.disabled } }
    var note: String? { state.withLock { $0.note } }
    /// Every command that changes something.
    var changes: [String] {
        state.withLock { $0.commands.filter { $0.contains("pm enable") || $0.contains("pm disable") || $0.contains("settings put") || $0.contains("settings delete") } }
    }

    func close() {}

    func shell(_ command: String, timeout: Duration) async throws -> ShellResult {
        let text = state.withLock { state -> String in
            state.commands.append(command)
            if command == AndroidServiceTiers.Guest.script {
                func list(_ packages: Set<String>) -> String { packages.sorted().map { "package:\($0)\n" }.joined() }
                return "#installed\n\(list(state.installed))#disabled\n\(list(state.disabled))#home\n\(home)\n#others\n\(others)\n#note\n\(state.note ?? "null")\n#end\n"
            }
            if command.hasPrefix("settings get") { return (state.note ?? "null") + "\n" }
            if command.hasPrefix("settings put") {
                state.note = command.split(separator: "'").last.map(String.init)
            } else if command.hasPrefix("settings delete") {
                state.note = nil
            } else if command.hasPrefix("for p in ") {
                let words = command.dropFirst("for p in ".count).prefix { $0 != ";" }.split(separator: " ").map(String.init)
                let named = Set(words).subtracting(stubborn)
                if command.contains("pm disable-user --user 0") { state.disabled.formUnion(named) } else { state.disabled.subtract(named) }
            }
            return ""
        }
        return ShellResult(standardOutput: Data(text.utf8), standardError: Data(), exitStatus: 0)
    }

    func open(
        _ service: String, onData: @escaping @Sendable (Data) -> Void, onClose: @escaping @Sendable ((any Error)?) -> Void
    ) async throws -> any AdbStreamHandle { throw DeviceError.unsupported("unexpected stream") }
}

struct AndroidServiceTiersTests {
    private typealias Tier = SimulatorServiceTier

    private static func start(_ tier: Tier, explicit: Bool = true) -> SimulatorServicePolicy.Start {
        .init(tier: tier, slim: false, isExplicit: explicit)
    }

    @Test(arguments: [SimulatorServiceTier.Name.lean, .slim])
    func aTierTurnsBundledAppsOffUntilAStartWithAllOfThem(_ name: SimulatorServiceTier.Name) async throws {
        let guest = FakeGuest()
        let tier = Tier(name, keep: [.mail])
        #expect(try await AndroidServiceTiers.prepare(Self.start(tier), over: guest) == tier)
        #expect(guest.disabled == [FakeGuest.youtube, FakeGuest.maps])
        // The device says it itself, for a Tether that did not start it.
        #expect(guest.note.flatMap { AndroidServiceTiers.tier($0) } == tier)
        try await AndroidServiceTiers.check(Self.start(tier), over: guest)
        await #expect(throws: DeviceError.self) { try await AndroidServiceTiers.check(Self.start(Tier(name)), over: guest) }

        // Another tier turns off the difference only.
        _ = try await AndroidServiceTiers.prepare(Self.start(Tier(name, keep: [.maps])), over: guest)
        #expect(guest.disabled == [FakeGuest.youtube, FakeGuest.mail])

        // So does a start that names no tier on a Mac that has none.
        #expect(try await AndroidServiceTiers.prepare(nil, over: guest) == nil)
        #expect(guest.disabled.isEmpty && guest.note == nil)
        try await AndroidServiceTiers.check(Self.start(Tier(.stock)), over: guest)
        let changes = guest.changes.count
        #expect(try await AndroidServiceTiers.prepare(Self.start(Tier(.stock)), over: guest) == nil)
        #expect(guest.changes.count == changes, "a device with all its apps is left alone")
    }

    @Test func anAppSomeoneElseTurnedOffStaysTheirs() async throws {
        let guest = FakeGuest(disabled: [FakeGuest.maps, FakeGuest.notes])
        _ = try await AndroidServiceTiers.prepare(Self.start(Tier(.lean)), over: guest)
        #expect(guest.disabled == [FakeGuest.maps, FakeGuest.notes, FakeGuest.youtube, FakeGuest.mail])
        _ = try await AndroidServiceTiers.prepare(Self.start(Tier(.stock)), over: guest)
        #expect(guest.disabled == [FakeGuest.maps, FakeGuest.notes])
    }

    @Test func anAppWithARoleStaysOn() async throws {
        let guest = FakeGuest(
            home: "priority=0\n\(FakeGuest.maps)/.Home",
            others: "\(FakeGuest.mail)/.Keyboard\n  Current WebView package (name, version): (\(FakeGuest.youtube), 1.0)")
        _ = try await AndroidServiceTiers.prepare(Self.start(Tier(.slim)), over: guest)
        #expect(guest.disabled.isEmpty)
    }

    /// Anyone who may change the guest's settings can write the note.
    @Test func aForgedNoteReachesNoOtherApp() async throws {
        let guest = FakeGuest(disabled: [FakeGuest.notes], note: "lean//\(FakeGuest.notes),\(FakeGuest.launcher),x;reboot")
        _ = try await AndroidServiceTiers.prepare(nil, over: guest)
        #expect(guest.disabled == [FakeGuest.notes])
        #expect(guest.changes.allSatisfy { !$0.contains(FakeGuest.notes) && !$0.contains("reboot") })
        for text in ["", "null", "lean", "fast//", "lean/", "a/b/c/d"] {
            #expect(AndroidServiceTiers.Note(text) == nil, "\(text)")
        }
        #expect(AndroidServiceTiers.Note("lean/push,mail/")?.tier == Tier(.lean, keep: [.mail]))
    }

    @Test func aTierThatWasNotTakenIsUndoneAndAnError() async throws {
        let explicit = FakeGuest(stubborn: [FakeGuest.youtube])
        await #expect(throws: DeviceError.operationFailed(DeviceError.serviceTierNotConfirmed)) {
            _ = try await AndroidServiceTiers.prepare(Self.start(Tier(.lean)), over: explicit)
        }
        #expect(explicit.disabled.isEmpty && explicit.note == nil)
        // The Mac's own choice stops no start, and the device says it runs with no tier.
        let chosen = FakeGuest(stubborn: [FakeGuest.youtube])
        #expect(try await AndroidServiceTiers.prepare(Self.start(Tier(.lean), explicit: false), over: chosen) == nil)
        // What it did turn off is noted, so the next start puts it back.
        #expect(chosen.disabled == [FakeGuest.maps, FakeGuest.mail])
        _ = try await AndroidServiceTiers.prepare(nil, over: chosen)
        #expect(chosen.disabled.isEmpty && chosen.note == nil)
    }

    @Test func nothingIsTurnedOffOnAGuess() async {
        for guest in [FakeGuest(installed: []), FakeGuest(home: "No activity found")] {
            await #expect(throws: DeviceError.self) {
                _ = try await AndroidServiceTiers.prepare(Self.start(Tier(.lean)), over: guest)
            }
            #expect(guest.changes.isEmpty)
        }
        #expect(AndroidServiceTiers.Guest(output: "#installed\npackage:a.b\n#home\na.b/.C\n") == nil, "an answer that was cut off")
    }

    @Test func theListNamesEachFeatureOfAnEmulatorAndNothingAnAppBuildsOn() {
        #expect(Set(AndroidServiceTiers.apps.map { $0.feature }) == Tier.Feature.emulator)
        #expect(Set(AndroidServiceTiers.apps.map { $0.name }).count == AndroidServiceTiers.apps.count)
        for needed in ["com.google.android.gms", "com.android.vending", "com.google.android.webview", "com.android.chrome", FakeGuest.launcher] {
            #expect(!AndroidServiceTiers.apps.contains { $0.name == needed })
        }
        #expect(AndroidServiceTiers.packages(for: Tier(.stock)).isEmpty)
        #expect(AndroidServiceTiers.packages(for: Tier(.lean)) == AndroidServiceTiers.packages(for: Tier(.slim)))
    }
}
