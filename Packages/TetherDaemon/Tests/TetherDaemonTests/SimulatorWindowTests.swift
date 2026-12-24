import Synchronization
import TetherCore
import Testing
@testable import TetherDaemonCore

/// `--simulator-window` with a stand-in for `/usr/bin/open`: nothing is opened here.
@Suite("Simulator's window for a simulator Tether starts")
struct SimulatorWindowTests {
    private static let udid = "00000000-0000-0000-0000-00000000A001"

    private final class Lines: Sendable {
        private let values = Mutex<[[String]]>([])
        func add(_ line: [String]) { values.withLock { $0.append(line) } }
        var all: [[String]] { values.withLock { $0 } }
    }

    private struct Unavailable: Error {}

    private func window(shared: Bool, syncs: Bool, fails: Bool = false, ran: Lines, said: Lines) -> DaemonSimulatorWindow {
        DaemonSimulatorWindow(
            shared: shared, syncs: { syncs },
            run: { arguments in
                if fails { throw Unavailable() }
                ran.add(arguments)
            },
            say: { said.add([$0]) })
    }

    @Test func itOpensSimulatorBehindOtherWindowsForThatDevice() {
        let ran = Lines(), said = Lines()
        window(shared: false, syncs: true, ran: ran, said: said).show(DeviceID(Self.udid))
        window(shared: true, syncs: false, ran: ran, said: said).show(DeviceID(Self.udid))
        let arguments = ["-g", "-a", "Simulator", "--args", "-CurrentDeviceUDID", Self.udid]
        #expect(ran.all == [arguments, arguments])
        #expect(said.all.isEmpty)
        #expect(DaemonSimulatorWindow.program.path == "/usr/bin/open")
    }

    @Test func itStaysShutWhileTheClipboardWouldReachWhoeverHoldsTheDevice() {
        let ran = Lines(), said = Lines()
        window(shared: true, syncs: true, ran: ran, said: said).show(DeviceID(Self.udid))
        #expect(ran.all.isEmpty)
        let sentence = said.all.first?.first ?? ""
        #expect(sentence.contains("was not opened"))
        #expect(sentence.contains("PasteboardAutomaticSync -bool false"))
    }

    @Test func aWindowThatCannotBeOpenedIsSaidAndFailsNothing() {
        let ran = Lines(), said = Lines()
        window(shared: false, syncs: false, fails: true, ran: ran, said: said).show(DeviceID(Self.udid))
        #expect(said.all.first?.first?.hasPrefix("Simulator's window could not be opened") == true)
    }

    @Test func itIsOffUnlessAskedForAndShowsTheDefaultDeviceSetOnly() throws {
        #expect(try !DaemonOptions.parse([], environment: [:]).simulatorWindow)
        #expect(try !DaemonOptions.parse(["--simulator-window", "off"], environment: [:]).simulatorWindow)
        #expect(try DaemonOptions.parse(["--simulator-window", "on"], environment: [:]).simulatorWindow)
        #expect(throws: DaemonOptionError.self) {
            try DaemonOptions.parse(["--simulator-window", "on", "--device-set", "/tmp/set"], environment: [:])
        }
        #expect(throws: DaemonOptionError.self) {
            try DaemonOptions.parse(["--simulator-window", "on"], environment: ["TETHER_SIM_DEVICE_SET": "/tmp/set"])
        }
    }

    @Test func theStartSaysThatNoWindowOpensWhileTheSyncIsOn() throws {
        let options = try DaemonOptions.parse(["--device-sessions", "--simulator-window", "on"], environment: [:])
        let notice = try #require(DaemonPasteboardNotice.notice(options: options, syncs: { true }))
        #expect(notice.hasSuffix("Until then --simulator-window opens no window."))
    }
}
