import Foundation
import Testing
import TetherCore

@testable import TetherSimulator

/// The Mac's side of the offline notice: the files it shares with the library in an app, and the
/// launch environment that loads the library into that app alone.
struct OfflineNoticeTests {
    @Test func theSimulatorsOwnLibrariesComeFirstAndAreKept() {
        let library = URL(filePath: "/Users/someone/Library/libTetherOfflineNotice.dylib")
        let swift = URL(filePath: "/Users/someone/Library/libTetherOfflineNoticeSwift.dylib")
        let check = URL(filePath: "/Users/someone/Library/libTetherOfflineCheck.dylib")
        let state = URL(filePath: "/Users/someone/Devices/data/tmp/dev.tether.offline/state")
        // What launchd inserts into every app (the network capture, say) stays, once, in front.
        let merged = SimulatorOfflineNotice.launchEnvironment(
            inserted: "/capture.dylib:\(library.path)", libraries: [library, swift], state: state,
            bundleID: "com.example.lakeside", check: check)
        #expect(merged["DYLD_INSERT_LIBRARIES"] == "/capture.dylib:\(library.path):\(swift.path)")
        #expect(merged["TETHER_OFFLINE_STATE"] == state.path)
        #expect(merged["TETHER_OFFLINE_BUNDLE_ID"] == "com.example.lakeside")
        #expect(merged["TETHER_OFFLINE_CHECK"] == check.path)
        let alone = SimulatorOfflineNotice.launchEnvironment(inserted: nil, libraries: [library], state: state, bundleID: "a.b", check: nil)
        #expect(alone["DYLD_INSERT_LIBRARIES"] == library.path)
        #expect(alone["TETHER_OFFLINE_CHECK"] == nil)
    }

    @Test func onlyAWellFormedAcknowledgementCounts() {
        #expect(SimulatorOfflineNotice.acknowledgement(from: "42 3 offline sockets,reachability,paths\n")
            == .init(processID: 42, generation: 3, offline: true, parts: [.sockets, .reachability, .paths]))
        #expect(SimulatorOfflineNotice.acknowledgement(from: "42 0 online none")
            == .init(processID: 42, generation: 0, offline: false, parts: []))
        // A group this Mac does not know is left out, never trusted.
        #expect(SimulatorOfflineNotice.acknowledgement(from: "42 1 offline sockets,later")?.parts == [.sockets])
        for invalid in ["", "42 3", "42 3 offline", "42 3 maybe none", "0 3 offline none", "-1 3 offline none",
                        "42 -3 offline none", "x 3 offline none", "42 3 offline none extra"] {
            #expect(SimulatorOfflineNotice.acknowledgement(from: invalid) == nil, "\(invalid)")
        }
        #expect(SimulatorOfflineNotice.stateText(offline: true, generation: 7, host: 42) == "offline 7 42\n")
        #expect(SimulatorOfflineNotice.stateText(offline: false, generation: 8, host: 42) == "online 8 42\n")
        // The app watches this process: when it is gone, the app is online again.
        #expect(SimulatorOfflineNotice.stateText(offline: true, generation: 1) == "offline 1 \(getpid())\n")
    }

    @Test func toldMeansEveryPromisedGroupWorks() {
        #expect(OfflineNoticeConfirmation(parts: [.sockets, .reachability, .paths]).told)
        #expect(OfflineNoticeConfirmation(parts: Set(OfflineNoticePart.allCases)).told)
        #expect(!OfflineNoticeConfirmation(parts: [.sockets, .paths, .swiftPaths]).told)
        #expect(!OfflineNoticeConfirmation(parts: []).told)
    }

    @Test func clearingRemovesTheStateSoTheAppIsOnline() throws {
        let data = FileManager.default.temporaryDirectory.appending(path: "offline-notice-\(UUID().uuidString)", directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: data) }
        let notice = SimulatorOfflineNotice(dataPath: data)
        #expect(notice.stateURL.path.hasPrefix(data.appending(path: "tmp").path))
        try notice.reset()
        let mode = try FileManager.default.attributesOfItem(atPath: notice.folder.path)[.posixPermissions] as? Int
        #expect(mode == 0o700)
        try notice.write(offline: true, generation: 1, host: 42)
        #expect(try String(contentsOf: notice.stateURL, encoding: .utf8) == "offline 1 42\n")
        try Data("7 1 offline sockets\n".utf8).write(to: notice.acknowledgementURL)
        #expect(notice.acknowledged() == .init(processID: 7, generation: 1, offline: true, parts: [.sockets]))
        notice.clear()
        #expect(!FileManager.default.fileExists(atPath: notice.stateURL.path))
        #expect(notice.acknowledged() == nil)
    }

    @Test func generationsBelongToTheLastLaunchedApp() {
        let state = OfflineNoticeState()
        #expect(state.next() == nil)
        state.launched(bundleID: "a.b", processID: 10)
        #expect(state.next()! == (1, 10))
        #expect(state.next()! == (2, 10))
        state.launched(bundleID: "a.b", processID: 11)
        #expect(state.next()! == (1, 11))
        state.forget()
        #expect(state.next() == nil)
    }

    /// The library's source is compiled on the Mac when first needed; a change to it gets a new
    /// folder, never replacing a file a running app may have loaded.
    @Test func theLibraryOnlyActsInTheNamedAppAndKeepsLoopback() {
        let source = OfflineNoticeLibrary.source
        #expect(source.contains("strcmp(identifier.UTF8String, bundle) != 0) return;"))
        #expect(source.contains("IN6_IS_ADDR_LOOPBACK"))
        #expect(source.contains("(host >> 24) != 127"))
        #expect(source.contains("errno = ENETDOWN"))
        // Public functions only, through dyld's interposing table.
        for function in ["connect", "connectx", "sendto", "sendmsg", "SCNetworkReachabilityGetFlags",
                         "SCNetworkReachabilitySetCallback", "nw_path_get_status", "nw_path_monitor_set_update_handler"] {
            #expect(source.contains(", \(function))"), "\(function)")
        }
        // Each group acts only after its harmless check call went through its replacement.
        #expect(source.contains("if (atomic_load(&TetherHits[group]) > before) working |= 1u << group;"))
        #expect(source.contains("return TetherActs(TetherSockets) && TetherIsRemote(address);"))
        #expect(OfflineNoticeLibrary.versionName() != NetworkRouteLibrary.versionName())
    }
}
