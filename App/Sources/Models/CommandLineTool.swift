import Foundation
import Observation
import TetherCore

// Settings ▸ Agents ▸ Command-Line Tool and Agent Skill: the `tether` command inside the app,
// linked from ~/.local/bin, and the skill that teaches agents Tether's tools, copied into the
// skills folder of each agent that documents one. Nothing here needs administrator rights.

/// Links `~/.local/bin/tether` to the tool inside this app.
struct CommandLineToolInstaller: Sendable {
    /// What is at `~/.local/bin/tether`.
    enum LinkState: Equatable, Sendable {
        case missing
        /// A link to this app's tool.
        case linkedHere
        /// A link to the tool inside another copy of Tether (one that was moved or replaced);
        /// installing points it at this one.
        case otherTether(path: String)
        /// Something Tether did not put there. Installing leaves it alone.
        case otherFile(path: String)
    }

    enum InstallError: LocalizedError, Equatable {
        case occupied(path: String)

        var errorDescription: String? {
            switch self {
            case .occupied(let path):
                "\(CommandLineToolInstaller.abbreviate(path)) is already there and is not Tether’s. Remove it or rename it, then install again."
            }
        }
    }

    static let toolName = Tether.identity.commandName

    let home: URL
    let bundledTool: URL

    var binFolder: URL { home.appending(path: ".local/bin", directoryHint: .isDirectory) }
    var linkURL: URL { binFolder.appending(path: Self.toolName) }

    /// Where an app bundle keeps the tool.
    static func bundledTool(inAppBundle bundleURL: URL) -> URL {
        bundleURL.appending(path: "Contents/Helpers/tether")
    }

    func linkState(fileManager: FileManager = .default) -> LinkState {
        let path = linkURL.path(percentEncoded: false)
        if let destination = try? fileManager.destinationOfSymbolicLink(atPath: path) {
            let target = URL(filePath: destination, relativeTo: binFolder).standardizedFileURL
            if Self.samePath(target, bundledTool) { return .linkedHere }
            if target.path(percentEncoded: false).hasSuffix("/Contents/Helpers/tether") {
                return .otherTether(path: target.path(percentEncoded: false))
            }
            return .otherFile(path: path)
        }
        return fileManager.fileExists(atPath: path) ? .otherFile(path: path) : .missing
    }

    /// Makes `~/.local/bin` if needed and links the tool there. Replaces only a link to another
    /// copy of Tether's tool.
    func install(fileManager: FileManager = .default) throws {
        switch linkState(fileManager: fileManager) {
        case .linkedHere:
            return
        case .otherFile(let path):
            throw InstallError.occupied(path: path)
        case .otherTether:
            try fileManager.removeItem(at: linkURL)
        case .missing:
            break
        }
        try fileManager.createDirectory(at: binFolder, withIntermediateDirectories: true)
        try fileManager.createSymbolicLink(at: linkURL, withDestinationURL: bundledTool)
    }

    /// Whether `PATH` has `~/.local/bin` in it, spelled out or with `~` or `$HOME`.
    func binFolderIsOnPath(_ path: String) -> Bool {
        Self.entries(of: path, home: home).contains { Self.samePath($0, binFolder) }
    }

    /// The first `tether` on `PATH` that can run.
    func toolOnPath(_ path: String, fileManager: FileManager = .default) -> URL? {
        Self.entries(of: path, home: home)
            .map { $0.appending(path: Self.toolName) }
            .first { fileManager.isExecutableFile(atPath: $0.path(percentEncoded: false)) }
    }

    static func entries(of path: String, home: URL) -> [URL] {
        let homePath = home.path(percentEncoded: false)
        return path.split(separator: ":").map(String.init).filter { !$0.isEmpty }.map { entry in
            var expanded = entry
            if expanded == "~" || expanded.hasPrefix("~/") {
                expanded = homePath + expanded.dropFirst()
            } else if expanded == "$HOME" || expanded.hasPrefix("$HOME/") {
                expanded = homePath + expanded.dropFirst(5)
            }
            return URL(filePath: expanded, directoryHint: .isDirectory)
        }
    }

    static func samePath(_ lhs: URL, _ rhs: URL) -> Bool {
        func normal(_ url: URL) -> String {
            var path = url.standardizedFileURL.resolvingSymlinksInPath().path(percentEncoded: false)
            while path.count > 1 && path.hasSuffix("/") { path.removeLast() }
            return path
        }
        return normal(lhs) == normal(rhs)
    }

