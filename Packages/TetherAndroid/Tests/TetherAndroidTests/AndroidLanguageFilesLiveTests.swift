import Foundation
import Testing
import TetherCore

@testable import TetherAndroid

/// The language and app-file calls against a real emulator, at session level (the MCP server is
/// tested against simulators and fakes; TetherAgent does not depend on this package). Run inside
/// `Scripts/with-emulator.sh --no-boot`, like `AndroidLiveTests`:
///
///     Scripts/heavy.sh swift build -j 8 --build-tests --package-path Packages/TetherAndroid
///     TETHER_ANDROID_LIVE_TESTS=1 Scripts/with-emulator.sh --no-boot TetherTest-Android \
///         swift test --skip-build --package-path Packages/TetherAndroid --filter AndroidLanguageFilesLiveTests
///
/// It installs a debuggable test app and a non-debuggable one, and uninstalls both at the end.
@Suite(
    .enabled(
        if: ProcessInfo.processInfo.environment["TETHER_ANDROID_LIVE_TESTS"] == "1"
            && ProcessInfo.processInfo.environment["TETHER_EMULATOR_CONSOLE_PORT"] != nil,
        "set TETHER_ANDROID_LIVE_TESTS=1 and run inside Scripts/with-emulator.sh --no-boot"))
struct AndroidLanguageFilesLiveTests {
    let environment = ProcessInfo.processInfo.environment

    @Test func languageAndFilesOnAnEmulator() async throws {
        let id = DeviceID(try #require(environment["TETHER_EMULATOR_AVD"]))
        let port = try #require(environment["TETHER_EMULATOR_CONSOLE_PORT"].flatMap(Int.init))
        let backend = AndroidBackend()
        try await backend.boot(id, consolePort: port)
        let session = try await backend.openAndroidSession(for: id)
        let debuggable = "dev.tether.testapp.debuggable"
        let plain = "dev.tether.testapp"
        let scratch = FileManager.default.temporaryDirectory.appending(path: "tether-android-files-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: scratch) }

        do {
            // MARK: language
            let locale = try await session.deviceLocale()
            print("LIVE language read: \(locale.languageTag)")
            #expect(locale.language == "en")
            let refused = await #expect(throws: DeviceError.self) { try await session.setDeviceLocale(DeviceLocale(language: "fr", region: "FR")) }
            print("LIVE language set: \(refused?.localizedDescription ?? "no error")")
            #expect(refused?.localizedDescription.contains("without root") == true)
            #expect(try await session.deviceLocale() == locale)

            // MARK: files
            let debuggableAPK = try #require(Bundle.module.url(forResource: "TetherDebugApp", withExtension: "apk", subdirectory: "Fixtures"))
            let plainAPK = try #require(Bundle.module.url(forResource: "TetherTestApp", withExtension: "apk", subdirectory: "Fixtures"))
            try await session.installApp(at: debuggableAPK)
            try await session.installApp(at: plainAPK)

            let top = try await session.listAppFiles(of: debuggable, group: nil, path: "")
            print("LIVE list /: \(top.map { "\($0.name) [\($0.kind)]" })")
            #expect(top.contains { $0.name == "cache" && $0.kind == .folder })

            let note = scratch.appending(path: "note.txt")
            try Data("hello from the Mac\n".utf8).write(to: note)
            try await session.pushAppFile(of: debuggable, group: nil, path: "files/notes/note.txt", from: note)
            let listing = try await session.listAppFiles(of: debuggable, group: nil, path: "files/notes")
            print("LIVE list files/notes: \(listing.map { "\($0.name) \($0.size)B" })")
            #expect(listing.map(\.name) == ["note.txt"] && listing.first?.size == 19)
            let info = try await session.appFileInfo(of: debuggable, group: nil, path: "files/notes/note.txt")
            #expect(info?.kind == .file && info?.size == 19)
            #expect(try await session.appFileInfo(of: debuggable, group: nil, path: "files/none.txt") == nil)

            // Replace, then read both ways, a limit included.
            let second = scratch.appending(path: "second.txt")
            try Data("replaced\n".utf8).write(to: second)
            try await session.pushAppFile(of: debuggable, group: nil, path: "files/notes/note.txt", from: second)
            let pulled = scratch.appending(path: "pulled.txt")
            #expect(try await session.pullAppFile(of: debuggable, group: nil, path: "files/notes/note.txt", to: pulled, limit: nil) == 9)
            #expect(try String(contentsOf: pulled, encoding: .utf8) == "replaced\n")
            let cut = scratch.appending(path: "cut.txt")
            #expect(try await session.pullAppFile(of: debuggable, group: nil, path: "files/notes/note.txt", to: cut, limit: 3) == 3)
            #expect(try String(contentsOf: cut, encoding: .utf8) == "rep")

            // Binary bytes survive both directions, 300 kB of them.
            let blob = Data((0..<300_000).map { UInt8($0 % 253) })
            let blobURL = scratch.appending(path: "blob.bin")
            try blob.write(to: blobURL)
            try await session.pushAppFile(of: debuggable, group: nil, path: "files/blob.bin", from: blobURL)
            let back = scratch.appending(path: "blob-back.bin")
            #expect(try await session.pullAppFile(of: debuggable, group: nil, path: "files/blob.bin", to: back, limit: nil) == 300_000)
            #expect(try Data(contentsOf: back) == blob)
            print("LIVE binary round trip: 300000 bytes identical")

            // A link is reported and never followed, in either direction.
            _ = try await session.runShell("run-as \(debuggable) ln -s /data/local/tmp files/leak")
            let leak = try await session.appFileInfo(of: debuggable, group: nil, path: "files/leak")
            #expect(leak?.kind == .link)
            let leakRead = await #expect(throws: (any Error).self) {
                try await session.pullAppFile(of: debuggable, group: nil, path: "files/leak", to: scratch.appending(path: "leak.out"), limit: nil)
            }
            let leakWrite = await #expect(throws: (any Error).self) { try await session.pushAppFile(of: debuggable, group: nil, path: "files/leak/x.txt", from: note) }
            print("LIVE link read: \(leakRead?.localizedDescription ?? "-") | link write: \(leakWrite?.localizedDescription ?? "-")")
            #expect(try await session.runShell("ls /data/local/tmp/x.txt 2>&1").output.contains("No such file"))

            // Paths that leave the container never reach the device.
            let escape = await #expect(throws: (any Error).self) { try await session.listAppFiles(of: debuggable, group: nil, path: "../../..") }
            print("LIVE escape: \(escape?.localizedDescription ?? "-")")

            // An app that is not debuggable, and one that is not installed.
            let notDebuggable = await #expect(throws: (any Error).self) { try await session.listAppFiles(of: plain, group: nil, path: "") }
            print("LIVE not debuggable: \(notDebuggable?.localizedDescription ?? "-")")
            #expect(notDebuggable?.localizedDescription.contains("not debuggable") == true)
            let unknown = await #expect(throws: (any Error).self) { try await session.listAppFiles(of: "dev.tether.not.installed", group: nil, path: "") }
            print("LIVE not installed: \(unknown?.localizedDescription ?? "-")")

            // No staging file is left behind.
            let left = try await session.listAppFiles(of: debuggable, group: nil, path: "files")
            #expect(!left.contains { $0.name.hasPrefix(".tether-") })
        } catch {
            Issue.record(error)
        }
        _ = try? await session.runShell("run-as \(debuggable) rm -f files/leak")
        try? await session.uninstallApp(bundleID: debuggable)
        try? await session.uninstallApp(bundleID: plain)
        await session.invalidate()
        try? await backend.shutdown(id)
    }
}
