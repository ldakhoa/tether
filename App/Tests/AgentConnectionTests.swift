import Foundation
import Synchronization
import Testing
import TetherCore
@testable import Tether

/// A home folder of its own, deleted when the test ends.
private final class TemporaryHome {
    let url: URL

    init() throws {
        url = FileManager.default.temporaryDirectory
            .appending(path: "AgentConnectionTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
    }

    deinit { try? FileManager.default.removeItem(at: url) }

    /// A folder of fake tools: empty executable files with these names.
    func toolFolder(_ tools: [String]) throws -> URL {
        let folder = url.appending(path: "bin", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        for tool in tools {
            let file = folder.appending(path: tool)
            try Data("#!/bin/sh\nexit 0\n".utf8).write(to: file)
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: file.path(percentEncoded: false))
        }
        return folder
    }
}

/// Records what the service runs and answers with scripted outcomes, in order.
private final class ScriptedRunner: Sendable {
    private let state: Mutex<(requests: [ProcessRequest], outcomes: [ProcessOutcome])>

    init(_ outcomes: [ProcessOutcome]) {
        state = Mutex((requests: [], outcomes: outcomes))
    }

    var requests: [ProcessRequest] { state.withLock { $0.requests } }

    func run(_ request: ProcessRequest) -> ProcessOutcome {
        state.withLock { state in
            state.requests.append(request)
            return state.outcomes.isEmpty ? ProcessOutcome(status: 0) : state.outcomes.removeFirst()
        }
    }
}

private final class OpenedLinks: Sendable {
    let urls = Mutex<[URL]>([])
}

private let helper = URL(filePath: #"/Applications/My "Apps"/Tether.app/Contents/MacOS/tether-mcp"#)

private func service(
    home: URL,
    path: String = "",
    runner: ScriptedRunner = ScriptedRunner([]),
    links: OpenedLinks = OpenedLinks(),
    opens: Bool = true,
    schemes: Set<String> = [],
    apps: Set<String> = []
) -> LiveAgentConnectionService {
    LiveAgentConnectionService(
        home: home,
        searchPath: { path },
        run: { runner.run($0) },
        openURL: { url in
            links.urls.withLock { $0.append(url) }
            return opens
        },
        handlesScheme: { schemes.contains($0) },
        hasApp: { apps.contains($0) }
    )
}

struct AgentConnectionServiceTests {
    @Test func searchPathPutsTheLoginShellFirstAndAddsTheUsualFolders() {
        let home = URL(filePath: "/Users/someone")
        let path = ToolSearchPath.combined(loginShellPath: "/custom/bin:/usr/bin::/opt/homebrew/bin", home: home)
        let folders = path.split(separator: ":").map(String.init)
        #expect(folders.prefix(3) == ["/custom/bin", "/usr/bin", "/opt/homebrew/bin"])
        #expect(folders.contains("/Users/someone/.local/bin"))
        #expect(folders.contains("/usr/local/bin"))
        #expect(Set(folders).count == folders.count)
        #expect(!ToolSearchPath.combined(loginShellPath: nil, home: home).isEmpty)
    }

    @Test func searchPathAsksTheLoginShellOnce() async {
        let runner = ScriptedRunner([ProcessOutcome(status: 0, standardOutput: "/from/shell:/usr/bin\n")])
        let search = ToolSearchPath(home: URL(filePath: "/Users/someone"), shell: "/bin/zsh", run: { runner.run($0) })
        // Two callers at once (two rows checking their tools) still make one lookup.
        async let early = search.value()
        async let alsoEarly = search.value()
        let first = await early
        #expect(await alsoEarly == first)
        let second = await search.value()
        #expect(first == second)
        #expect(first.hasPrefix("/from/shell:/usr/bin:"))
        #expect(runner.requests.count == 1)
        #expect(runner.requests.first?.arguments == ["-l", "-c", "printenv PATH"])
        #expect(runner.requests.first?.timeout == .seconds(3))
    }

    @Test func findsExecutablesOnThePath() throws {
        let home = try TemporaryHome()
        let bin = try home.toolFolder(["claude"])
        let path = "/nonexistent:\(bin.path(percentEncoded: false))"
        #expect(ToolSearchPath.find("claude", in: path)?.lastPathComponent == "claude")
        #expect(ToolSearchPath.find("codex", in: path) == nil)
        #expect(ToolSearchPath.find("../claude", in: path) == nil)
    }

    @Test func availabilityFollowsToolsSchemesAndAntigravity() async throws {
        let home = try TemporaryHome()
        let bin = try home.toolFolder(["codex"])
        let live = service(home: home.url, path: bin.path(percentEncoded: false), schemes: ["cursor"])
        #expect(await !live.isAvailable(.claudeCode))
        #expect(await live.isAvailable(.codex))
        #expect(await live.isAvailable(.cursor))
        #expect(await !live.isAvailable(.vsCode))
        #expect(await !live.isAvailable(.antigravity))

        try FileManager.default.createDirectory(at: home.url.appending(path: ".gemini/config"), withIntermediateDirectories: true)
        #expect(await live.isAvailable(.antigravity))
        let withApp = service(home: URL(filePath: "/nonexistent"), apps: [LiveAgentConnectionService.antigravityBundleIdentifier])
        #expect(await withApp.isAvailable(.antigravity))
    }

    @Test func claudeCodeRemovesThenAddsAndIgnoresTheRemoveFailure() async throws {
        let home = try TemporaryHome()
        let bin = try home.toolFolder(["claude"])
        let path = bin.path(percentEncoded: false)
        let runner = ScriptedRunner([
            ProcessOutcome(status: 1, standardError: "No MCP server found with name: tether"),
            ProcessOutcome(status: 0),
        ])
        let result = await service(home: home.url, path: path, runner: runner).connect(.claudeCode, executableURL: helper)
        #expect(result == .connected)
        let requests = runner.requests
        #expect(requests.map(\.arguments) == [
            ["mcp", "remove", "--scope", "user", "tether"],
            ["mcp", "add", "--scope", "user", "tether", "--", helper.path(percentEncoded: false)],
        ])
        #expect(requests.allSatisfy { $0.executable.lastPathComponent == "claude" && $0.environment["PATH"] == path })
    }

