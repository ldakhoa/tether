import Foundation
import TetherCore

// The device language and region, and the files in an app's storage, on an Android emulator.
//
// What was seen on an Android 10 (API 29) google_apis arm64 emulator, as the adb shell user:
//
// Language and region
// - `am get-config` prints the configuration in effect, and its first line carries the language
//   and region as resource qualifiers: `config: mcc310-mnc260-en-rUS-ldltr-sw360dp-…`.
// - Nothing lets the shell user change them. `cmd locale` does not exist (there is no such
//   service), `setprop persist.sys.locale` is refused, and `settings put system system_locales`
//   saves a value that the system never applies: `am get-config` still showed en-rUS afterwards.
//   Only root (`su`, present on this userdebug image only) can, and Tether does not use root.
//   So the language can be read, and changing it fails with one sentence.
//
// App files
// - `run-as <package> <command>` runs a command as the app, in its data directory, for apps built
//   as debuggable. For the rest it fails with "run-as: package not debuggable: <package>".
// - toybox 0.8.0 has `find`, `stat -c`, `readlink -f`, `head -c`, `mv` and `mkdir`. `stat -c
//   '%F|%s|%Y|%n'` gives the kind ("regular file", "regular empty file", "directory", "symbolic
//   link"), the size, the modification time in seconds and the name.
// - `shell,v2` gives the standard output as bytes with the exit status, so a file is read with
//   `cat`. Writing uses `exec:` with the bytes as standard input and `head -c <size>` as the
//   reader, which stops after exactly that many bytes and so needs no end-of-input.
// - A path is checked by walking it a component at a time in the shell script: a link anywhere in
//   it is refused (exit 3), and the resolved folder has to be inside the app's directory.

enum AndroidLocales {
    /// The most bytes of a file one call copies from or to an app. The bytes are held in memory.
    static let maximumCopyBytes: UInt64 = 64 * 1024 * 1024

    /// The language and region in the first line of `am get-config` (`config: mcc310-mnc260-en-rUS-…`).
    /// A language with a script and region is written `b+sr+Latn+RS`. Nil when the line has none.
    static func locale(fromConfig output: String) -> DeviceLocale? {
        guard let line = output.split(whereSeparator: \.isNewline).first(where: { $0.hasPrefix("config:") }) else { return nil }
        let tokens = line.dropFirst("config:".count).trimmingCharacters(in: .whitespaces).split(separator: "-").map(String.init)
        if let tagged = tokens.first(where: { $0.hasPrefix("b+") }) {
            let parts = tagged.dropFirst(2).split(separator: "+").map(String.init)
            return DeviceLocale.parseReported(parts.joined(separator: "-"))
        }
        for (index, token) in tokens.enumerated() where isLanguageCode(token) {
            var region: String?
            if index + 1 < tokens.count, let found = regionQualifier(tokens[index + 1]) { region = found }
            return DeviceLocale(language: token, region: region)
        }
        return nil
    }

    /// The language and region from `persist.sys.locale` or, when that is empty, `ro.product.locale`.
    static func locale(fromProperties output: String) -> DeviceLocale? {
        for line in output.split(whereSeparator: \.isNewline) {
            if let locale = DeviceLocale.parseReported(String(line)) { return locale }
        }
        return nil
    }

    /// Two or three lower-case letters, and not one of the other qualifiers that look like that.
    private static func isLanguageCode(_ token: String) -> Bool {
        (2...3).contains(token.count) && token.allSatisfy { $0.isASCII && $0.isLowercase && $0.isLetter }
            && !["tv", "car", "any", "ldr"].contains(token)
    }

    /// `rUS` is the region US.
    private static func regionQualifier(_ token: String) -> String? {
        guard token.count == 3, token.hasPrefix("r") else { return nil }
        let region = String(token.dropFirst())
        return region.allSatisfy({ $0.isASCII && $0.isUppercase && $0.isLetter }) ? region : nil
    }
}

// MARK: - Language and region

extension AndroidSession: LocaleSession {
    public func deviceLocale() async throws -> DeviceLocale {
        let config = try await adb.shell("am get-config", timeout: .seconds(15)).output
        if let locale = AndroidLocales.locale(fromConfig: config) { return locale }
        let properties = try await adb.shell("getprop persist.sys.locale; getprop ro.product.locale", timeout: .seconds(15)).output
        guard let locale = AndroidLocales.locale(fromProperties: properties) else {
            throw DeviceError.operationFailed("\(device.name) does not say which language it uses.")
        }
        return locale
    }

    public func setDeviceLocale(_ locale: DeviceLocale) async throws -> LocaleChange {
        throw DeviceError.operationFailed(
            "Android does not let adb change the system language without root, so the language of \(device.name) cannot be changed from here; Settings › System › Languages changes it by hand."
        )
    }
}

