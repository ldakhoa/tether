import Foundation
import Testing

@testable import TetherCore

struct DeviceLocaleTests {
    @Test func aLanguageIsSpelledTheWayADeviceSpellsIt() throws {
        #expect(try DeviceLocale.parseLanguage("fr") == "fr")
        #expect(try DeviceLocale.parseLanguage("FR") == "fr")
        #expect(try DeviceLocale.parseLanguage(" zh-hans ") == "zh-Hans")
        #expect(try DeviceLocale.parseLanguage("zh_Hant") == "zh-Hant")
        for bad in ["", "f", "french", "fr-FR-x", "fr-F", "12", "fr-1234"] {
            #expect(throws: DeviceLocaleProblem.self, "\(bad)") { try DeviceLocale.parseLanguage(bad) }
        }
    }

    @Test func aRegionIsTwoLettersOrThreeDigits() throws {
        #expect(try DeviceLocale.parseRegion("fr") == "FR")
        #expect(try DeviceLocale.parseRegion("419") == "419")
        for bad in ["", "F", "France", "1", "4190"] {
            #expect(throws: DeviceLocaleProblem.self, "\(bad)") { try DeviceLocale.parseRegion(bad) }
        }
    }

    @Test func aLocaleNamesBothParts() throws {
        #expect(try DeviceLocale.parse("fr_FR") == DeviceLocale(language: "fr", region: "FR"))
        #expect(try DeviceLocale.parse("pt-br") == DeviceLocale(language: "pt", region: "BR"))
        #expect(try DeviceLocale.parse("zh-Hans_CN") == DeviceLocale(language: "zh-Hans", region: "CN"))
        #expect(throws: DeviceLocaleProblem.self) { try DeviceLocale.parse("fr") }
        #expect(throws: DeviceLocaleProblem.self) { try DeviceLocale.parse("fr_FR_x_y") }
    }

    @Test func aDeviceReportsInItsOwnSpelling() {
        #expect(DeviceLocale.parseReported("en-VN") == DeviceLocale(language: "en", region: "VN"))
        #expect(DeviceLocale.parseReported("vi") == DeviceLocale(language: "vi"))
        #expect(DeviceLocale.parseReported("zh-Hans-CN") == DeviceLocale(language: "zh-Hans", region: "CN"))
        #expect(DeviceLocale.parseReported("not a locale") == nil)
    }

    @Test func aLocaleIsWrittenAsATagAndAnIdentifier() {
        let locale = DeviceLocale(language: "fr", region: "FR")
        #expect(locale.languageTag == "fr-FR")
        #expect(locale.identifier == "fr_FR")
        #expect(DeviceLocale(language: "ar").identifier == "ar")
    }
}

struct AppFilePathTests {
    @Test func aPathStaysInsideTheContainer() throws {
        #expect(try AppFilePath.normalize("Documents/notes.txt") == "Documents/notes.txt")
        #expect(try AppFilePath.normalize("./Documents//a/./b/") == "Documents/a/b")
        #expect(try AppFilePath.normalize("") == "")
        #expect(try AppFilePath.normalize(".") == "")
        #expect(try AppFilePath.normalize("a..b/..c") == "a..b/..c")
        for bad in ["..", "../x", "Documents/../../x", "a/b/..", "/etc/passwd", "~/Documents", "~", "a\0b", String(repeating: "a/", count: 600)] {
            #expect(throws: AppFilesProblem.self, "\(bad.prefix(20))") { try AppFilePath.normalize(bad) }
        }
    }

    @Test func aFilePathCannotBeTheContainer() throws {
        #expect(throws: AppFilesProblem.self) { try AppFilePath.normalizeFile("") }
        #expect(throws: AppFilesProblem.self) { try AppFilePath.normalizeFile("/") }
        #expect(try AppFilePath.normalizeFile("tmp/x.json") == "tmp/x.json")
    }
}

struct LocalAppContainerTests {
    /// A container folder with a few files, and a folder beside it that must stay out of reach.
    private struct Fixture {
        let parent: URL
        let root: URL
        let outside: URL
        let container: LocalAppContainer

