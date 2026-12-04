import Foundation
import Testing
import TetherCore
@testable import Tether

/// Settings ▸ Agents ▸ Command-Line Tool and Agent Skill, against a temporary home folder. Never
/// the real one.
@MainActor
final class CommandLineToolTests {
    let root: URL
    let home: URL
    let app: URL
    let tool: URL
    let skill: URL

    init() throws {
        root = FileManager.default.temporaryDirectory.appending(path: "CommandLineToolTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        home = root.appending(path: "home", directoryHint: .isDirectory)
        app = root.appending(path: "Applications/Tether.app", directoryHint: .isDirectory)
        tool = CommandLineToolInstaller.bundledTool(inAppBundle: app)
        skill = AgentSkillInstaller.bundledSkill(inResources: app.appending(path: "Contents/Resources"))
        let files = FileManager.default
        try files.createDirectory(at: home, withIntermediateDirectories: true)
        try files.createDirectory(at: tool.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("#!/bin/sh\necho tether\n".utf8).write(to: tool)
        try files.setAttributes([.posixPermissions: 0o755], ofItemAtPath: tool.path(percentEncoded: false))
        try files.createDirectory(at: skill, withIntermediateDirectories: true)
        try Data("---\nname: tether\n---\nVersion one\n".utf8).write(to: skill.appending(path: "SKILL.md"))
        try Data("Tools\n".utf8).write(to: skill.appending(path: "reference.md"))
    }

    deinit {
        try? FileManager.default.removeItem(at: root)
    }

    private var installer: CommandLineToolInstaller { CommandLineToolInstaller(home: home, bundledTool: tool) }
    private var skills: AgentSkillInstaller { AgentSkillInstaller(home: home, bundledSkill: skill, version: "0.1.0") }

    // MARK: The command

    @Test func installsALinkInLocalBin() throws {
        #expect(installer.linkState() == .missing)
        try installer.install()
        #expect(installer.linkState() == .linkedHere)
        let destination = try FileManager.default.destinationOfSymbolicLink(atPath: installer.linkURL.path(percentEncoded: false))
        #expect(destination == tool.path(percentEncoded: false))
        #expect(installer.linkURL.path(percentEncoded: false).hasPrefix(home.path(percentEncoded: false)))
        // Installing again changes nothing.
        try installer.install()
        #expect(installer.linkState() == .linkedHere)
    }

    @Test func leavesAnotherBinaryAlone() throws {
        try FileManager.default.createDirectory(at: installer.binFolder, withIntermediateDirectories: true)
        try Data("someone else's tether".utf8).write(to: installer.linkURL)
        #expect(installer.linkState() == .otherFile(path: installer.linkURL.path(percentEncoded: false)))
        #expect(throws: CommandLineToolInstaller.InstallError.occupied(path: installer.linkURL.path(percentEncoded: false))) {
            try installer.install()
        }
        #expect(try String(contentsOf: installer.linkURL, encoding: .utf8) == "someone else's tether")
    }

    @Test func leavesALinkToSomethingElseAlone() throws {
        let other = root.appending(path: "other-tether")
        try Data("x".utf8).write(to: other)
        try FileManager.default.createDirectory(at: installer.binFolder, withIntermediateDirectories: true)
        try FileManager.default.createSymbolicLink(at: installer.linkURL, withDestinationURL: other)
        #expect(throws: CommandLineToolInstaller.InstallError.self) { try installer.install() }
        #expect(try FileManager.default.destinationOfSymbolicLink(atPath: installer.linkURL.path(percentEncoded: false)) == other.path(percentEncoded: false))
    }

    @Test func repointsALinkToAnotherCopyOfTether() throws {
        let old = CommandLineToolInstaller.bundledTool(inAppBundle: root.appending(path: "Old/Tether.app"))
        try FileManager.default.createDirectory(at: installer.binFolder, withIntermediateDirectories: true)
        try FileManager.default.createSymbolicLink(at: installer.linkURL, withDestinationURL: old)
        #expect(installer.linkState() == .otherTether(path: old.path(percentEncoded: false)))
        try installer.install()
        #expect(installer.linkState() == .linkedHere)
    }

    @Test func findsLocalBinOnThePath() {
        let bin = home.path(percentEncoded: false) + "/.local/bin"
        #expect(installer.binFolderIsOnPath("/usr/bin:\(bin):/bin"))
        #expect(installer.binFolderIsOnPath("/usr/bin:\(bin)/"))
        #expect(installer.binFolderIsOnPath("~/.local/bin:/usr/bin"))
        #expect(installer.binFolderIsOnPath("$HOME/.local/bin"))
        #expect(!installer.binFolderIsOnPath("/usr/bin:/bin:/usr/sbin:/sbin"))
        #expect(!installer.binFolderIsOnPath(""))
    }

    @Test func findsTheToolThatRunsFirst() throws {
        #expect(installer.toolOnPath("/nonexistent:\(home.path(percentEncoded: false))/.local/bin") == nil)
        try installer.install()
        let found = installer.toolOnPath("/nonexistent:~/.local/bin")
        #expect(found.map { CommandLineToolInstaller.samePath($0, installer.linkURL) } == true)
    }

    @Test func pathLineForEachShell() {
        #expect(ShellPathSetup(shellPath: "/bin/zsh") == .zsh)
        #expect(ShellPathSetup(shellPath: "/opt/homebrew/bin/fish") == .fish)
        #expect(ShellPathSetup(shellPath: "/bin/bash") == .bash)
        #expect(ShellPathSetup(shellPath: nil) == .other)
        #expect(ShellPathSetup.zsh.line == #"export PATH="$HOME/.local/bin:$PATH""#)
        #expect(ShellPathSetup.fish.line == "fish_add_path ~/.local/bin")
        #expect(ShellPathSetup.zsh.instruction.contains("~/.zshrc"))
    }

    @Test func readsThePathFromEnvOutput() {
        #expect(LoginShellPath.parsePath(fromEnv: "HOME=/x\nPATH=/a:/b\nSHELL=/bin/zsh\n") == "/a:/b")
        #expect(LoginShellPath.parsePath(fromEnv: "welcome\n") == nil)
    }

    // MARK: The model

    private func model(path: String?, copied: @escaping @MainActor (String) -> Void = { _ in }) -> CommandLineToolModel {
        CommandLineToolModel(tool: installer, skill: skills, shell: .zsh, readPath: { path }, copy: copied)
    }

    @Test func modelAsksForThePathLineOnlyWhenLocalBinIsMissing() async throws {
        let missing = model(path: "/usr/bin:/bin")
        await missing.refresh()
        #expect(missing.needsPathLine)
        #expect(missing.statusText == "Not installed")
        #expect(missing.installTitle == "Install…")

        let present = model(path: "/usr/bin:~/.local/bin")
        await present.refresh()
        #expect(!present.needsPathLine)
        present.installTool()
        #expect(present.linkState == .linkedHere)
        #expect(present.statusText == "Installed at \(CommandLineToolInstaller.abbreviate(installer.linkURL.path(percentEncoded: false)))")
        #expect(present.installTitle == "Reinstall…")
    }

    @Test func modelSaysWhenAnotherTetherComesFirst() async throws {
        let earlier = root.appending(path: "earlier", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: earlier, withIntermediateDirectories: true)
        try FileManager.default.copyItem(at: tool, to: earlier.appending(path: "tether"))
        try installer.install()
        let model = model(path: "\(earlier.path(percentEncoded: false)):~/.local/bin")
        await model.refresh()
        #expect(model.statusText.hasPrefix("Installed, but"))
    }

    @Test func copyButtonCopiesTheLineForTheShell() {
        var copied: [String] = []
        let model = model(path: nil) { copied.append($0) }
        model.copyPathLine()
        #expect(copied == [ShellPathSetup.zsh.line])
    }

    @Test func modelReportsAnInstallError() async throws {
        try FileManager.default.createDirectory(at: installer.binFolder, withIntermediateDirectories: true)
        try Data("x".utf8).write(to: installer.linkURL)
        let model = model(path: nil)
        await model.refresh()
        model.installTool()
        #expect(model.errorMessage?.contains("not Tether’s") == true)
    }

    // MARK: The skill

    private static let skillText = "---\nname: tether\n---\nVersion one\n"
    private static let referenceText = "Tools\n"

    /// The manifest text `manifest_text` in `skill.rs` writes for version 0.1.0.
    private static let cliManifest = """
        {
          "installed_by": "tether 0.1.0",
          "files": [
            "SKILL.md",
            "reference.md"
          ]
        }

        """

    /// A skill folder exactly as `tether skill install` leaves it.
    private func writeCLIInstall(at destination: URL) throws {
        try FileManager.default.createDirectory(at: destination, withIntermediateDirectories: true)
        try Data(Self.cliManifest.utf8).write(to: destination.appending(path: ".tether-skill.json"))
        try Data(Self.skillText.utf8).write(to: destination.appending(path: "SKILL.md"))
        try Data(Self.referenceText.utf8).write(to: destination.appending(path: "reference.md"))
    }

    private func names(in folder: URL) throws -> [String] {
        try FileManager.default.contentsOfDirectory(atPath: folder.path(percentEncoded: false)).sorted()
    }

    @Test func supportsOnlyAgentsWithADocumentedSkillsFolder() {
        #expect(skills.destination(for: .claudeCode) == home.appending(path: ".claude/skills/tether", directoryHint: .isDirectory))
        for client in [AgentSetup.Client.cursor, .vsCode, .antigravity, .manual] {
            #expect(skills.state(for: client) == .unsupported)
            #expect(throws: AgentSkillInstaller.InstallError.unsupported) { try skills.install(for: client) }
        }
    }

    @Test func codexReadsTheUserScopeInAgents() {
        #expect(skills.destination(for: .codex) == home.appending(path: ".agents/skills/tether", directoryHint: .isDirectory))
        #expect(skills.skillsFolder(for: .codex) == home.appending(path: ".agents/skills", directoryHint: .isDirectory))
    }

    @Test func installsTheManifestAndTheFiles() throws {
        #expect(skills.state(for: .claudeCode) == .notInstalled)
        try skills.install(for: .claudeCode)
        let destination = try #require(skills.destination(for: .claudeCode))
        #expect(skills.state(for: .claudeCode) == .upToDate)
        #expect(try names(in: destination) == [".tether-skill.json", "SKILL.md", "reference.md"])
        #expect(try String(contentsOf: destination.appending(path: "SKILL.md"), encoding: .utf8) == Self.skillText)
        #expect(try String(contentsOf: destination.appending(path: "reference.md"), encoding: .utf8) == Self.referenceText)

        // The manifest is JSON naming the bundled files, in the CLI's layout.
        let text = try String(contentsOf: destination.appending(path: ".tether-skill.json"), encoding: .utf8)
        #expect(text == Self.cliManifest.replacingOccurrences(of: "tether 0.1.0", with: "Tether 0.1.0"))
        let object = try #require(try JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
        #expect(object["files"] as? [String] == ["SKILL.md", "reference.md"])
        #expect(object["installed_by"] as? String == "Tether 0.1.0")

        // No temporary file is left behind, and the other agent is untouched.
        #expect(try names(in: destination.deletingLastPathComponent()) == ["tether"])
        #expect(skills.state(for: .codex) == .notInstalled)
        #expect(!FileManager.default.fileExists(atPath: home.appending(path: ".agents").path(percentEncoded: false)))
    }

    @Test func readsWhatTheCommandWroteAsUpToDate() throws {
        let destination = try #require(skills.destination(for: .claudeCode))
        try writeCLIInstall(at: destination)
        #expect(skills.state(for: .claudeCode) == .upToDate)
        let codex = try #require(skills.destination(for: .codex))
        try writeCLIInstall(at: codex)
        #expect(skills.state(for: .codex) == .upToDate)
    }

    @Test func updatesACopyThatDiffersAndKeepsTheFolder() throws {
        let destination = try #require(skills.destination(for: .claudeCode))
        try writeCLIInstall(at: destination)
        try Data("---\nname: tether\n---\nVersion two\n".utf8).write(to: skill.appending(path: "SKILL.md"))
        #expect(skills.state(for: .claudeCode) == .outdated)
        // A file Tether did not write is not added, and a listed file the bundle lacks stays.
        try skills.install(for: .claudeCode)
        #expect(skills.state(for: .claudeCode) == .upToDate)
        #expect(try String(contentsOf: destination.appending(path: "SKILL.md"), encoding: .utf8).contains("Version two"))
        #expect(try names(in: destination) == [".tether-skill.json", "SKILL.md", "reference.md"])
    }

    @Test func aMissingFileMakesTheCopyOutdated() throws {
        let destination = try #require(skills.destination(for: .claudeCode))
        try writeCLIInstall(at: destination)
        try FileManager.default.removeItem(at: destination.appending(path: "reference.md"))
        #expect(skills.state(for: .claudeCode) == .outdated)
        try skills.install(for: .claudeCode)
        #expect(skills.state(for: .claudeCode) == .upToDate)
    }

    @Test func keepsAFileTheBundleNoLongerHas() throws {
        let destination = try #require(skills.destination(for: .claudeCode))
        try writeCLIInstall(at: destination)
        try Data("old".utf8).write(to: destination.appending(path: "old.md"))
        try Data(Self.cliManifest.replacingOccurrences(of: "\"reference.md\"", with: "\"reference.md\",\n    \"old.md\"").utf8)
            .write(to: destination.appending(path: ".tether-skill.json"))
        #expect(skills.state(for: .claudeCode) == .upToDate)
        try Data("changed".utf8).write(to: destination.appending(path: "SKILL.md"))
        try skills.install(for: .claudeCode)
        #expect(try String(contentsOf: destination.appending(path: "old.md"), encoding: .utf8) == "old")
    }

    @Test func aFolderWithAnExtraFileIsForeignAndStaysUntouched() throws {
        let destination = try #require(skills.destination(for: .claudeCode))
        try writeCLIInstall(at: destination)
        try Data("mine".utf8).write(to: destination.appending(path: "notes.md"))
        try Data("changed".utf8).write(to: destination.appending(path: "SKILL.md"))
        #expect(skills.state(for: .claudeCode) == .foreign)
        #expect(throws: AgentSkillInstaller.InstallError.foreign(path: destination.path(percentEncoded: false))) {
            try skills.install(for: .claudeCode)
        }
        #expect(try names(in: destination) == [".tether-skill.json", "SKILL.md", "notes.md", "reference.md"])
        #expect(try String(contentsOf: destination.appending(path: "SKILL.md"), encoding: .utf8) == "changed")
        #expect(try String(contentsOf: destination.appending(path: ".tether-skill.json"), encoding: .utf8) == Self.cliManifest)
    }