    @Test func aFailingCLIReportsItsError() async throws {
        let home = try TemporaryHome()
        let bin = try home.toolFolder(["codex"])
        let runner = ScriptedRunner([ProcessOutcome(status: 2, standardError: "\n  Error: config is read-only  \nmore detail\n")])
        let result = await service(home: home.url, path: bin.path(percentEncoded: false), runner: runner)
            .connect(.codex, executableURL: helper)
        #expect(result == .failed("codex: Error: config is read-only"))
        #expect(runner.requests.map(\.arguments) == [["mcp", "add", "tether", "--", helper.path(percentEncoded: false)]])

        #expect(LiveAgentConnectionService.reason(for: ProcessOutcome(status: 3), tool: "codex") == "codex failed with status 3.")
        #expect(LiveAgentConnectionService.reason(for: ProcessOutcome(status: 15, timedOut: true), tool: "codex") == "codex didn’t finish in time.")
    }

    @Test func aMissingCLIFailsWithoutRunningAnything() async throws {
        let home = try TemporaryHome()
        let runner = ScriptedRunner([])
        let result = await service(home: home.url, path: "/nonexistent", runner: runner).connect(.claudeCode, executableURL: helper)
        #expect(result == .failed("Couldn’t find the claude command on this Mac."))
        #expect(runner.requests.isEmpty)
    }

