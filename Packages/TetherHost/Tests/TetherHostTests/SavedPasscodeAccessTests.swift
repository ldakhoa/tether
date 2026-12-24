import Foundation
import Synchronization
import Testing
import TetherCore
@testable import TetherHost

struct SavedPasscodeAccessTests {
    @Test func aBrowserMayOnlyWhereItEarnedItAndUntilThatEnds() {
        let saved = Mutex<[SavedPasscodeAccess.Record]>([])
        let access = SavedPasscodeAccess(save: { record in saved.withLock { $0.append(record) } })
        #expect(!access.allows("browser-1", on: "PHONE"))
        access.grant("browser-1", on: "PHONE")
        access.grant("browser-1", on: "PHONE")
        access.grant("browser-2", on: "PHONE")
        access.grant("browser-1", on: "PAD")
        #expect(access.allows("browser-1", on: "PHONE") && access.allows("browser-1", on: "PAD"))
        #expect(!access.allows("browser-2", on: "PAD") && !access.allows("browser-3", on: "PHONE"))

        access.revoke(device: "PHONE")
        #expect(!access.allows("browser-1", on: "PHONE") && access.allows("browser-1", on: "PAD"))
        access.revoke(browsers: ["browser-1"])
        #expect(!access.allows("browser-1", on: "PAD"))
        access.revoke(device: "PHONE")
        // Once for each change, and never for none.
        #expect(saved.withLock { $0 } == [
            ["PHONE": ["browser-1"]], ["PHONE": ["browser-1", "browser-2"]], ["PHONE": ["browser-1", "browser-2"], "PAD": ["browser-1"]],
            ["PAD": ["browser-1"]], [:],
        ])
    }

    @Test func theOwnersConsentIsForEveryBrowserAndReadEachTime() {
        let all = Mutex(true)
        let access = SavedPasscodeAccess(allowsAll: { all.withLock { $0 } })
        #expect(access.allows("browser-1", on: "PHONE"))
        all.withLock { $0 = false }
        #expect(!access.allows("browser-1", on: "PHONE"))
    }

    @Test func theFileOutlivesARunAndDropsBrowsersNoLongerPaired() throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "SavedPasscodeAccessTests-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let file = folder.appending(path: "Access.json")
        let first = SavedPasscodeAccess(file: file, allowsAll: { false })
        first.grant("browser-1", on: "PHONE")
        first.grant("browser-2", on: "PHONE")
        #expect(try FileManager.default.attributesOfItem(atPath: file.path)[.posixPermissions] as? Int == 0o600)

        let second = SavedPasscodeAccess(file: file, allowsAll: { false })
        #expect(second.allows("browser-1", on: "PHONE") && second.allows("browser-2", on: "PHONE"))
        second.keep(only: ["browser-2"])
        #expect(!second.allows("browser-1", on: "PHONE") && second.allows("browser-2", on: "PHONE"))
        second.revoke(device: "PHONE")
        #expect(!FileManager.default.fileExists(atPath: file.path))

        try Data("not a record".utf8).write(to: file)
        #expect(!SavedPasscodeAccess(file: file, allowsAll: { false }).allows("browser-2", on: "PHONE"))
    }
}