        init() throws {
            parent = FileManager.default.temporaryDirectory.appending(path: "tether-appfiles-\(UUID().uuidString)")
            root = parent.appending(path: "container")
            outside = parent.appending(path: "outside")
            let manager = FileManager.default
            try manager.createDirectory(at: root.appending(path: "Documents"), withIntermediateDirectories: true)
            try manager.createDirectory(at: root.appending(path: "Library/Preferences"), withIntermediateDirectories: true)
            try manager.createDirectory(at: outside, withIntermediateDirectories: true)
            try Data("hello".utf8).write(to: root.appending(path: "Documents/notes.txt"))
            try Data("secret".utf8).write(to: outside.appending(path: "secret.txt"))
            container = LocalAppContainer(root: root)
        }

        func remove() { try? FileManager.default.removeItem(at: parent) }

        func text(_ path: String) -> String? {
            (try? Data(contentsOf: root.appending(path: path))).flatMap { String(data: $0, encoding: .utf8) }
        }
    }

    @Test func aFolderListsWhatIsInIt() throws {
        let fixture = try Fixture()
        defer { fixture.remove() }
        let top = try fixture.container.list(path: "").sorted { $0.name < $1.name }
        #expect(top.map(\.name) == ["Documents", "Library"])
        #expect(top.allSatisfy { $0.kind == .folder })
        let documents = try fixture.container.list(path: "Documents")
        #expect(documents.count == 1)
        #expect(documents[0].name == "notes.txt")
        #expect(documents[0].kind == .file)
        #expect(documents[0].size == 5)
        #expect(documents[0].modified != nil)
    }

    @Test func infoSaysWhatIsAtAPathOrNothing() throws {
        let fixture = try Fixture()
        defer { fixture.remove() }
        #expect(try fixture.container.info(path: "Documents/notes.txt")?.size == 5)
        #expect(try fixture.container.info(path: "Documents")?.kind == .folder)
        #expect(try fixture.container.info(path: "Documents/missing.txt") == nil)
        #expect(try fixture.container.info(path: "NoFolder/missing.txt") == nil)
        #expect(try fixture.container.info(path: "")?.kind == .folder)
    }

    @Test func aMissingFolderOrAFileAsFolderIsOneSentence() throws {
        let fixture = try Fixture()
        defer { fixture.remove() }
        #expect(throws: AppFilesProblem.self) { try fixture.container.list(path: "Nope") }
        #expect(throws: AppFilesProblem.self) { try fixture.container.list(path: "Documents/notes.txt") }
    }

    @Test func aLinkIsReportedAndNeverFollowed() throws {
        let fixture = try Fixture()
        defer { fixture.remove() }
        let manager = FileManager.default
        try manager.createSymbolicLink(at: fixture.root.appending(path: "Documents/leak.txt"), withDestinationURL: fixture.outside.appending(path: "secret.txt"))
        try manager.createSymbolicLink(at: fixture.root.appending(path: "Documents/leakdir"), withDestinationURL: fixture.outside)
        let listing = try fixture.container.list(path: "Documents")
        #expect(listing.first { $0.name == "leak.txt" }?.kind == .link)
        #expect(try fixture.container.info(path: "Documents/leak.txt")?.kind == .link)

        let destination = fixture.parent.appending(path: "pulled.txt")
        // Reading through a link to a file, or through a link to a folder, both fail.
        #expect(throws: AppFilesProblem.self) { try fixture.container.pull(path: "Documents/leak.txt", to: destination, limit: nil) }
        #expect(throws: AppFilesProblem.self) { try fixture.container.pull(path: "Documents/leakdir/secret.txt", to: destination, limit: nil) }
        #expect(throws: AppFilesProblem.self) { try fixture.container.list(path: "Documents/leakdir") }
        #expect(!manager.fileExists(atPath: destination.path))

        // Writing through either fails and leaves the outside file alone.
        let source = fixture.parent.appending(path: "source.txt")
        try Data("new".utf8).write(to: source)
        #expect(throws: AppFilesProblem.self) { try fixture.container.push(path: "Documents/leak.txt", from: source) }
        #expect(throws: AppFilesProblem.self) { try fixture.container.push(path: "Documents/leakdir/secret.txt", from: source) }
        #expect(throws: AppFilesProblem.self) { try fixture.container.push(path: "Documents/leakdir/new/deep.txt", from: source) }
        #expect(try String(contentsOf: fixture.outside.appending(path: "secret.txt"), encoding: .utf8) == "secret")
        #expect(!manager.fileExists(atPath: fixture.outside.appending(path: "new").path))
    }