    static func abbreviate(_ path: String) -> String {
        (path as NSString).abbreviatingWithTildeInPath
    }
}

/// The line that puts `~/.local/bin` on the PATH, for the person's shell.
enum ShellPathSetup: Equatable, Sendable {
    case zsh, bash, fish, other

    init(shellPath: String?) {
        switch (shellPath.map { ($0 as NSString).lastPathComponent }) {
        case "zsh": self = .zsh
        case "bash": self = .bash
        case "fish": self = .fish
        default: self = .other
        }
    }

    var line: String {
        switch self {
        case .fish: "fish_add_path ~/.local/bin"
        case .zsh, .bash, .other: #"export PATH="$HOME/.local/bin:$PATH""#
        }
    }

    /// Where the line goes, as one sentence.
    var instruction: String {
        switch self {
        case .zsh: "Add this line to ~/.zshrc, then open a new Terminal window:"
        case .bash: "Add this line to ~/.bash_profile, then open a new Terminal window:"
        case .fish: "Run this once in fish; it keeps the setting:"
        case .other: "Add this line to your shell’s startup file, then open a new Terminal window:"
        }
    }
}

/// Installs the bundled skill folder into an agent's skills folder the way `tether skill install`
/// does (`Core/crates/tether-cli/src/skill.rs`), so the app and the command agree on what is
/// installed.
///
/// A manifest, `.tether-skill.json`, in the skill's folder lists the files Tether wrote. A folder
/// is Tether's when every entry in it is the manifest or a file the manifest lists. Any other
/// folder, a symbolic link, or a file at that path is someone else's and is never written to.
/// An install writes the manifest first, then each file through a temporary file and a rename,
/// and never deletes the folder.
struct AgentSkillInstaller: Sendable {
    enum State: Equatable, Sendable {
        /// The agent documents no skills folder Tether knows of.
        case unsupported
        case notInstalled
        case upToDate
        /// Tether's copy, with a file missing or different from this version's.
        case outdated
        /// Something at the path that Tether did not write.
        case foreign
    }

    enum InstallError: LocalizedError, Equatable {
        case unsupported
        case foreign(path: String)
        case missingBundledSkill

        var errorDescription: String? {
            switch self {
            case .unsupported: "This agent has no skills folder Tether can install into."
            case .foreign(let path): "\(CommandLineToolInstaller.abbreviate(path)) is not Tether’s, so Tether leaves it alone."
            case .missingBundledSkill: "This build of Tether doesn’t include the skill."
            }
        }
    }

    /// What is at the skill's path.
    private enum Found {
        case absent
        case foreign
        /// A folder Tether wrote, or an empty one; the file names its manifest lists, if any.
        case ours(listed: [String])
    }

    static let skillName = "tether"
    /// The same name the `tether` command writes.
    static let manifestName = ".tether-skill.json"

    let home: URL
    let bundledSkill: URL
    /// The app's version, recorded in the manifest as "Tether <version>".
    let version: String

    /// Where the skill is in an app bundle.
    static func bundledSkill(inResources resources: URL) -> URL {
        resources.appending(path: "AgentSkill/\(skillName)", directoryHint: .isDirectory)
    }

    /// The agents whose documentation names a skills folder in the home folder, the folders the
    /// `tether` command uses: Claude Code (`~/.claude/skills`) and Codex (`~/.agents/skills`, the
    /// user scope on Codex's skills page). Cursor, VS Code and Antigravity document no folder for
    /// personal skills.
    func skillsFolder(for client: AgentSetup.Client) -> URL? {
        switch client {
        case .claudeCode:
            return home.appending(path: ".claude/skills", directoryHint: .isDirectory)
        case .codex:
            return home.appending(path: ".agents/skills", directoryHint: .isDirectory)
        case .cursor, .vsCode, .antigravity, .manual:
            return nil
        }
    }

    func destination(for client: AgentSetup.Client) -> URL? {
        skillsFolder(for: client)?.appending(path: Tether.identity.commandName, directoryHint: .isDirectory)
    }