    @Test func linksAreHandedOffToTheClient() async throws {
        let home = try TemporaryHome()
        let links = OpenedLinks()
        let live = service(home: home.url, links: links)
        #expect(await live.connect(.cursor, executableURL: helper) == .handedOff)
        #expect(await live.connect(.vsCode, executableURL: helper) == .handedOff)
        #expect(links.urls.withLock { $0 } == [
            AgentSetup.cursorInstallURL(executableURL: helper),
            AgentSetup.vsCodeInstallURL(executableURL: helper),
        ])
        let failing = service(home: home.url, opens: false)
        #expect(await failing.connect(.vsCode, executableURL: helper) == .failed("No app on this Mac opens vscode links."))
    }

    private func antigravityFile(_ home: TemporaryHome) -> URL {
        home.url.appending(path: ".gemini/config/mcp_config.json")
    }

    @Test func antigravityCreatesAMissingFileAndFolder() async throws {
        let home = try TemporaryHome()
        #expect(await service(home: home.url).connect(.antigravity, executableURL: helper) == .connected)
        let data = try Data(contentsOf: antigravityFile(home))
        let document = try #require(try JSONSerialization.jsonObject(with: data) as? [String: [String: [String: Any]]])
        #expect(document["mcpServers"]?["tether"]?["command"] as? String == helper.path(percentEncoded: false))
    }

    @Test func antigravityFillsAnEmptyFileAndKeepsItsPermissions() async throws {
        let home = try TemporaryHome()
        let file = antigravityFile(home)
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data().write(to: file)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: file.path(percentEncoded: false))

        #expect(await service(home: home.url).connect(.antigravity, executableURL: helper) == .connected)
        let attributes = try FileManager.default.attributesOfItem(atPath: file.path(percentEncoded: false))
        #expect((attributes[.posixPermissions] as? NSNumber)?.intValue == 0o600)
        let document = try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any])
        #expect(document.keys.sorted() == ["mcpServers"])
    }

    @Test func antigravityKeepsOtherServers() async throws {
        let home = try TemporaryHome()
        let file = antigravityFile(home)
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(#"{"other": 1, "mcpServers": {"git": {"command": "git-mcp", "args": []}}}"#.utf8).write(to: file)

        #expect(await service(home: home.url).connect(.antigravity, executableURL: helper) == .connected)
        let document = try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? [String: Any])
        #expect(document["other"] as? Int == 1)
        #expect((document["mcpServers"] as? [String: Any])?.keys.sorted() == ["git", "tether"])
    }

    @Test func antigravityLeavesAFileThatIsNotAnObjectAlone() async throws {
        let home = try TemporaryHome()
        let file = antigravityFile(home)
        try FileManager.default.createDirectory(at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        let original = Data("// my servers\n{\"mcpServers\": {}}".utf8)
        try original.write(to: file)

        let result = await service(home: home.url).connect(.antigravity, executableURL: helper)
        #expect(result == .failed("~/.gemini/config/mcp_config.json isn’t a JSON object, so Tether left it unchanged."))
        #expect(try Data(contentsOf: file) == original)

        let odd = Data(#"{"mcpServers": ["git"]}"#.utf8)
        try odd.write(to: file)
        let oddResult = await service(home: home.url).connect(.antigravity, executableURL: helper)
        #expect(oddResult == .failed("“mcpServers” in ~/.gemini/config/mcp_config.json isn’t a JSON object, so Tether left it unchanged."))
        #expect(try Data(contentsOf: file) == odd)
    }

    @Test func antigravityWritesThroughALinkedFile() async throws {
        let home = try TemporaryHome()
        let link = antigravityFile(home)
        let target = home.url.appending(path: "dotfiles/mcp_config.json")
        try FileManager.default.createDirectory(at: link.deletingLastPathComponent(), withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(#"{"mcpServers": {"git": {"command": "git-mcp"}}}"#.utf8).write(to: target)
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: target)

        #expect(await service(home: home.url).connect(.antigravity, executableURL: helper) == .connected)
        let attributes = try FileManager.default.attributesOfItem(atPath: link.path(percentEncoded: false))
        #expect(attributes[.type] as? FileAttributeType == .typeSymbolicLink)
        let document = try #require(try JSONSerialization.jsonObject(with: Data(contentsOf: target)) as? [String: [String: Any]])
        #expect(document["mcpServers"]?.keys.sorted() == ["git", "tether"])
    }

    @Test func runsARealProcessWithItsEnvironmentAndTimeout() async {
        let outcome = await ProcessRunning.run(ProcessRequest(
            executable: URL(filePath: "/bin/sh"),
            arguments: ["-c", #"echo "$TETHER_TEST_VALUE"; echo oops >&2; exit 3"#],
            environment: ["TETHER_TEST_VALUE": "a b"]
        ))
        #expect(outcome.status == 3)
        #expect(outcome.standardOutput == "a b\n")
        #expect(outcome.standardError == "oops\n")
        #expect(!outcome.timedOut)

        let slow = await ProcessRunning.run(ProcessRequest(
            executable: URL(filePath: "/bin/sleep"),
            arguments: ["10"],
            timeout: .milliseconds(200)
        ))
        #expect(slow.timedOut)
        #expect(!slow.succeeded)

        let missing = await ProcessRunning.run(ProcessRequest(executable: URL(filePath: "/nonexistent/tool"), arguments: []))
        #expect(missing.status == -1)
        #expect(!missing.standardError.isEmpty)
    }

    @Test func aBackgroundProcessThatKeepsTheOutputOpenDoesNotHoldUpTheResult() async {
        let clock = ContinuousClock()
        let started = clock.now
        let outcome = await ProcessRunning.run(ProcessRequest(
            executable: URL(filePath: "/bin/sh"),
            arguments: ["-c", "sleep 8 & echo done"]
        ))
        #expect(outcome.status == 0)
        #expect(outcome.standardOutput == "done\n")
        #expect(clock.now - started < .seconds(5))
    }
}

private func scratchDefaults() -> UserDefaults {
    let name = "AgentClientsModelTests-\(UUID().uuidString)"
    let defaults = UserDefaults(suiteName: name)!
    defaults.removePersistentDomain(forName: name)
    return defaults
}

@MainActor
struct AgentClientsModelTests {
    @Test func startsCheckingThenShowsWhatIsInstalled() async {
        let fake = FakeAgentConnectionService(available: [.claudeCode, .cursor])
        let model = AgentClientsModel(service: fake, executableURL: helper, store: nil)
        #expect(model.state(of: .claudeCode) == .checking)
        model.refresh()
        await model.waitForRefresh()
        #expect(model.state(of: .claudeCode) == .ready)
        #expect(model.state(of: .cursor) == .ready)
        #expect(model.state(of: .codex) == .notFound)
        #expect(model.state(of: .vsCode) == .notFound)
        #expect(AgentClientsModel.connectableClients == [.claudeCode, .codex, .cursor, .vsCode, .antigravity])
    }

    @Test func connectsHandsOffAndFails() async {
        let fake = FakeAgentConnectionService(results: [.codex: .failed("codex: no permission")])
        let model = AgentClientsModel(service: fake, executableURL: helper, store: nil)
        model.refresh()
        await model.waitForRefresh()

        await model.connect(.claudeCode)
        #expect(model.state(of: .claudeCode) == .connected)
        await model.connect(.cursor)
        #expect(model.state(of: .cursor) == .handedOff)
        #expect(model.state(of: .cursor).summary(for: .cursor) == "Confirm in Cursor")
        await model.connect(.codex)
        #expect(model.state(of: .codex) == .failed("codex: no permission"))
        #expect(model.state(of: .codex).actionTitle == "Try Again")
        #expect(fake.connectCalls.map(\.client) == [.claudeCode, .cursor, .codex])
        #expect(fake.connectCalls.allSatisfy { $0.executableURL == helper })

        fake.setResult(.connected, for: .codex)
        await model.connect(.codex)
        #expect(model.state(of: .codex) == .connected)
    }

    @Test func showsConnectingWhileTheServiceWorks() async throws {
        let fake = FakeAgentConnectionService(delay: .milliseconds(300))
        let model = AgentClientsModel(service: fake, executableURL: helper, store: nil)
        let connecting = Task { await model.connect(.antigravity) }
        try await Task.sleep(for: .milliseconds(50))
        #expect(model.state(of: .antigravity) == .connecting)
        #expect(model.state(of: .antigravity).actionTitle == nil)
        await connecting.value
        #expect(model.state(of: .antigravity) == .connected)
    }

    @Test func remembersConnectionsInTheStore() async {
        let defaults = scratchDefaults()
        let fake = FakeAgentConnectionService()
        let first = AgentClientsModel(service: fake, executableURL: helper, store: defaults)
        await first.connect(.claudeCode)
        await first.connect(.vsCode)

        let second = AgentClientsModel(service: fake, executableURL: helper, store: defaults)
        second.refresh()
        await second.waitForRefresh()
        #expect(second.state(of: .claudeCode) == .connected)
        // The first model asked for the confirmation; a later launch only knows a link was sent.
        #expect(first.state(of: .vsCode) == .handedOff)
        #expect(second.state(of: .vsCode) == .sent)
        #expect(second.state(of: .vsCode).summary(for: .vsCode) == "Sent to VS Code")
        #expect(second.state(of: .vsCode).tone == .neutral)
        #expect(second.state(of: .vsCode).actionTitle == "Reconnect")
        #expect(second.state(of: .codex) == .ready)
    }

    @Test func aMovedAppPointsAtAnotherCopyUntilReconnected() async {
        let defaults = scratchDefaults()
        let fake = FakeAgentConnectionService()
        let old = URL(filePath: "/Users/someone/Downloads/Tether.app/Contents/MacOS/tether-mcp")
        await AgentClientsModel(service: fake, executableURL: old, store: defaults).connect(.codex)

        let moved = AgentClientsModel(service: fake, executableURL: helper, store: defaults)
        moved.refresh()
        await moved.waitForRefresh()
        #expect(moved.state(of: .codex) == .otherCopy(path: old.path(percentEncoded: false)))
        #expect(moved.state(of: .codex).summary(for: .codex) == "Points to another copy")
        #expect(moved.state(of: .codex).actionTitle == "Reconnect")

        await moved.connect(.codex)
        #expect(moved.state(of: .codex) == .connected)
        #expect(fake.connectCalls.last?.executableURL == helper)
    }

    @Test func remembersNothingWithoutAStore() async {
        let fake = FakeAgentConnectionService()
        await AgentClientsModel(service: fake, executableURL: helper, store: nil).connect(.codex)
        let next = AgentClientsModel(service: fake, executableURL: helper, store: nil)
        next.refresh()
        await next.waitForRefresh()
        #expect(next.state(of: .codex) == .ready)
    }

    @Test func theDemoShowsAFixedMix() async {
        let path = helper.path(percentEncoded: false)
        let model = AgentClientsModel(
            service: FakeAgentConnectionService.demo(),
            executableURL: helper,
            store: nil,
            connections: AgentClientsModel.demoConnections(helperPath: path)
        )
        model.refresh()
        await model.waitForRefresh()
        #expect(model.state(of: .claudeCode) == .connected)
        #expect(model.state(of: .codex) == .ready)
        #expect(model.state(of: .cursor) == .sent)
        #expect(model.state(of: .vsCode) == .notFound)
        if case .otherCopy = model.state(of: .antigravity) {} else {
            Issue.record("Antigravity should point at another copy")
        }
    }

    @Test func theTestHostUsesTheFakeService() {
        #expect(AppEnvironment.demo().agentConnections is FakeAgentConnectionService)
    }
}

@MainActor
struct SettingsPaneRequestTests {
    @Test func handsOverThePaneAndTheSectionOnce() {
        let request = SettingsPaneRequest()
        #expect(request.takePane() == nil)
        request.open(.agents, scrollingTo: .connectAgent)
        #expect(request.serial == 1)
        #expect(request.takePane() == .agents)
        #expect(request.takePane() == nil)
        #expect(request.takeItem(in: .general) == nil)
        #expect(request.takeItem(in: .agents) == .connectAgent)
        #expect(request.takeItem(in: .agents) == nil)
        request.open(.remote)
        #expect(request.serial == 2)
        #expect(request.takeItem(in: .remote) == nil)
    }

    @Test func showingAPaneClearsASearchThatHidesIt() {
        var navigation = SettingsNavigation(selection: .general)
        navigation.search("screenshot")
        #expect(!navigation.visiblePanes.contains(.agents))
        navigation.show(.agents)
        #expect(navigation.selection == .agents)
        #expect(navigation.query.isEmpty)

        navigation.search("Cursor")
        #expect(navigation.visiblePanes == [.agents])
        navigation.show(.agents)
        #expect(navigation.query == "Cursor")
    }
}
