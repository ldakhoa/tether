import Foundation
import Synchronization
import Testing
import TetherCore

@testable import TetherAndroid

private final class ResetTransport: AdbTransport {
    let isClosed: Bool
    private let replies: [ShellResult]
    private let log = Mutex<[String]>([])
    var commands: [String] { log.withLock { $0 } }

    init(user: String = "0", listing: String = "package:com.example.notes uid:10121", all: String? = nil, nextUser: String? = nil,
        result: String = "Success\n", exit: Int32 = 0, closed: Bool = false) {
        isClosed = closed
        replies = [user, listing, all ?? listing, nextUser ?? user, result].enumerated().map { index, text in
            ShellResult(standardOutput: Data(text.utf8), standardError: Data(), exitStatus: index == 4 ? exit : 0)
        }
    }

    func close() {}

    func shell(_ command: String, timeout: Duration) async throws -> ShellResult {
        let index = log.withLock { log in
            log.append(command)
            return log.count - 1
        }
        guard replies.indices.contains(index) else { throw DeviceError.unsupported("unexpected command") }
        return replies[index]
    }

    func open(
        _ service: String, onData: @escaping @Sendable (Data) -> Void, onClose: @escaping @Sendable ((any Error)?) -> Void
    ) async throws -> any AdbStreamHandle { throw DeviceError.unsupported("unexpected stream") }
}

struct AndroidAppDataTests {
    private let app = "com.example.notes"

    @Test func onlyClearsTheExactAppForTheActiveUser() async throws {
        let adb = ResetTransport(user: "11\n", listing: "package:com.example.notes uid:1110121\npackage:com.example.notes.debug uid:1110122\n")
        try await AndroidAppData.clear(app, kind: .emulator, over: adb)
        #expect(adb.commands == ["am get-current-user", "pm list packages -3 -U --user 11", "pm list packages -U --user 11",
            "am get-current-user", "pm clear --user 11 'com.example.notes'"])
    }

    @Test func refusesPhysicalDevicesAndMalformedIdentifiersBeforeCallingADB() async {
        let adb = ResetTransport()
        for kind in [DeviceKind.physical, .simulator] {
            await #expect(throws: DeviceError.self) { try await AndroidAppData.clear(app, kind: kind, over: adb) }
        }
        for target in ["", "Notes", "com..notes", ".example", "com.notes\n", "com.9notes", "com.test;", "com.'name'", "../a.b", "com." + String(repeating: "a", count: 252)] {
            await #expect(throws: DeviceError.self) { try await AndroidAppData.clear(target, kind: .emulator, over: adb) }
        }
        #expect(adb.commands.isEmpty)
    }

    @Test func refusesAmbiguousMissingSharedOrPrivilegedPackagesAndLostSessions() async {
        let entry = "package:\(app) uid:10121"
        for adb in [
            ResetTransport(user: "all"), ResetTransport(user: "-1"), ResetTransport(closed: true),
            ResetTransport(listing: ""), ResetTransport(listing: "package:\(app).debug uid:10121"),
            ResetTransport(listing: "package:\(app) uid:1000"), ResetTransport(listing: "package:\(app) uid:110121"),
            ResetTransport(listing: "\(entry)\n\(entry)"), ResetTransport(listing: "\(entry)\npackage:other.app uid:10121"),
            ResetTransport(all: "\(entry)\npackage:system.app uid:10121"), ResetTransport(all: "package:other.app uid:10121"),
            ResetTransport(all: ""), ResetTransport(nextUser: "11"), ResetTransport(nextUser: "invalid"),
        ] {
            await #expect(throws: DeviceError.self) { try await AndroidAppData.clear(app, kind: .emulator, over: adb) }
            #expect(!adb.commands.contains { $0.hasPrefix("pm clear") })
        }
    }

    @Test func requiresBothExactSuccessAndAZeroExitCodeAndNeverRetries() async {
        for adb in [ResetTransport(result: ""), ResetTransport(result: "Not Success"), ResetTransport(result: "Success\nFailed"), ResetTransport(exit: 1)] {
            await #expect(throws: DeviceError.self) { try await AndroidAppData.clear(app, kind: .emulator, over: adb) }
            #expect(adb.commands.filter { $0.hasPrefix("pm clear") }.count == 1)
        }
    }
}