    func state(for client: AgentSetup.Client, fileManager: FileManager = .default) -> State {
        guard let destination = destination(for: client) else { return .unsupported }
        switch Self.inspect(destination, fileManager: fileManager) {
        case .absent:
            return .notInstalled
        case .foreign:
            return .foreign
        case .ours(let listed):
            // Nothing of Tether's is in the folder yet, as in `tether skill path`.
            let entries = (try? fileManager.contentsOfDirectory(atPath: destination.path(percentEncoded: false))) ?? []
            if listed.isEmpty && entries.allSatisfy({ $0 == Self.manifestName }) { return .notInstalled }
            let files = bundledFiles(fileManager: fileManager)
            guard !files.isEmpty else { return .outdated }
            let current = files.allSatisfy { file in
                (try? Data(contentsOf: destination.appending(path: file.name))) == file.data
            }
            return current ? .upToDate : .outdated
        }
    }

    /// Installs or updates the skill for `client`. Throws `.foreign` for anything Tether did not
    /// write, and changes nothing then.
    func install(for client: AgentSetup.Client, fileManager: FileManager = .default) throws {
        guard let destination = destination(for: client) else { throw InstallError.unsupported }
        let files = bundledFiles(fileManager: fileManager)
        guard files.contains(where: { $0.name == "SKILL.md" }) else { throw InstallError.missingBundledSkill }
        if case .foreign = Self.inspect(destination, fileManager: fileManager) {
            throw InstallError.foreign(path: destination.path(percentEncoded: false))
        }
        try fileManager.createDirectory(at: destination, withIntermediateDirectories: true)
        // The manifest goes first: if a write below fails, the files that did land are still
        // known to be Tether's.
        try Self.writeAtomically(Data(manifestText(files: files.map(\.name)).utf8), named: Self.manifestName, in: destination)
        for file in files where (try? Data(contentsOf: destination.appending(path: file.name))) != file.data {
            try Self.writeAtomically(file.data, named: file.name, in: destination)
        }
    }

    /// The regular files at the top of the bundled folder, by name. A file the manifest of an
    /// older install listed and the bundle no longer has stays where it is.
    private func bundledFiles(fileManager: FileManager) -> [(name: String, data: Data)] {
        let names = (try? fileManager.contentsOfDirectory(atPath: bundledSkill.path(percentEncoded: false))) ?? []
        return names.sorted().compactMap { name in
            guard name != Self.manifestName, !name.hasPrefix(".") else { return nil }
            let url = bundledSkill.appending(path: name)
            guard (try? fileManager.destinationOfSymbolicLink(atPath: url.path(percentEncoded: false))) == nil,
                  (try? fileManager.attributesOfItem(atPath: url.path(percentEncoded: false)))?[.type] as? FileAttributeType == .typeRegular,
                  let data = try? Data(contentsOf: url)
            else { return nil }
            guard Tether.identity.isNightly, let text = String(data: data, encoding: .utf8) else { return (name, data) }
            let command = Tether.identity.commandName
            let nightly = text.replacingOccurrences(of: "name: tether\n", with: "name: \(command)\n")
                .replacingOccurrences(of: "mcp__tether__", with: "mcp__\(command)__")
                .replacingOccurrences(of: "tether ", with: "\(command) ")
                .replacingOccurrences(of: "`tether`", with: "`\(command)`")
            return (name, Data(nightly.utf8))
        }
    }

    /// The manifest as `tether skill install` writes it: pretty JSON with a trailing newline.
    func manifestText(files: [String]) -> String {
        func quoted(_ text: String) -> String {
            let encoder = JSONEncoder()
            encoder.outputFormatting = .withoutEscapingSlashes
            return (try? encoder.encode(text)).map { String(decoding: $0, as: UTF8.self) } ?? "\"\""
        }
        let list = files.isEmpty ? "[]" : "[\n" + files.map { "    \(quoted($0))" }.joined(separator: ",\n") + "\n  ]"
        return "{\n  \"installed_by\": \(quoted("Tether \(version)")),\n  \"files\": \(list)\n}\n"
    }