    @Test func aFolderWithoutAManifestIsForeign() throws {
        let destination = try #require(skills.destination(for: .claudeCode))
        try FileManager.default.createDirectory(at: destination, withIntermediateDirectories: true)
        try Data("my own skill".utf8).write(to: destination.appending(path: "SKILL.md"))
        #expect(skills.state(for: .claudeCode) == .foreign)
        #expect(throws: AgentSkillInstaller.InstallError.self) { try skills.install(for: .claudeCode) }
        #expect(try String(contentsOf: destination.appending(path: "SKILL.md"), encoding: .utf8) == "my own skill")
        #expect(try names(in: destination) == ["SKILL.md"])

        // Taking the manifest out of Tether's own copy makes it the person's.
        let codex = try #require(skills.destination(for: .codex))
        try skills.install(for: .codex)
        try FileManager.default.removeItem(at: codex.appending(path: ".tether-skill.json"))
        #expect(skills.state(for: .codex) == .foreign)
    }

    @Test func anEmptyFolderCanBeInstalledInto() throws {
        let destination = try #require(skills.destination(for: .claudeCode))
        try FileManager.default.createDirectory(at: destination, withIntermediateDirectories: true)
        #expect(skills.state(for: .claudeCode) == .notInstalled)
        try skills.install(for: .claudeCode)
        #expect(skills.state(for: .claudeCode) == .upToDate)
    }