// MARK: - App files

enum AndroidAppFiles {
    /// The script heads. Every script is run as `run-as <package> sh -c <script> sh <path components…>`.
    /// A walk refuses a link in the path (exit 3) and a folder outside the app (exit 3).
    private static let preamble = """
        root=$(readlink -f .) || exit 2
        cur=.
        """

    private static let inside = """
        dir=$(readlink -f "$cur") || exit 2
        case "$dir" in "$root"|"$root"/*) ;; *) exit 3;; esac
        """

    /// Lists the folder named by every argument (none: the app's data directory).
    static let listScript = preamble + """

        for part in "$@"; do
          cur="$cur/$part"
          if [ -L "$cur" ]; then exit 3; fi
          [ -e "$cur" ] || exit 5
          [ -d "$cur" ] || exit 4
        done
        """ + "\n" + inside + """

        cd "$cur" || exit 2
        find . -mindepth 1 -maxdepth 1 -exec stat -c '%F|%s|%Y|%n' {} +
        """

    /// The folders above a file are the arguments but the last, which is the file's name. Walks
    /// them without creating anything, then shows `<kind>|<size>|<time>` of the file, or exits 5
    /// when there is nothing there.
    private static let existingWalk = preamble + """

        while [ $# -gt 1 ]; do
          cur="$cur/$1"
          if [ -L "$cur" ]; then exit 3; fi
          [ -e "$cur" ] || exit 5
          [ -d "$cur" ] || exit 4
          shift
        done
        """ + "\n" + inside + """

        target="$cur/$1"
        """

    static let infoScript =
        existingWalk + """

        [ -e "$target" ] || [ -L "$target" ] || exit 5
        stat -c '%F|%s|%Y' "$target"
        """

    /// `cat`s the file, or its first `limit` bytes; refuses a link (3) and anything that is not a
    /// regular file (6).
    static func pullScript(limit: UInt64?) -> String {
        existingWalk + """

        if [ -L "$target" ]; then exit 3; fi
        [ -e "$target" ] || exit 5
        [ -f "$target" ] || exit 6
        """ + "\n" + (limit.map { "head -c \($0) \"$target\"" } ?? "cat \"$target\"")
    }

    /// Makes the folders above the file, one at a time and refusing a link, and prints the
    /// file's relative path. Refuses a link at the end (3) and a folder (9).
    static let pushPrepareScript = preamble + """

        while [ $# -gt 1 ]; do
          cur="$cur/$1"
          if [ -L "$cur" ]; then exit 3; fi
          if [ -e "$cur" ]; then [ -d "$cur" ] || exit 4; else mkdir "$cur" || exit 8; fi
          shift
        done
        """ + "\n" + inside + """

        target="$cur/$1"
        if [ -L "$target" ]; then exit 3; fi
        if [ -d "$target" ]; then exit 9; fi
        echo "$target"
        """

    /// The command that writes `size` bytes from standard input to `staging` and moves it over
    /// `target`. Standard input is read for exactly `size` bytes.
    static func pushCommand(package: String, size: Int, staging: String, target: String) -> String {
        let script = "head -c \(size) > \"$1\" && mv -f \"$1\" \"$2\""
        return "\(runAs(package)) sh -c \(AndroidParsing.shellQuoted(script)) sh \(AndroidParsing.shellQuoted(staging)) \(AndroidParsing.shellQuoted(target))"
    }

    static func runAs(_ package: String) -> String { "run-as \(AndroidParsing.shellQuoted(package))" }

    /// `run-as <package> sh -c <script> sh <components…>`.
    static func command(package: String, script: String, components: [String]) -> String {
        ([runAs(package), "sh", "-c", AndroidParsing.shellQuoted(script), "sh"] + components.map(AndroidParsing.shellQuoted)).joined(separator: " ")
    }

    /// The folders above a path and its last component: `Documents/a/b.txt` is `["Documents", "a"]` and `b.txt`.
    static func split(_ path: String) -> (folders: [String], name: String) {
        var parts = path.split(separator: "/").map(String.init)
        let name = parts.popLast() ?? ""
        return (parts, name)
    }

    /// A line of `stat -c '%F|%s|%Y|%n'` (or `%F|%s|%Y` with `name` given) as an entry.
    static func entry(fromStat line: String, name: String? = nil) -> AppFileEntry? {
        let parts = line.split(separator: "|", maxSplits: name == nil ? 3 : 2, omittingEmptySubsequences: false).map(String.init)
        guard parts.count >= (name == nil ? 4 : 3), let size = UInt64(parts[1]) else { return nil }
        var entryName = name ?? parts[3]
        if name == nil, entryName.hasPrefix("./") { entryName.removeFirst(2) }
        guard !entryName.isEmpty else { return nil }
        let kind: AppFileKind
        switch parts[0] {
        case let text where text.hasPrefix("regular"): kind = .file
        case "directory": kind = .folder
        case "symbolic link": kind = .link
        default: kind = .other
        }
        return AppFileEntry(
            name: entryName, kind: kind, size: kind == .file ? size : 0, modified: Int64(parts[2].trimmingCharacters(in: .whitespaces)))
    }

