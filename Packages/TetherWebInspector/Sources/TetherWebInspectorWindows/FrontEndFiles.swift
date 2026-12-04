import Foundation

/// Where the Web Inspector front end lives: the files macOS ships for Safari's Web Inspector. They
/// are read from the system at run time and never copied into Tether.
public struct FrontEndFiles: Sendable, Hashable {
    /// The folder with `Main.html`, `Main.js`, `Protocol/` and the `*.lproj` folders.
    public var folder: URL

    public init(folder: URL) {
        self.folder = folder
    }

    /// The one place Tether names the system framework's location.
    static let systemFramework = "/System/Library/PrivateFrameworks/WebInspectorUI.framework"

    /// The system's front end, or nil when this Mac has none (then nothing can be inspected in
    /// Tether's own window; the person sees why).
    public static func system(fileManager: FileManager = .default) -> FrontEndFiles? {
        let candidates = [
            Bundle(path: systemFramework)?.resourceURL,
            URL(fileURLWithPath: systemFramework).appending(path: "Resources", directoryHint: .isDirectory),
            URL(fileURLWithPath: systemFramework).appending(path: "Versions/A/Resources", directoryHint: .isDirectory),
        ]
        for case let folder? in candidates {
            let files = FrontEndFiles(folder: folder)
            if files.isComplete(fileManager: fileManager) { return files }
        }
        return nil
    }

    /// Why the front end is missing, for the window that would have shown it.
    public static let missingMessage =
        "This Mac has no Web Inspector to show. It comes with Safari; update macOS, then try again."

    /// Whether the files the window needs are there.
    public func isComplete(fileManager: FileManager = .default) -> Bool {
        ["Main.html", "Main.js", "Protocol/InspectorBackendCommands.js"].allSatisfy {
            fileManager.fileExists(atPath: folder.appending(path: $0).path)
        }
    }

    /// The file a front-end path names, or nil when the path leaves the folder or names nothing.
    public func file(at path: String) -> URL? {
        let parts = path.split(separator: "/", omittingEmptySubsequences: true).map(String.init)
        guard !parts.isEmpty, !parts.contains(where: { $0 == ".." || $0 == "." || $0.hasPrefix("~") }),
            let decoded = Optional(parts.compactMap { $0.removingPercentEncoding }), decoded.count == parts.count,
            !decoded.contains(where: { $0 == ".." || $0.contains("/") })
        else { return nil }
        let url = decoded.reduce(folder) { $0.appending(path: $1, directoryHint: .notDirectory) }
        let root = folder.standardizedFileURL.resolvingSymlinksInPath().path
        let resolved = url.standardizedFileURL.resolvingSymlinksInPath().path
        guard resolved.hasPrefix(root + "/") else { return nil }
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: resolved, isDirectory: &isDirectory), !isDirectory.boolValue
        else { return nil }
        return URL(fileURLWithPath: resolved)
    }

    // MARK: Choices the host makes

    /// The protocol description to load for a target running `productVersion` (an iOS version such
    /// as "27.0"): the newest one in `Protocol/Legacy/iOS` that is not newer than the target, so the
    /// front end only sends commands the page knows. Nil: the front end's own (current) one.
    public func backendCommandsPath(forIOS productVersion: String?) -> String? {
        let base = folder.appending(path: "Protocol/Legacy/iOS", directoryHint: .isDirectory)
        let versions = (try? FileManager.default.contentsOfDirectory(atPath: base.path)) ?? []
        guard let name = Self.legacyVersion(for: productVersion, among: versions) else { return nil }
        return "Protocol/Legacy/iOS/\(name)/InspectorBackendCommands.js"
    }

    static func legacyVersion(for productVersion: String?, among names: [String]) -> String? {
        let available = names.compactMap { name in OSVersion(name).map { (name, $0) } }.sorted { $0.1 < $1.1 }
        guard let target = productVersion.flatMap(OSVersion.init) else { return available.last?.0 }
        return available.last(where: { $0.1 <= target })?.0 ?? available.first?.0
    }

    /// The front end's strings in the person's language, else English.
    public func localizedStringsPath(preferredLanguages: [String] = Locale.preferredLanguages) -> String? {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? []
        let folders = names.filter { $0.hasSuffix(".lproj") }.map { String($0.dropLast(6)) }
        guard let language = Self.language(for: preferredLanguages, among: folders) else { return nil }
        return "\(language).lproj/localizedStrings.js"
    }

    static func language(for preferred: [String], among folders: [String]) -> String? {
        let available = Set(folders)
        for language in preferred {
            let tag = language.replacingOccurrences(of: "-", with: "_")
            // zh_Hans_CN → zh_Hans_CN, zh_Hans, zh_CN, zh
            let parts = tag.split(separator: "_").map(String.init)
            var options = [tag]
            if parts.count >= 2 { options.append("\(parts[0])_\(parts[1])") }
            if parts.count >= 3 { options.append("\(parts[0])_\(parts[2])") }
            options.append(parts.first ?? tag)
            if let found = options.first(where: available.contains) { return found }
        }
        return available.contains("en") ? "en" : nil
    }
}

/// A dotted version such as 27.0 or 18.4.1, compared number by number.
struct OSVersion: Comparable, Hashable, Sendable {
    var parts: [Int]

    init?(_ text: String) {
        let parts = text.split(separator: ".").map { Int($0) }
        guard !parts.isEmpty, !parts.contains(nil) else { return nil }
        self.parts = parts.compactMap { $0 }
    }

    static func < (a: OSVersion, b: OSVersion) -> Bool {
        for i in 0..<max(a.parts.count, b.parts.count) {
            let x = i < a.parts.count ? a.parts[i] : 0
            let y = i < b.parts.count ? b.parts[i] : 0
            if x != y { return x < y }
        }
        return false
    }

    static func == (a: OSVersion, b: OSVersion) -> Bool { !(a < b) && !(b < a) }
    func hash(into hasher: inout Hasher) {
        var trimmed = parts
        while trimmed.last == 0 { trimmed.removeLast() }
        hasher.combine(trimmed)
    }
}
