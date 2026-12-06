import Foundation
import Testing
import TetherCore
import TetherCoreTesting
import TetherInspector
import TetherInspectorTesting

@MainActor
@Suite struct BuildModelTests {
    let session = makeFakeSession()
    let service = FakeBuildService(stepDelay: .milliseconds(10), linesPerStep: 2)
    let store = InMemoryBuildSettingsStore()
    let project = URL(filePath: "/Projects/NotesDemo/NotesDemo.xcodeproj")

    private func makeModel() -> BuildModel {
        BuildModel(session: session, service: service, store: store)
    }

    @Test func cannotBuildWithoutAProject() async {
        let model = makeModel()
        #expect(!model.canBuild)
        await model.buildAndRun()
        #expect(model.phase == .idle)
        #expect(service.requests.isEmpty)
    }

    @Test func choosingAProjectLoadsItsSchemes() async {
        let model = makeModel()
        await model.chooseProject(project)
        #expect(model.projectURL == project)
        #expect(model.schemes == ["NotesDemo", "NotesDemoWidgets"])
        #expect(model.scheme == nil)
        #expect(model.canBuild)
    }

    @Test func rejectsFilesThatAreNotProjects() async {
        let model = makeModel()
        await model.chooseProject(URL(filePath: "/Projects/Package.swift"))
        #expect(model.projectURL == nil)
        #expect(model.schemesError != nil)
    }

    @Test func findsTheProjectInAFolder() async throws {
        let folder = try makeTemporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let manager = FileManager.default
        try manager.createDirectory(at: folder.appending(path: "App.xcodeproj"), withIntermediateDirectories: true)
        #expect(BuildModel.project(at: folder)?.lastPathComponent == "App.xcodeproj")
        try manager.createDirectory(at: folder.appending(path: "App.xcworkspace"), withIntermediateDirectories: true)
        let model = makeModel()
        await model.chooseProject(folder)
        #expect(model.projectURL?.lastPathComponent == "App.xcworkspace")
        #expect(model.schemesError == nil)

        let empty = try makeTemporaryFolder()
        defer { try? manager.removeItem(at: empty) }
        await model.chooseProject(empty)
        #expect(model.projectURL?.lastPathComponent == "App.xcworkspace")
        #expect(model.schemesError != nil)
    }

    @Test func acceptsAndroidGradleProjectsAndNestedAndroidFolders() async throws {
        let folder = try makeTemporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let androidDir = folder.appending(path: "android", directoryHint: .isDirectory)
        let appDir = androidDir.appending(path: "app", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: appDir, withIntermediateDirectories: true)
        try Data("include(\":app\")\n".utf8).write(to: androidDir.appending(path: "settings.gradle.kts"))
        try Data("plugins {}\n".utf8).write(to: appDir.appending(path: "build.gradle.kts"))

        #expect(BuildModel.project(at: folder, platform: .android)?.lastPathComponent == "android")
        #expect(BuildModel.project(at: appDir.appending(path: "build.gradle.kts"), platform: .android)?.lastPathComponent == "android")

        let androidSession = FakeSession(device: DeviceDescriptor(
            id: "PFOLD", name: "Pixel 9 Pro Fold", kind: .emulator, platform: .android,
            osVersion: "15", modelName: "Pixel 9 Pro Fold", state: .booted, backendID: "android-emulator"
        ))
        let model = BuildModel(session: androidSession, service: service, store: InMemoryBuildSettingsStore())
        #expect(model.isAndroid)
        await model.chooseProject(folder)
        #expect(model.projectURL?.lastPathComponent == "android")
        #expect(model.schemesError == nil)
    }

    @Test func showsWhenSchemesCannotBeRead() async {
        service.failSchemes(with: "xcodebuild isn’t installed.")
        let model = makeModel()
        await model.chooseProject(project)
        #expect(model.schemes.isEmpty)
        #expect(model.schemesError == "xcodebuild isn’t installed.")
    }

    @Test func succeedsAndReportsEveryStep() async {
        let model = makeModel()
        await model.chooseProject(project)
        model.scheme = "NotesDemoWidgets"
        model.configuration = .release
        await model.buildAndRun()
        guard case .succeeded(let result) = model.phase else {
            Issue.record("Expected success, got \(model.phase)")
            return
        }
        #expect(result.scheme == "NotesDemoWidgets")
        #expect(model.completedSteps == Set(BuildStep.allCases))
        #expect(model.log.count == BuildStep.allCases.count * 2)
        #expect(model.lastLogLine?.hasPrefix("Launching") == true)
        #expect(model.elapsed != nil)
        #expect(service.requests == [BuildRequest(projectURL: project, scheme: "NotesDemoWidgets", configuration: "Release")])
    }

    @Test func automaticSchemeSendsNoScheme() async {
        let model = makeModel()
        await model.chooseProject(project)
        await model.buildAndRun()
        #expect(service.requests.first?.scheme == nil)
        #expect(service.requests.first?.configuration == "Debug")
    }