    /// The entries `listScript` printed.
    static func entries(fromListing output: String) -> [AppFileEntry] {
        output.split(whereSeparator: \.isNewline).compactMap { entry(fromStat: String($0)) }
    }

    /// The sentence for what a script or `run-as` said went wrong. `path` is what the caller named.
    static func problem(exitStatus: Int32, message: String, package: String, device: String, path: String) -> DeviceError {
        if message.contains("not debuggable") {
            return .operationFailed(
                "\(package) is not debuggable, so its files cannot be reached on \(device): Android lets the adb shell into an app's storage only for apps built as debuggable."
            )
        }
        if message.contains("unknown package") {
            return .operationFailed("\(package) is not installed on \(device), so it has no files to show. Install it first.")
        }
        if message.contains("run-as:") {
            return .operationFailed("\(package)'s files cannot be reached on \(device): \(message.trimmingCharacters(in: .whitespacesAndNewlines)).")
        }
        let shown = path.isEmpty ? "the app's data directory" : "\"\(path)\""
        switch exitStatus {
        case 3: return .operationFailed("\(shown) leads out of the app's storage through a link, so it was not used.")
        case 4: return .operationFailed("\(shown) is not a folder, or a folder above it is a file.")
        case 5: return .operationFailed("There is nothing at \(shown) in the app's storage.")
        case 6: return .operationFailed("\(shown) is not a regular file.")
        case 8: return .operationFailed("Could not create the folders for \(shown) in the app's storage.")
        case 9: return .operationFailed("\(shown) is a folder, not a file.")
        default:
            let detail = message.trimmingCharacters(in: .whitespacesAndNewlines)
            return .operationFailed("Could not reach \(shown) in the app's storage on \(device)\(detail.isEmpty ? "" : ": \(detail)").")
        }
    }
}

extension AndroidSession: AppFilesSession {
    public func listAppFiles(of bundleID: String, group: String?, path: String) async throws -> [AppFileEntry] {
        let package = try appFilesPackage(bundleID, group: group)
        let folders = try components(path)
        let result = try await adb.shell(AndroidAppFiles.command(package: package, script: AndroidAppFiles.listScript, components: folders), timeout: .seconds(30))
        guard result.succeeded else { throw problem(result, package, path) }
        return AndroidAppFiles.entries(fromListing: result.output)
    }

    public func appFileInfo(of bundleID: String, group: String?, path: String) async throws -> AppFileEntry? {
        let package = try appFilesPackage(bundleID, group: group)
        let parts = try components(path)
        guard !parts.isEmpty else { return AppFileEntry(name: "", kind: .folder) }
        let result = try await adb.shell(AndroidAppFiles.command(package: package, script: AndroidAppFiles.infoScript, components: parts), timeout: .seconds(30))
        if result.exitStatus == 5 { return nil }
        guard result.succeeded else { throw problem(result, package, path) }
        let name = parts.last ?? ""
        guard let entry = AndroidAppFiles.entry(fromStat: result.output.trimmingCharacters(in: .whitespacesAndNewlines), name: name) else {
            throw DeviceError.operationFailed("\(device.name) answered about \"\(path)\" in a form Tether does not understand.")
        }
        return entry
    }

    public func pullAppFile(of bundleID: String, group: String?, path: String, to destination: URL, limit: UInt64?) async throws -> UInt64 {
        let package = try appFilesPackage(bundleID, group: group)
        let parts = try components(path)
        guard !parts.isEmpty else { throw DeviceError.operationFailed("Name a file inside the app, such as \"files/notes.txt\".") }
        guard let info = try await appFileInfo(of: bundleID, group: nil, path: path) else {
            throw DeviceError.operationFailed("There is no file \"\(path)\" in the app's storage.")
        }
        guard info.kind == .file else {
            throw DeviceError.operationFailed(
                info.kind == .folder ? "\"\(path)\" is a folder, not a file." : "\"\(path)\" is a \(info.kind == .link ? "link; Tether does not read through links" : "special file, not a regular file").")
        }
        let wanted = min(info.size, limit ?? info.size)
        guard wanted <= AndroidLocales.maximumCopyBytes else {
            throw DeviceError.operationFailed(
                "\"\(path)\" is \(info.size) bytes, more than the \(AndroidLocales.maximumCopyBytes / (1024 * 1024)) MB Tether copies from an Android app in one go.")
        }
        let result = try await adb.shell(
            AndroidAppFiles.command(package: package, script: AndroidAppFiles.pullScript(limit: limit), components: parts), timeout: .seconds(120))
        guard result.succeeded else { throw problem(result, package, path) }
        guard UInt64(result.standardOutput.count) == wanted else {
            throw DeviceError.operationFailed("Copied \(result.standardOutput.count) of \(wanted) bytes of \"\(path)\"; it may have changed while it was copied.")
        }
        do {
            try FileManager.default.createDirectory(at: destination.deletingLastPathComponent(), withIntermediateDirectories: true)
            try result.standardOutput.write(to: destination, options: .atomic)
        } catch {
            throw DeviceError.operationFailed("Could not save \"\(path)\" on this Mac: \(error.localizedDescription)")
        }
        return UInt64(result.standardOutput.count)
    }

