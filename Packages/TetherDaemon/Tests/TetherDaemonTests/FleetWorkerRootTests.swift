import Foundation
import Testing
@testable import TetherDaemonCore

struct FleetWorkerRootTests {
    @Test func testDeviceNamesAreOptInAndNeverReuseAnID() throws {
        let ordinary = FleetWorkerRoot.deviceName(environment: [:])
        let test = FleetWorkerRoot.deviceName(environment: ["TETHER_FLEET_TEST_NAMES": "1"])
        #if DEBUG
        let prefix = "TetherTest-Fleet-CI-"
        #else
        let prefix = "Fleet-CI-"
        #endif
        #expect(ordinary.hasPrefix("Fleet-CI-"))
        #expect(test.hasPrefix(prefix))
        let first = try #require(UUID(uuidString: String(ordinary.dropFirst("Fleet-CI-".count))))
        let second = try #require(UUID(uuidString: String(test.dropFirst(prefix.count))))
        #expect(first != second)
    }

    @Test func exclusiveAcrossProvidersAndReplenishment() throws {
        let manager = FileManager.default
        let state = manager.temporaryDirectory.appending(path: UUID().uuidString)
        try manager.createDirectory(at: state, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer { try? manager.removeItem(at: state) }
        try withExtendedLifetime(FleetWorkerRoot(state)) { root in
            try root.verify(simulator: true)
            #expect(throws: DaemonOptionError.self) { try FleetWorkerRoot(state) }
            try root.verify(simulator: false)
            for simulator in [true, false] {
                let other = state.appending(path: simulator ? "FleetAVDs" : "FleetDevices")
                try manager.createSymbolicLink(at: other, withDestinationURL: state.appending(path: "missing"))
                #expect(throws: DaemonOptionError.self) { try root.verify(simulator: simulator) }
                try manager.removeItem(at: other)
            }
            try manager.setAttributes([.posixPermissions: 0o755], ofItemAtPath: state.path)
            #expect(throws: DaemonOptionError.self) { try root.verify(simulator: true) }
            try manager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: state.path)
        }
        try FleetWorkerRoot(state).verify(simulator: true)
    }

    @Test func rejectsReplacementAndSymlink() throws {
        let manager = FileManager.default
        let state = manager.temporaryDirectory.appending(path: UUID().uuidString)
        let moved = manager.temporaryDirectory.appending(path: UUID().uuidString)
        try manager.createDirectory(at: state, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer {
            try? manager.removeItem(at: state)
            try? manager.removeItem(at: moved)
        }
        let root = try FleetWorkerRoot(state)
        try manager.moveItem(at: state, to: moved)
        try manager.createDirectory(at: state, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        #expect(throws: DaemonOptionError.self) { try root.verify(simulator: false) }
        try manager.removeItem(at: state)
        try manager.createSymbolicLink(at: state, withDestinationURL: moved)
        #expect(throws: DaemonOptionError.self) { try root.verify(simulator: true) }
        #expect(throws: DaemonOptionError.self) { try FleetWorkerRoot(state) }
    }
}

@Test(arguments: ["--fleet-emulator", "--fleet-simulator"])
func dedicatedProviderRejectsUnsafeStateBeforeCreatingStorage(option: String) async throws {
    let manager = FileManager.default
    let state = manager.temporaryDirectory.appending(path: UUID().uuidString)
    try manager.createDirectory(at: state, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
    defer { try? manager.removeItem(at: state) }

    func expectRefusal(_ reason: String, at path: URL, untrusted: Bool = false) async throws {
        let daemon = try TestDaemon(arguments: [
            "--no-real-devices", "--hub", "http://127.0.0.1:1", "--state-dir", path.path,
            "--fleet-agent-access", "--fleet-agents-only", option, "phone@runtime",
        ], demo: false, environment: ["TETHER_HUB_TOKEN": "thub_host_test", "TETHER_SIM_DEVICE_SET": ""])
        let event = try await daemon.event("error")
        #expect(event["message"]?.contains(reason) == true)
        #expect(!daemon.output.contains("provisioned"))
        // One typed line for the log, only when the folder itself cannot be trusted.
        let lines = daemon.output.split(separator: "\n").filter { $0.contains("root_rejected") }
        #expect(lines.count == (untrusted ? 1 : 0))
        #expect(lines.allSatisfy { !$0.contains(path.lastPathComponent) })
    }

    do {
        let owner = try FleetWorkerRoot(state)
        defer { withExtendedLifetime(owner) {} }
        try await expectRefusal("Cannot lock the worker state", at: state)
    }
    let other = state.appending(path: option == "--fleet-emulator" ? "FleetDevices" : "FleetAVDs")
    try manager.createDirectory(at: other, withIntermediateDirectories: false)
    try await expectRefusal("Cannot exclude existing", at: state)
    try manager.removeItem(at: other)
    try manager.setAttributes([.posixPermissions: 0o755], ofItemAtPath: state.path)
    try await expectRefusal("Worker state must remain private", at: state, untrusted: true)
    try manager.setAttributes([.posixPermissions: 0o700], ofItemAtPath: state.path)
    let link = state.appending(path: "link")
    try manager.createSymbolicLink(at: link, withDestinationURL: state)
    try await expectRefusal("Cannot open the private worker", at: link, untrusted: true)
    try manager.removeItem(at: link)
    #expect(try manager.contentsOfDirectory(atPath: state.path).isEmpty)
}

@Test func sharedDaemonsCannotOverlapDedicatedWorkerState() async throws {
    let manager = FileManager.default
    let state = manager.temporaryDirectory.appending(path: UUID().uuidString)
    try manager.createDirectory(at: state, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
    defer { try? manager.removeItem(at: state) }
    let arguments = ["--state-dir", state.path]
    let first = try TestDaemon(arguments: arguments)
    _ = try await first.event("started")
    let link = state.appending(path: "shared-link")
    try manager.createSymbolicLink(at: link, withDestinationURL: state)
    let viaLink = ["--state-dir", link.path]
    let second = try TestDaemon(arguments: viaLink)
    _ = try await second.event("started")
    #expect(throws: DaemonOptionError.self) { try FleetWorkerRoot(state) }
    try await first.stop()
    #expect(throws: DaemonOptionError.self) { try FleetWorkerRoot(state) }
    try await second.stop()

    do {
        let owner = try FleetWorkerRoot(state)
        defer { withExtendedLifetime(owner) {} }
        for path in [arguments, viaLink] {
            let blocked = try TestDaemon(arguments: path)
            let event = try await blocked.event("error")
            #expect(event["message"]?.contains("Cannot lock") == true)
            #expect(!blocked.output.contains("started"))
        }
    }
    let replacement = try TestDaemon(arguments: arguments)
    _ = try await replacement.event("started")
    try await replacement.stop()
}
