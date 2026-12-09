import Foundation
import Testing
@testable import TetherRemoteHost

/// The page as `Scripts/build-remote-core.sh` builds it from `Packages/TetherRemote/Web` and this
/// package bundles it: whole, served the way `WebClientServer` expects, and within the page's
/// Content-Security-Policy.
struct BundledWebClientTests {
    let root: URL
    let index: String

    init() throws {
        root = try #require(RemoteControlServer.bundledWebRoot, "run Scripts/build-remote-core.sh")
        index = try String(contentsOf: root.appending(path: "index.html"), encoding: .utf8)
    }

    /// Every same-origin URL `text` names in `src` and `href` attributes, `new URL(...)`, or
    /// hashed asset literals emitted by Vite.
    private func references(in text: String) -> [String] {
        let pattern = /(?:src|href)="(\/[^"#]+)[^"]*"|new URL\(`(\/[^`]+)`|["'`](\/assets\/[^"'`#]+)["'`]/
        return text.matches(of: pattern).compactMap { match in (match.1 ?? match.2 ?? match.3).map(String.init) }
    }

    @Test func hasNoInlineScriptsOrStyles() {
        #expect(!index.contains("<style"))
        #expect(index.firstMatch(of: /\sstyle="/) == nil)
        #expect(index.firstMatch(of: /\son[a-z]+="/) == nil)
        // Every script is a file.
        for match in index.matches(of: /<script([^>]*)>/) {
            #expect(match.1.contains("src=\"/"), "\(match.0)")
        }
        #expect(index.firstMatch(of: /data:/) == nil)
    }

    @Test func everyFileItNamesIsAHashedAssetThatExists() throws {
        var named = references(in: index)
        let scripts = named.filter { $0.hasSuffix(".js") }
        #expect(!scripts.isEmpty)
        for script in scripts {
            named += references(in: try String(contentsOf: root.appending(path: script), encoding: .utf8))
        }
        #expect(named.contains { $0.hasSuffix(".wasm") }, "the protocol's WebAssembly")
        #expect(named.contains { $0.hasSuffix(".css") })
        #expect(named.contains { $0.hasSuffix(".svg") }, "the icon sprite")
        for path in Set(named) {
            #expect(path.hasPrefix("/\(WebClientServer.hashedAssetsFolder)/"), "\(path)")
            #expect(FileManager.default.fileExists(atPath: root.appending(path: path).path(percentEncoded: false)), "\(path)")
        }
    }

    @Test func everyFileHasAKnownType() throws {
        let files = try FileManager.default.subpathsOfDirectory(atPath: root.path(percentEncoded: false))
        for file in files where !file.hasSuffix(".br") && !file.hasSuffix(".gz") {
            var isFolder: ObjCBool = false
            FileManager.default.fileExists(atPath: root.appending(path: file).path(percentEncoded: false), isDirectory: &isFolder)
            if isFolder.boolValue { continue }
            #expect(WebClientServer.contentTypes[(file as NSString).pathExtension.lowercased()] != nil, "\(file)")
        }
    }
}