    @Test func aFileIsCopiedOutWithinALimit() throws {
        let fixture = try Fixture()
        defer { fixture.remove() }
        let whole = fixture.parent.appending(path: "out/whole.txt")
        #expect(try fixture.container.pull(path: "Documents/notes.txt", to: whole, limit: nil) == 5)
        #expect(try String(contentsOf: whole, encoding: .utf8) == "hello")
        let part = fixture.parent.appending(path: "out/part.txt")
        #expect(try fixture.container.pull(path: "Documents/notes.txt", to: part, limit: 3) == 3)
        #expect(try String(contentsOf: part, encoding: .utf8) == "hel")
        let none = fixture.parent.appending(path: "out/none.txt")
        #expect(try fixture.container.pull(path: "Documents/notes.txt", to: none, limit: 0) == 0)
        #expect(throws: AppFilesProblem.self) { try fixture.container.pull(path: "Documents", to: none, limit: nil) }
        #expect(throws: AppFilesProblem.self) { try fixture.container.pull(path: "Documents/missing", to: none, limit: nil) }
    }

    @Test func aLargeFileIsCopiedInPieces() throws {
        let fixture = try Fixture()
        defer { fixture.remove() }
        let big = Data((0..<(700 * 1024)).map { UInt8($0 % 251) })
        try big.write(to: fixture.root.appending(path: "Documents/big.bin"))
        let destination = fixture.parent.appending(path: "big.bin")
        #expect(try fixture.container.pull(path: "Documents/big.bin", to: destination, limit: nil) == UInt64(big.count))
        #expect(try Data(contentsOf: destination) == big)
        let limited = fixture.parent.appending(path: "big-limited.bin")
        #expect(try fixture.container.pull(path: "Documents/big.bin", to: limited, limit: 300_000) == 300_000)
        #expect(try Data(contentsOf: limited) == big.prefix(300_000))
    }

    @Test func aFileIsReplacedAndNewFoldersAreMade() throws {
        let fixture = try Fixture()
        defer { fixture.remove() }
        let source = fixture.parent.appending(path: "source.txt")
        try Data("changed".utf8).write(to: source)
        try fixture.container.push(path: "Documents/notes.txt", from: source)
        #expect(fixture.text("Documents/notes.txt") == "changed")
        try fixture.container.push(path: "tmp/deep/new.txt", from: source)
        #expect(fixture.text("tmp/deep/new.txt") == "changed")
        // No staging file is left behind.
        let left = try FileManager.default.contentsOfDirectory(atPath: fixture.root.appending(path: "Documents").path)
        #expect(left == ["notes.txt"])
    }

    @Test func aFolderIsNotWrittenOverAndASourceMustExist() throws {
        let fixture = try Fixture()
        defer { fixture.remove() }
        let source = fixture.parent.appending(path: "source.txt")
        try Data("x".utf8).write(to: source)
        #expect(throws: AppFilesProblem.self) { try fixture.container.push(path: "Documents", from: source) }
        #expect(throws: AppFilesProblem.self) { try fixture.container.push(path: "Documents/a.txt", from: fixture.parent.appending(path: "none")) }
        #expect(throws: AppFilesProblem.self) { try fixture.container.push(path: "../x.txt", from: source) }
        #expect(throws: AppFilesProblem.self) { try fixture.container.push(path: "", from: source) }
    }
}
