import Foundation
import Testing
import TetherCore
import TetherCoreTesting
import TetherInspector

@Suite @MainActor struct EmulatorSnapshotsModelTests {
    private func emulator() -> FakeSession {
        let session = FakeSession(device: DeviceDescriptor(
            id: "Test_Pixel", name: "Test Pixel", kind: .emulator, platform: .android, osVersion: "16",
            modelName: "Pixel 9", state: .booted, backendID: "android"))
        session.setSnapshots([
            EmulatorSnapshot(
                id: "Signed_in", name: "Signed in", createdAt: Date(timeIntervalSince1970: 1_765_000_000),
                sizeBytes: 2_000_000_000, status: .loaded),
        ])
        return session
    }

    @Test func onlyAnEmulatorHasTheCard() {
        #expect(DeviceSettingsModel(session: emulator()).emulatorSnapshots != nil)
        let simulator = FakeSession(device: DeviceDescriptor(
            id: "FAKE", name: "Test iPhone", kind: .simulator, platform: .iOS, osVersion: "26.0",
            modelName: "iPhone 17", state: .booted, backendID: "fake"))
        #expect(DeviceSettingsModel(session: simulator).emulatorSnapshots == nil)
    }

    @Test func savingLoadingAndDeletingReachTheEmulator() async {
        let session = emulator()
        let model = EmulatorSnapshotsModel(session: session)
        #expect(!model.canSave)
        await model.refresh()
        #expect(model.snapshots?.map(\.name) == ["Signed in"])
        model.suggestName()
        #expect(model.newName == "Snapshot 1")
        model.newName = " Before checkout "
        #expect(model.canSave)
        await model.save()
        #expect(model.status == "Saved “Before checkout”.")
        #expect(Set(model.snapshots?.map(\.name) ?? []) == ["Signed in", "Before checkout"])

        let signedIn = try! #require(model.snapshots?.first { $0.name == "Signed in" })
        await model.load(signedIn)
        #expect(model.status == "Loaded “Signed in”.")
        await model.delete(signedIn)
        #expect(model.status == "Deleted “Signed in”.")
        #expect(model.snapshots?.map(\.name) == ["Before checkout"])
        #expect(session.events.filter {
            switch $0 {
            case .snapshotSaved, .snapshotLoaded, .snapshotDeleted: true
            default: false
            }
        }.count == 3)
    }

    @Test func aNameTheEmulatorWouldRefuseIsExplainedAndNotSaved() async {
        let session = emulator()
        let model = EmulatorSnapshotsModel(session: session)
        await model.refresh()
        model.newName = "signed IN"
        #expect(model.newNameProblem == "This emulator already has a snapshot named “signed IN”.")
        model.newName = "default_boot"
        #expect(model.newNameProblem?.contains("Quick Boot") == true)
        model.newName = "a/b"
        #expect(model.newNameProblem != nil)
        await model.save()
        #expect(model.snapshots?.count == 1)
        #expect(session.events.isEmpty)
    }

    @Test func theDetailLineSaysSizeAndState() {
        let snapshot = EmulatorSnapshot(id: "x", sizeBytes: 2_000_000_000, status: .incompatible)
        #expect(EmulatorSnapshotsModel.detail(of: snapshot) == "2 GB · Can’t be loaded")
        #expect(EmulatorSnapshotsModel.detail(of: EmulatorSnapshot(id: "x")) == "")
    }
}