    @Test func aSymbolicLinkAtThePathIsForeign() throws {
        let destination = try #require(skills.destination(for: .claudeCode))
        let elsewhere = root.appending(path: "elsewhere", directoryHint: .isDirectory)
        try writeCLIInstall(at: elsewhere)
        try FileManager.default.createDirectory(at: destination.deletingLastPathComponent(), withIntermediateDirectories: true)
        try FileManager.default.createSymbolicLink(at: destination, withDestinationURL: elsewhere)
        #expect(skills.state(for: .claudeCode) == .foreign)
        #expect(throws: AgentSkillInstaller.InstallError.self) { try skills.install(for: .claudeCode) }
        #expect(try String(contentsOf: elsewhere.appending(path: "SKILL.md"), encoding: .utf8) == Self.skillText)
    }

    @Test func aFileAtThePathIsForeign() throws {
        let destination = try #require(skills.destination(for: .claudeCode))
        try FileManager.default.createDirectory(at: destination.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("x".utf8).write(to: destination)
        #expect(skills.state(for: .claudeCode) == .foreign)
        #expect(throws: AgentSkillInstaller.InstallError.self) { try skills.install(for: .claudeCode) }
    }

    @Test func aManifestMayOnlyNamePlainFiles() throws {
        let destination = try #require(skills.destination(for: .claudeCode))
        try FileManager.default.createDirectory(at: destination, withIntermediateDirectories: true)
        let manifest = destination.appending(path: ".tether-skill.json")
        for listed in ["../x", "a/b", "a\\\\b", "..", ".", ""] {
            try Data(#"{"files": ["\#(listed)"]}"#.utf8).write(to: manifest)
            #expect(AgentSkillInstaller.readManifest(in: destination) == nil, "\(listed)")
            // Not usable as a manifest, so the manifest itself is an entry Tether does not own.
            #expect(skills.state(for: .claudeCode) == .foreign, "\(listed)")
        }
        // The entry a bad manifest names does not become Tether's.
        try Data("x".utf8).write(to: destination.appending(path: "x"))
        try Data(#"{"files": ["../x", "SKILL.md"]}"#.utf8).write(to: manifest)
        #expect(skills.state(for: .claudeCode) == .foreign)
        #expect(throws: AgentSkillInstaller.InstallError.self) { try skills.install(for: .claudeCode) }
        // The manifest cannot list itself, and not valid JSON is no manifest.
        try Data(#"{"files": [".tether-skill.json"]}"#.utf8).write(to: manifest)
        #expect(AgentSkillInstaller.readManifest(in: destination) == nil)
        try Data("not json".utf8).write(to: manifest)
        #expect(AgentSkillInstaller.readManifest(in: destination) == nil)
        try Data(#"{"files": ["SKILL.md"]}"#.utf8).write(to: manifest)
        #expect(AgentSkillInstaller.readManifest(in: destination) == ["SKILL.md"])
    }

    @Test func modelInstallsAndUpdatesSkillRows() async throws {
        let model = model(path: nil)
        await model.refresh()
        #expect(model.skillState(for: .claudeCode) == .notInstalled)
        #expect(model.skillState(for: .cursor) == .unsupported)
        model.installSkill(for: .claudeCode)
        #expect(model.skillState(for: .claudeCode) == .upToDate)
        #expect(model.errorMessage == nil)
    }

    // MARK: The built app

    /// The test host is the built Tether.app: install its own tool and skill into the temporary
    /// home and run the command through the link.
    @Test func installsTheBuiltAppsToolAndSkill() throws {
        let builtTool = CommandLineToolInstaller.bundledTool(inAppBundle: Bundle.main.bundleURL)
        try #require(FileManager.default.isExecutableFile(atPath: builtTool.path(percentEncoded: false)), "the build embeds Contents/Helpers/tether")
        let installer = CommandLineToolInstaller(home: home, bundledTool: builtTool)
        try installer.install()
        #expect(installer.linkState() == .linkedHere)

        let process = Process()
        process.executableURL = installer.linkURL
        process.arguments = ["--help"]
        process.environment = ["HOME": home.path(percentEncoded: false), "PATH": "/usr/bin:/bin"]
        let output = Pipe()
        process.standardOutput = output
        try process.run()
        let data = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        #expect(process.terminationStatus == 0)
        #expect(String(decoding: data, as: UTF8.self).contains("Usage:"))

        let builtSkill = AgentSkillInstaller.bundledSkill(inResources: try #require(Bundle.main.resourceURL))
        let skills = AgentSkillInstaller(home: home, bundledSkill: builtSkill, version: "0.1.0")
        try skills.install(for: .claudeCode)
        #expect(skills.state(for: .claudeCode) == .upToDate)
        let installed = try #require(skills.destination(for: .claudeCode))
        let text = try String(contentsOf: installed.appending(path: "SKILL.md"), encoding: .utf8)
        #expect(text.hasPrefix("---\nname: tether"))
    }
}
