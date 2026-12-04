import Foundation
import Testing

@testable import TetherWebInspectorWindows

@Suite struct FrontEndFilesTests {
    @Test func theProtocolMatchesTheTargetsVersion() {
        let names = ["13.0", "18.4", "26.0", "26.4", "27.0", "notes"]
        #expect(FrontEndFiles.legacyVersion(for: "27.0", among: names) == "27.0")
        #expect(FrontEndFiles.legacyVersion(for: "27.1", among: names) == "27.0")
        #expect(FrontEndFiles.legacyVersion(for: "26.3", among: names) == "26.0")
        #expect(FrontEndFiles.legacyVersion(for: "26.4.1", among: names) == "26.4")
        // Older than every description: the oldest; unknown: the newest.
        #expect(FrontEndFiles.legacyVersion(for: "12.0", among: names) == "13.0")
        #expect(FrontEndFiles.legacyVersion(for: nil, among: names) == "27.0")
        #expect(FrontEndFiles.legacyVersion(for: "27.0", among: []) == nil)
    }

    @Test func stringsFollowThePersonsLanguageElseEnglish() {
        let folders = ["en", "fr", "fr_CA", "zh_CN", "zh_TW", "pt_BR", "pt_PT"]
        #expect(FrontEndFiles.language(for: ["fr-CA"], among: folders) == "fr_CA")
        #expect(FrontEndFiles.language(for: ["fr-BE"], among: folders) == "fr")
        #expect(FrontEndFiles.language(for: ["zh-Hans-CN"], among: folders) == "zh_CN")
        #expect(FrontEndFiles.language(for: ["xx", "pt-BR"], among: folders) == "pt_BR")
        #expect(FrontEndFiles.language(for: ["xx"], among: folders) == "en")
        #expect(FrontEndFiles.language(for: ["xx"], among: ["de"]) == nil)
    }

    @Test func onlyFilesInsideTheFolderAreServed() throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: "frontend-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder.appending(path: "Protocol"), withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        try Data("<html>".utf8).write(to: folder.appending(path: "Main.html"))
        try Data("x".utf8).write(to: folder.appending(path: "Protocol/Commands.js"))
        try Data("secret".utf8).write(to: folder.deletingLastPathComponent().appending(path: "outside-\(folder.lastPathComponent)"))
        defer { try? FileManager.default.removeItem(at: folder.deletingLastPathComponent().appending(path: "outside-\(folder.lastPathComponent)")) }
        let files = FrontEndFiles(folder: folder)
        #expect(files.file(at: "/Main.html") != nil)
        #expect(files.file(at: "/Protocol/Commands.js") != nil)
        #expect(files.file(at: "/Protocol") == nil)
        #expect(files.file(at: "/missing.js") == nil)
        #expect(files.file(at: "/../outside-\(folder.lastPathComponent)") == nil)
        #expect(files.file(at: "/Protocol/%2E%2E/%2E%2E/outside-\(folder.lastPathComponent)") == nil)
        #expect(files.file(at: "/Protocol%2F..%2F..%2Foutside-\(folder.lastPathComponent)") == nil)

        let url = URL(string: "tether-inspector://frontend/Main.html")!
        let (data, type) = try #require(FrontEndSchemeHandler.response(for: url, in: files))
        #expect(String(decoding: data, as: UTF8.self) == "<html>")
        #expect(type == "text/html; charset=utf-8")
        #expect(FrontEndSchemeHandler.response(for: URL(string: "tether-inspector://other/Main.html")!, in: files) == nil)
        #expect(FrontEndSchemeHandler.response(for: URL(string: "file:///etc/hosts")!, in: files) == nil)
    }

    @Test func theSystemsFrontEndIsFoundWhenThisMacHasOne() throws {
        guard let files = FrontEndFiles.system() else {
            // Reported, not failed: a Mac without Safari's Web Inspector files cannot run the window.
            print("Skipped: this Mac has no Web Inspector front end at \(FrontEndFiles.systemFramework).")
            return
        }
        #expect(files.isComplete())
        #expect(files.backendCommandsPath(forIOS: "27.0")?.hasPrefix("Protocol/Legacy/iOS/") == true)
        #expect(files.localizedStringsPath(preferredLanguages: ["en"]) == "en.lproj/localizedStrings.js")
    }
}
