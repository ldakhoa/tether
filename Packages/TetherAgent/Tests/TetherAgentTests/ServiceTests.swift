import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherCore
import TetherCoreTesting

@Suite("Services")
struct ServiceTests {
    @Test func summarisesACrashReport() throws {
        let summary = try #require(CrashSummary(report: Data(FakeSession.sampleCrashReport.utf8)))
        #expect(summary.process == "NotesDemo")
        #expect(summary.bundleID == "com.example.Notes")
        #expect(summary.exceptionType == "EXC_BREAKPOINT")
        #expect(summary.signal == "SIGTRAP")
        #expect(summary.crashedThread == 0)
        #expect(summary.frames.first?.symbol == "NoteStore.load(id:)")
        #expect(summary.frames.first?.line == 42)
        #expect(summary.frames.first?.text == "0  NotesDemo  NoteStore.load(id:) + 212 (NoteStore.swift:42)")
        #expect(summary.text.contains("EXC_BREAKPOINT"))
        #expect(CrashSummary.summarize(Data("not a report".utf8)) == nil)
    }

    /// A fake `xcodebuild` for a project named Notes. `build` fails, or hangs, when told to.
    private struct Stub {
        let folder: URL
        let project: URL
        let xcodebuild: URL
        let pidFile: URL

        init(mode: String) throws {
            folder = FileManager.default.temporaryDirectory.appending(path: "tether-build-\(UUID().uuidString)")
            project = folder.appending(path: "Notes/Notes.xcodeproj", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
            let products = folder.appending(path: "Products")
            try FileManager.default.createDirectory(at: products.appending(path: "Notes.app"), withIntermediateDirectories: true)
            xcodebuild = folder.appending(path: "xcodebuild")
            pidFile = folder.appending(path: "pid")
            let script = """
                #!/bin/sh
                case " $* " in
                  *" -list "*)
                    echo '{"project":{"name":"Notes","schemes":["Notes","NotesTests"],"targets":["Notes"]}}' ;;
                  *" -showBuildSettings "*)
                    echo '[{"target":"Notes","buildSettings":{"WRAPPER_EXTENSION":"app","TARGET_BUILD_DIR":"\(products.path(percentEncoded: false))","FULL_PRODUCT_NAME":"Notes.app","PRODUCT_BUNDLE_IDENTIFIER":"com.example.Notes"}}]' ;;
                  *" build "*)
                    echo "CompileSwift normal arm64 ContentView.swift"
                    if [ "\(mode)" = hang ]; then sleep 30 & echo $! > '\(pidFile.path(percentEncoded: false))'; wait; fi
                    if [ "\(mode)" = fail ]; then
                      echo "/src/Notes/ContentView.swift:12:5: error: cannot find 'titel' in scope"
                      echo "** BUILD FAILED **"
                      exit 65
                    fi
                    echo "** BUILD SUCCEEDED **" ;;
                esac
                """
            try Data(script.utf8).write(to: xcodebuild)
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: xcodebuild.path(percentEncoded: false))
        }

        var service: XcodeBuildService {
            XcodeBuildService(xcodebuildURL: xcodebuild, derivedDataFolder: folder.appending(path: "Derived"))
        }
    }

    private func session() async throws -> (FakeBackend, any DeviceSession) {
        let backend = FakeBackend()
        return (backend, try await backend.openSession(for: "FAKE-IPHONE"))
    }

    @Test func buildsInstallsAndLaunches() async throws {
        let stub = try Stub(mode: "ok")
        defer { try? FileManager.default.removeItem(at: stub.folder) }
        let service = stub.service
        #expect(try await service.schemes(for: stub.project) == ["Notes", "NotesTests"])

        let (backend, session) = try await session()
        let events = Recorder<BuildEvent>()
        let result = try await service.buildAndRun(BuildRequest(projectURL: stub.project), on: session) { events.add($0) }
        #expect(result.bundleID == "com.example.Notes")
        #expect(result.scheme == "Notes")
        #expect(result.productURL.lastPathComponent == "Notes.app")
        let steps = events.all.compactMap { if case .step(let step) = $0 { step } else { nil } }
        #expect(steps == [.openingProject, .building, .installing, .launching])
        #expect(events.all.contains(.log("** BUILD SUCCEEDED **")))
        let fake = try #require(backend.fakeSession(for: "FAKE-IPHONE"))
        // The product is installed after quitting a running copy, then launched.
        #expect(fake.events == [.terminate("com.example.Notes"), .install(result.productURL), .launch("com.example.Notes")])
        #expect(try await fake.foregroundApp()?.bundleID == "com.example.Notes")
    }

    @Test func aFailedBuildThrowsABuildFailure() async throws {
        let stub = try Stub(mode: "fail")
        defer { try? FileManager.default.removeItem(at: stub.folder) }
        let (_, session) = try await session()
        let failure = await #expect(throws: BuildFailure.self) {
            try await stub.service.buildAndRun(BuildRequest(projectURL: stub.project, scheme: "Notes"), on: session) { _ in }
        }
        #expect(failure?.step == .building)
        #expect(failure?.message == "The build of Notes failed with 1 error:")
        #expect(failure?.details.first == "/src/Notes/ContentView.swift:12:5: error: cannot find 'titel' in scope")
        #expect(failure?.details.last?.hasPrefix("Full build log: ") == true)
    }

    @Test func cancellingTheTaskStopsTheBuild() async throws {
        let stub = try Stub(mode: "hang")
        defer { try? FileManager.default.removeItem(at: stub.folder) }
        let (_, session) = try await session()
        let service = stub.service
        let build = Task {
            try await service.buildAndRun(BuildRequest(projectURL: stub.project), on: session) { _ in }
        }
        // The shell creates the file before it writes the number, so wait for the number.
        let pidFile = stub.pidFile
        @Sendable func writtenPID() -> Int32? {
            guard let data = try? Data(contentsOf: pidFile) else { return nil }
            return Int32(String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines))
        }
        _ = await eventually(.seconds(10)) { writtenPID() != nil }
        let pid = try #require(writtenPID())
        let cancelled = ContinuousClock.now
        build.cancel()
        await #expect(throws: CancellationError.self) { try await build.value }
        #expect(ContinuousClock.now - cancelled < .seconds(3))
        // xcodebuild's children die with it.
        #expect(await eventually { kill(pid, 0) != 0 })
    }
}

/// Collects values pushed from any thread.
final class Recorder<Element: Sendable>: Sendable {
    private let values = Mutex<[Element]>([])
    func add(_ value: Element) { values.withLock { $0.append(value) } }
    var all: [Element] { values.withLock { $0 } }
}