    @Test func aRunInstallsAndLaunchesOnTheDeviceThroughTheService() async throws {
        let service = FakeBuildService(stepDelay: .milliseconds(10), linesPerStep: 1, drivesDevice: true)
        let model = BuildModel(session: session, service: service, store: store)
        await model.chooseProject(project)
        await model.buildAndRun()
        let product = URL(filePath: "/tmp/Build/Products/Debug-iphonesimulator/NotesDemo.app")
        #expect(session.events == [.terminate("com.example.NotesDemo"), .install(product), .launch("com.example.NotesDemo")])
        #expect(try await session.foregroundApp()?.bundleID == "com.example.NotesDemo")
        guard case .succeeded(let result) = model.phase else {
            Issue.record("expected success, got \(model.phase)")
            return
        }
        #expect(result.bundleID == "com.example.NotesDemo")
        #expect(model.completedSteps == Set(BuildStep.allCases))
        #expect(model.fullLog.contains("Installing NotesDemo.app"))
        #expect(model.fullLog.contains("Launching com.example.NotesDemo"))

        // Run again: the running copy is quit first, then installed and launched again.
        await model.buildAndRun()
        #expect(session.events.count == 6)
        #expect(Array(session.events.suffix(3)) == [.terminate("com.example.NotesDemo"), .install(product), .launch("com.example.NotesDemo")])
    }

    @Test func aDeviceThatCannotInstallFailsAtTheInstallingStep() async {
        let service = FakeBuildService(stepDelay: .milliseconds(10), linesPerStep: 1, drivesDevice: true)
        let refusing = ScriptedSession(base: session)
        refusing.fail(.installApp, message: "The app’s signature isn’t valid for this device.")
        let model = BuildModel(session: refusing, service: service, store: store)
        await model.chooseProject(project)
        await model.buildAndRun()
        guard case .failed(let failure) = model.phase else {
            Issue.record("expected a failure, got \(model.phase)")
            return
        }
        #expect(failure.step == .installing)
        #expect(failure.message.contains("signature isn’t valid"))
        #expect(model.currentStep == .installing)
        #expect(!session.events.contains(.launch("com.example.NotesDemo")))
    }

    @Test func showsTheFailureAndItsDetails() async {
        service.fail(with: FakeBuildService.sampleFailure)
        let model = makeModel()
        await model.chooseProject(project)
        await model.buildAndRun()
        #expect(model.phase == .failed(FakeBuildService.sampleFailure))
        #expect(model.currentStep == .building)
        #expect(model.completedSteps == [.openingProject])
        #expect(model.fullLog.contains("cannot find 'loadCache' in scope"))
        #expect(model.canBuild)
    }

    @Test func otherErrorsBecomeAFailureAtTheCurrentStep() async {
        let model = BuildModel(session: session, service: ThrowingBuildService(), store: store)
        await model.chooseProject(project)
        await model.buildAndRun()
        #expect(model.phase == .failed(BuildFailure(step: .installing, message: "No space left.")))
    }

    @Test func stopCancelsTheRun() async {
        service.hold(at: .building)
        let model = makeModel()
        await model.chooseProject(project)
        model.start()
        await waitUntil { model.currentStep == .building }
        #expect(model.isRunning)
        #expect(model.completedSteps == [.openingProject])
        model.stop()
        await waitUntil { model.phase == .cancelled }
        #expect(!model.isRunning)
        #expect(model.currentStep == .building)
    }

    @Test func remembersProjectSchemeAndConfigurationPerDevice() async {
        let model = makeModel()
        await model.chooseProject(project)
        model.scheme = "NotesDemo"
        model.configuration = .release
        #expect(store.settings(for: session.device.id) == RememberedBuildSettings(
            projectURL: project, scheme: "NotesDemo", configuration: .release
        ))

        let restored = makeModel()
        #expect(restored.projectURL == project)
        #expect(restored.scheme == "NotesDemo")
        #expect(restored.configuration == .release)

        let otherDevice = FakeSession(device: FakeBackend.sampleDevices()[1])
        let other = BuildModel(session: otherDevice, service: service, store: store)
        #expect(other.projectURL == nil)
        #expect(other.configuration == .debug)
    }

    @Test func aRememberedSchemeTheProjectLostGoesBackToAutomatic() async {
        store.save(RememberedBuildSettings(projectURL: project, scheme: "Removed", configuration: .debug), for: session.device.id)
        let model = makeModel()
        #expect(model.scheme == "Removed")
        await model.loadSchemes()
        #expect(model.scheme == nil)
        #expect(store.settings(for: session.device.id)?.scheme == nil)
    }

    @Test func userDefaultsStoreRoundTrips() throws {
        let suite = "TetherInspectorTests.\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = UserDefaultsBuildSettingsStore(defaults: defaults)
        let settings = RememberedBuildSettings(projectURL: project, scheme: "NotesDemo", configuration: .release)
        #expect(store.settings(for: "A") == nil)
        store.save(settings, for: "A")
        #expect(UserDefaultsBuildSettingsStore(defaults: defaults).settings(for: "A") == settings)
        #expect(store.settings(for: "B") == nil)
    }
}

/// Reaches Installing, then throws an error that isn't a `BuildFailure`.
private final class ThrowingBuildService: BuildService {
    func schemes(for projectURL: URL) async throws -> [String] { [] }

    func buildAndRun(
        _ request: BuildRequest,
        on session: any DeviceSession,
        events: @escaping @Sendable (BuildEvent) -> Void
    ) async throws -> BuildResult {
        events(.step(.openingProject))
        events(.step(.building))
        events(.step(.installing))
        throw DeviceError.operationFailed("No space left.")
    }
}
