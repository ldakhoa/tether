import Foundation
import Testing
import TetherCore

@testable import TetherAndroid

/// The emulator's snapshot service on the wire, from what an emulator answered, and the rules for
/// a snapshot's name and id.
struct EmulatorSnapshotTests {
    // MARK: Requests

    @Test func requestsNameTheSnapshotAndAskForEveryOne() {
        #expect(ProtoReader.varint(SnapshotService.listRequest(), field: 1) == 1)  // statusFilter = All
        #expect(ProtoReader.string(SnapshotService.packageRequest("Logged_in"), field: 1) == "Logged_in")
        let rename = SnapshotService.renameRequest(id: "Caf___2_", name: "Café (2)")
        #expect(ProtoReader.string(rename, field: 1) == "Caf___2_")
        let value = ProtoReader.bytes(rename, field: 2)
        #expect(value.flatMap { ProtoReader.string($0, field: 1) } == "Café (2)")
        #expect(SnapshotService.service == "android.emulation.control.SnapshotService")
    }

    // MARK: Replies

    private func details(id: String, name: String?, created: UInt64?, status: UInt64?, size: UInt64?) -> Data {
        var writer = ProtoWriter()
        writer.string(1, id)
        writer.message(2) { details in
            if let created { details.varint(2, created) }
            if let name { details.string(12, name) }
        }
        if let status { writer.varint(3, status) }
        if let size { writer.varint(4, size) }
        return writer.data
    }

    @Test func aListReadsNamesDatesSizesAndStatusesNewestFirstWithoutQuickBoot() {
        var list = ProtoWriter()
        list.bytes(1, details(id: "Before_change", name: "Before change", created: 1_765_000_000, status: nil, size: 2_090_000_000))
        list.bytes(1, details(id: "default_boot", name: nil, created: 1_765_100_000, status: 2, size: 2_000_000_000))
        list.bytes(1, details(id: "plain", name: nil, created: 1_765_050_000, status: 2, size: nil))
        list.bytes(1, details(id: "old", name: "", created: nil, status: 1, size: 10))
        let snapshots = SnapshotService.snapshots(list.data)
        #expect(snapshots.map(\.id) == ["plain", "Before_change", "old"])
        #expect(snapshots[0].name == "plain")
        #expect(snapshots[0].status == .loaded)
        #expect(snapshots[1].name == "Before change")
        #expect(snapshots[1].createdAt == Date(timeIntervalSince1970: 1_765_000_000))
        #expect(snapshots[1].sizeBytes == 2_090_000_000)
        #expect(snapshots[1].status == .compatible)
        #expect(snapshots[2].status == .incompatible && !snapshots[2].canLoad)
        #expect(snapshots[2].createdAt == nil)
        #expect(SnapshotService.snapshots(Data()).isEmpty)
    }

    @Test func aFailedPackageThrowsTheEmulatorsReason() throws {
        var ok = ProtoWriter()
        ok.varint(3, 1)
        try SnapshotService.checkPackage(ok.data, doing: "save the snapshot “A”")
        var failed = ProtoWriter()
        failed.string(4, " Snapshot is incompatible \n")
        #expect(throws: DeviceError.operationFailed("The emulator could not load the snapshot “A”: Snapshot is incompatible")) {
            try SnapshotService.checkPackage(failed.data, doing: "load the snapshot “A”")
        }
        #expect(throws: DeviceError.operationFailed("The emulator could not delete the snapshot “A”.")) {
            try SnapshotService.checkPackage(Data(), doing: "delete the snapshot “A”")
        }
    }

    // MARK: Names and ids

    @Test func namesAreShortPlainAndNeverQuickBoot() throws {
        #expect(try EmulatorSnapshotName.check("  Logged in ") == "Logged in")
        #expect(try EmulatorSnapshotName.check("Café (2) it’s+ok") == "Café (2) it’s+ok")
        for bad in ["", "   ", "a  b", ".hidden", "default_boot", "a/b", "tab\there", String(repeating: "x", count: 65)] {
            #expect(EmulatorSnapshotName.problem(bad) != nil, "\(bad)")
            #expect(throws: (any Error).self) { try EmulatorSnapshotName.check(bad) }
        }
        #expect(EmulatorSnapshotName.problem(String(repeating: "x", count: 64)) == nil)
    }

    @Test func idsArePlainAndUniqueWithoutRegardToCase() {
        #expect(EmulatorSnapshotName.id(for: "Before change", taken: []) == "Before_change")
        #expect(EmulatorSnapshotName.id(for: "Café (2) it’s+ok", taken: []) == "Caf___2__it_s_ok")
        #expect(EmulatorSnapshotName.id(for: ".x", taken: []) == "_x")
        #expect(EmulatorSnapshotName.id(for: "A b", taken: ["a_B"]) == "A_b-2")
        #expect(EmulatorSnapshotName.id(for: "A b", taken: ["a_b", "A_b-2"]) == "A_b-3")
        #expect(EmulatorSnapshotName.id(for: "default boot", taken: []) == "default_boot-2")
    }

    @Test func aSnapshotIsFoundByNameThenIdAndNamesAreTakenInAnyCase() {
        let snapshots = [
            EmulatorSnapshot(id: "Logged_in", name: "Logged in", createdAt: nil, sizeBytes: nil, status: .compatible),
            EmulatorSnapshot(id: "x", name: "Logged_in", createdAt: nil, sizeBytes: nil, status: .compatible),
        ]
        #expect(EmulatorSnapshotName.find("Logged in", in: snapshots)?.id == "Logged_in")
        // A name wins over another snapshot's id.
        #expect(EmulatorSnapshotName.find("Logged_in", in: snapshots)?.id == "x")
        #expect(EmulatorSnapshotName.find("x", in: snapshots)?.name == "Logged_in")
        #expect(EmulatorSnapshotName.find("nope", in: snapshots) == nil)
        #expect(EmulatorSnapshotName.isTaken("LOGGED IN", in: snapshots))
        #expect(!EmulatorSnapshotName.isTaken("Logged out", in: snapshots))
    }
}