    /// What is at `folder`: a symbolic link or a non-folder is foreign; so is a folder with an
    /// entry that is neither the manifest nor a name the manifest lists.
    private static func inspect(_ folder: URL, fileManager: FileManager) -> Found {
        // No trailing slash: a path that ends in one is followed through a link.
        var path = folder.path(percentEncoded: false)
        while path.count > 1 && path.hasSuffix("/") { path.removeLast() }
        // Asked first: the attributes below describe what a link points at.
        if (try? fileManager.destinationOfSymbolicLink(atPath: path)) != nil { return .foreign }
        let attributes: [FileAttributeKey: Any]
        do {
            attributes = try fileManager.attributesOfItem(atPath: path)
        } catch let error as NSError where error.domain == NSCocoaErrorDomain && error.code == NSFileReadNoSuchFileError {
            return .absent
        } catch {
            return .foreign
        }
        guard attributes[.type] as? FileAttributeType == .typeDirectory,
              let entries = try? fileManager.contentsOfDirectory(atPath: path)
        else { return .foreign }
        let manifest = readManifest(in: folder)
        let listed = manifest ?? []
        let ours = entries.allSatisfy { entry in
            manifest != nil && (entry == manifestName || listed.contains(entry))
        }
        return ours || entries.isEmpty ? .ours(listed: listed) : .foreign
    }

    /// The names a manifest lists, or nil when there is no usable manifest. A manifest is data on
    /// disk: only plain file names inside the folder count.
    static func readManifest(in folder: URL) -> [String]? {
        guard let data = try? Data(contentsOf: folder.appending(path: manifestName)),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let names = object["files"] as? [Any]
        else { return nil }
        var plain: [String] = []
        for case let name as String in names {
            guard !name.isEmpty, name != ".", name != "..", name != manifestName,
                  !name.contains("/"), !name.contains("\\")
            else { return nil }
            plain.append(name)
        }
        return plain.count == names.count ? plain : nil
    }

    /// Writes through a temporary file in the folder and a rename, so a reader sees the old file
    /// or the new one, never half of one.
    private static func writeAtomically(_ data: Data, named name: String, in folder: URL) throws {
        let temporary = folder.appending(path: ".\(name).\(ProcessInfo.processInfo.processIdentifier).tmp")
        let target = folder.appending(path: name)
        do {
            try data.write(to: temporary)
            guard rename(temporary.path(percentEncoded: false), target.path(percentEncoded: false)) == 0 else {
                throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
            }
        } catch {
            try? FileManager.default.removeItem(at: temporary)
            throw error
        }
    }
}

/// Reads the PATH a new Terminal window would have, from the person's login shell. An app opened
/// from the Finder gets only the system's short PATH, so its own environment says little.
enum LoginShellPath {
    static func read(shell: String, timeout: Duration = .seconds(5)) async -> String? {
        let run = Run(shell: shell)
        return await withCheckedContinuation { continuation in
            run.start { continuation.resume(returning: $0) }
            Task.detached {
                try? await Task.sleep(for: timeout)
                run.stop()
            }
        }
    }

    /// One run of the shell; answers once, with the PATH or nil.
    private final class Run: @unchecked Sendable {
        private let lock = NSLock()
        private let process = Process()
        private let output = Pipe()
        private var answer: ((String?) -> Void)?

        init(shell: String) {
            process.executableURL = URL(filePath: shell)
            // Interactive and login, so both kinds of startup file run; `env` prints the PATH
            // joined with colons in every shell.
            process.arguments = ["-i", "-l", "-c", "/usr/bin/env"]
            process.standardOutput = output
            process.standardError = FileHandle.nullDevice
            process.standardInput = FileHandle.nullDevice
        }

        func start(_ answer: @escaping (String?) -> Void) {
            lock.withLock { self.answer = answer }
            process.terminationHandler = { [self] _ in
                let data = output.fileHandleForReading.readDataToEndOfFile()
                finish(parsePath(fromEnv: String(decoding: data, as: UTF8.self)))
            }
            do { try process.run() } catch { finish(nil) }
        }

        func stop() {
            if process.isRunning { process.terminate() }
            finish(nil)
        }

        private func finish(_ path: String?) {
            let answer = lock.withLock { () -> ((String?) -> Void)? in
                defer { self.answer = nil }
                return self.answer
            }
            answer?(path)
        }
    }

    static func parsePath(fromEnv text: String) -> String? {
        text.split(separator: "\n").last { $0.hasPrefix("PATH=") }.map { String($0.dropFirst(5)) }
    }
}

