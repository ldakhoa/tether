import Foundation
import Testing
import TetherCore
@testable import TetherDaemonCore

private func device(
    _ id: String, _ name: String, kind: DeviceKind = .simulator, state: DeviceState = .shutdown
) -> DeviceDescriptor {
    DeviceDescriptor(
        id: DeviceID(rawValue: id), name: name, kind: kind, platform: .iOS, osVersion: "27.0",
        modelName: "iPhone 17", state: state, backendID: "test"
    )
}

private func temporaryFolder() throws -> URL {
    let folder = FileManager.default.temporaryDirectory.appending(path: "recency-\(UUID().uuidString)")
    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    return folder
}

@Test func theRecentOrderSurvivesARestart() async throws {
    let folder = try temporaryFolder()
    defer { try? FileManager.default.removeItem(at: folder) }
    let file = folder.appending(path: "RecentDevices.json")
    let start = Date(timeIntervalSinceReferenceDate: 800_000_000)

    let first = DeviceRecency(file: file, simulatorDevices: nil)
    await first.note([device("a", "Alpha", state: .booted), device("b", "Bravo"), device("c", "Charlie")], now: start)
    await first.note(
        [device("a", "Alpha"), device("b", "Bravo"), device("c", "Charlie", state: .booted)],
        now: start.addingTimeInterval(120))

    let second = DeviceRecency(file: file, simulatorDevices: nil)
    let stopped = [device("a", "Alpha"), device("b", "Bravo"), device("c", "Charlie")]
    let order = await second.ordered(stopped, now: start.addingTimeInterval(240))
    #expect(order.map(\.name) == ["Charlie", "Alpha", "Bravo"])
}

@Test func theRecentOrderKeepsKindsTogetherAndUnusableDevicesLast() async throws {
    let folder = try temporaryFolder()
    defer { try? FileManager.default.removeItem(at: folder) }
    let recency = DeviceRecency(file: folder.appending(path: "RecentDevices.json"), simulatorDevices: nil)
    let order = await recency.ordered([
        device("e", "Emulator", kind: .emulator, state: .booted),
        device("p", "Phone", kind: .physical, state: .unavailable),
        device("s10", "Simulator 10"),
        device("s2", "Simulator 2"),
        device("r", "Running", state: .booted),
        device("d", "Device", kind: .physical),
    ])
    #expect(order.map(\.name) == ["Running", "Simulator 2", "Simulator 10", "Device", "Emulator", "Phone"])
}

@Test func aSimulatorStartedElsewhereCountsAsUsedThen() async throws {
    let folder = try temporaryFolder()
    defer { try? FileManager.default.removeItem(at: folder) }
    let older = "00000000-0000-0000-0000-00000000A001"
    let newer = "00000000-0000-0000-0000-00000000A002"
    for (id, time) in [(older, 700_000_000.0), (newer, 710_000_000.0)] {
        let record = folder.appending(path: "devices/\(id)/device.plist")
        try FileManager.default.createDirectory(at: record.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data().write(to: record)
        try FileManager.default.setAttributes(
            [.modificationDate: Date(timeIntervalSinceReferenceDate: time)], ofItemAtPath: record.path)
    }
    let recency = DeviceRecency(
        file: folder.appending(path: "RecentDevices.json"), simulatorDevices: folder.appending(path: "devices"))
    let order = await recency.ordered([device(older, "Alpha"), device(newer, "Bravo")])
    #expect(order.map(\.name) == ["Bravo", "Alpha"])
}