    public func pushAppFile(of bundleID: String, group: String?, path: String, from source: URL) async throws {
        let package = try appFilesPackage(bundleID, group: group)
        let parts = try components(path)
        guard !parts.isEmpty else { throw DeviceError.operationFailed("Name a file inside the app, such as \"files/notes.txt\".") }
        let data: Data
        do {
            let size = (try FileManager.default.attributesOfItem(atPath: source.path)[.size] as? NSNumber)?.uint64Value ?? 0
            guard size <= AndroidLocales.maximumCopyBytes else {
                throw DeviceError.operationFailed(
                    "\(source.lastPathComponent) is \(size) bytes, more than the \(AndroidLocales.maximumCopyBytes / (1024 * 1024)) MB Tether copies into an Android app in one go.")
            }
            data = try Data(contentsOf: source)
        } catch let error as DeviceError {
            throw error
        } catch {
            throw DeviceError.operationFailed("Could not read \(source.lastPathComponent) on this Mac: \(error.localizedDescription)")
        }
        let prepared = try await adb.shell(
            AndroidAppFiles.command(package: package, script: AndroidAppFiles.pushPrepareScript, components: parts), timeout: .seconds(30))
        guard prepared.succeeded else { throw problem(prepared, package, path) }
        let target = prepared.output.trimmingCharacters(in: .whitespacesAndNewlines)
        guard target.hasPrefix("./") else {
            throw DeviceError.operationFailed("\(device.name) answered about \"\(path)\" in a form Tether does not understand.")
        }
        let staging = "\((target as NSString).deletingLastPathComponent)/.\((target as NSString).lastPathComponent).tether-part"
        _ = try await adb.exec(
            AndroidAppFiles.pushCommand(package: package, size: data.count, staging: staging, target: target), input: data, timeout: .seconds(180))
        // `exec:` does not say how the command ended, so look at what is there.
        let check = try await adb.shell(
            "\(AndroidAppFiles.runAs(package)) stat -c '%s' \(AndroidParsing.shellQuoted(target)); \(AndroidAppFiles.runAs(package)) rm -f \(AndroidParsing.shellQuoted(staging))",
            timeout: .seconds(30))
        let written = check.output.split(whereSeparator: \.isNewline).first.flatMap { UInt64($0.trimmingCharacters(in: .whitespaces)) }
        guard written == UInt64(data.count) else {
            throw DeviceError.operationFailed(
                "Could not write \"\(path)\": \(written.map { "\($0) of \(data.count) bytes arrived" } ?? "the file is not there afterwards"). The storage may be full.")
        }
    }

    // MARK: Helpers

    private func appFilesPackage(_ bundleID: String, group: String?) throws -> String {
        let package = bundleID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !package.isEmpty else {
            throw DeviceError.operationFailed("Say which app, by its application id.")
        }
        guard group?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true else {
            throw DeviceError.operationFailed("Android apps have no app group containers on \(device.name); leave group out.")
        }
        return package
    }

    /// The names in a path the core already checked: no `..`, nothing absolute, no empty parts.
    private func components(_ path: String) throws -> [String] {
        let parts = path.split(separator: "/", omittingEmptySubsequences: true).map(String.init)
        guard !parts.contains(".."), !parts.contains("."), !path.hasPrefix("/"), !path.contains("\0") else {
            throw DeviceError.operationFailed("\"\(path)\" is not inside the app: give a path relative to the app's data directory.")
        }
        return parts
    }

    private func problem(_ result: ShellResult, _ package: String, _ path: String) -> DeviceError {
        AndroidAppFiles.problem(
            exitStatus: result.exitStatus, message: result.errorText.isEmpty ? result.output : result.errorText, package: package,
            device: device.name, path: path)
    }
}