/// The Command-Line Tool and Agent Skill sections of Settings ▸ Agents.
@MainActor
@Observable
final class CommandLineToolModel {
    let tool: CommandLineToolInstaller
    let skill: AgentSkillInstaller
    let shell: ShellPathSetup
    private(set) var linkState: CommandLineToolInstaller.LinkState = .missing
    /// The PATH of a new Terminal window; nil until read.
    private(set) var loginPath: String?
    private(set) var skillStates: [AgentSetup.Client: AgentSkillInstaller.State] = [:]
    var errorMessage: String?

    @ObservationIgnored private let readPath: @Sendable () async -> String?
    @ObservationIgnored private let copy: @MainActor (String) -> Void

    init(
        tool: CommandLineToolInstaller,
        skill: AgentSkillInstaller,
        shell: ShellPathSetup,
        readPath: @escaping @Sendable () async -> String?,
        copy: @escaping @MainActor (String) -> Void
    ) {
        self.tool = tool
        self.skill = skill
        self.shell = shell
        self.readPath = readPath
        self.copy = copy
    }

    /// The app's own tool and skill, the person's home and shell.
    static func live(copy: @escaping @MainActor (String) -> Void) -> CommandLineToolModel {
        let environment = ProcessInfo.processInfo.environment
        let home = URL.homeDirectory
        let shellPath = environment["SHELL"] ?? "/bin/zsh"
        let fallback = environment["PATH"]
        return CommandLineToolModel(
            tool: CommandLineToolInstaller(home: home, bundledTool: CommandLineToolInstaller.bundledTool(inAppBundle: Bundle.main.bundleURL)),
            skill: AgentSkillInstaller(
                home: home,
                bundledSkill: AgentSkillInstaller.bundledSkill(inResources: Bundle.main.resourceURL ?? Bundle.main.bundleURL),
                version: Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "0"
            ),
            shell: ShellPathSetup(shellPath: shellPath),
            readPath: { await LoginShellPath.read(shell: shellPath) ?? fallback },
            copy: copy
        )
    }

    /// The clients the Agents pane lists, in its order.
    var skillClients: [AgentSetup.Client] { AgentClientsModel.connectableClients }

    var bundleHasTool: Bool { FileManager.default.isExecutableFile(atPath: tool.bundledTool.path(percentEncoded: false)) }

    /// Whether a new Terminal window finds `~/.local/bin`; nil until the PATH is read.
    var binFolderIsOnPath: Bool? { loginPath.map(tool.binFolderIsOnPath) }

    /// The `tether` a new Terminal window runs; nil when none or not read yet.
    var toolOnPath: URL? { loginPath.flatMap { tool.toolOnPath($0) } }

    /// One line for the status row.
    var statusText: String {
        switch linkState {
        case .linkedHere:
            if let found = toolOnPath, !CommandLineToolInstaller.samePath(found, tool.linkURL) {
                return "Installed, but \(CommandLineToolInstaller.abbreviate(found.path(percentEncoded: false))) comes first on your PATH"
            }
            return "Installed at \(CommandLineToolInstaller.abbreviate(tool.linkURL.path(percentEncoded: false)))"
        case .otherTether:
            return "Points at another copy of Tether"
        case .otherFile(let path):
            return "\(CommandLineToolInstaller.abbreviate(path)) is not Tether’s"
        case .missing:
            if let found = toolOnPath { return "On your PATH at \(CommandLineToolInstaller.abbreviate(found.path(percentEncoded: false)))" }
            return "Not installed"
        }
    }

    var installTitle: String {
        switch linkState {
        case .linkedHere: "Reinstall…"
        case .otherTether: "Update…"
        case .missing, .otherFile: "Install…"
        }
    }

    /// Shows the PATH line when the tool is linked (or about to be) and the folder is missing.
    var needsPathLine: Bool { binFolderIsOnPath == false }

    func refresh() async {
        linkState = tool.linkState()
        skillStates = Dictionary(uniqueKeysWithValues: skillClients.map { ($0, skill.state(for: $0)) })
        loginPath = await readPath()
    }

    func installTool() {
        do {
            try tool.install()
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
        linkState = tool.linkState()
    }

    func installSkill(for client: AgentSetup.Client) {
        do {
            try skill.install(for: client)
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
        skillStates[client] = skill.state(for: client)
    }

    func copyPathLine() {
        copy(shell.line)
    }

    func skillState(for client: AgentSetup.Client) -> AgentSkillInstaller.State {
        skillStates[client] ?? skill.state(for: client)
    }
}
