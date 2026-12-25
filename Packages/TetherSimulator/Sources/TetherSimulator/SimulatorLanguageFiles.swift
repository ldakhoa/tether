import Foundation
import TetherCore

// The device language and region, and the files in an app's containers, on a simulator.
//
// What was seen on iOS 26.3 (iPhone 17 simulator, set up for en-VN, vi-VN):
//
// - The language lives in the simulator's global preferences: `AppleLanguages` is the list of
//   languages in order (`("en-VN", "vi-VN")`) and `AppleLocale` is the region's locale (`en_VN`).
//   `simctl spawn <udid> defaults write -g AppleLanguages -array fr-FR` and `… AppleLocale -string
//   fr_FR` change them for the whole device.
// - An app launched after the change shows the new language. An app that is already running keeps
//   the old one until it is launched again.
// - The home screen and Settings show the change only after SpringBoard restarts:
//   `simctl spawn <udid> launchctl kickstart -k system/com.apple.SpringBoard`. The simulator stays
//   booted, it takes a few seconds, and running apps are not closed by it.
// - Nothing else needs to restart.
//
// An app's containers are plain folders on this Mac. `simctl get_app_container <udid> <bundle id>
// data` prints the data container and `… groups` lists the app group containers as "<id> TAB
// <path>". `LocalAppContainer` does the listing, reading and writing, and refuses anything that
// would leave the folder.

enum SimulatorLocales {
    /// The entries of `defaults read -g AppleLanguages`, which prints a property list in the old
    /// style: `(` then one quoted or bare value per line, and `)`.
    static func languages(fromDefaults output: String) -> [String] {
        output.split(whereSeparator: \.isNewline).compactMap { line in
            let text = line.trimmingCharacters(in: CharacterSet(charactersIn: " \t(),;\""))
            return text.isEmpty ? nil : text
        }
    }

    /// What the device is set to, from its first language and its locale identifier. The language
    /// is the first entry's; the region is the locale's, or the language's own when the locale
    /// has none. Nil when neither says anything.
    static func locale(languages: [String], localeIdentifier: String?) -> DeviceLocale? {
        let fromLanguage = languages.first.flatMap(DeviceLocale.parseReported)
        let identifier = localeIdentifier.map { $0.split(separator: "@").first.map(String.init) ?? $0 }
        let fromLocale = identifier.flatMap(DeviceLocale.parseReported)
        guard let language = fromLanguage?.language ?? fromLocale?.language else { return nil }
        return DeviceLocale(language: language, region: fromLocale?.region ?? fromLanguage?.region)
    }

    /// The two `defaults write` commands, without the `simctl spawn <udid>` in front. Only the
    /// new language is kept in the list: Settings puts the chosen language first and keeps the
    /// others as fallbacks, but a fallback list that grows with every change is not wanted here.
    static func writeCommands(for locale: DeviceLocale) -> [[String]] {
        [
            ["defaults", "write", "-g", "AppleLanguages", "-array", locale.languageTag],
            ["defaults", "write", "-g", "AppleLocale", "-string", locale.identifier],
        ]
    }

    static let springBoardService = "system/com.apple.SpringBoard"

    /// The process id in the output of `launchctl print system/com.apple.SpringBoard`.
    static func processID(fromPrint output: String) -> Int? {
        for line in output.split(whereSeparator: \.isNewline) {
            let text = line.trimmingCharacters(in: .whitespaces)
            guard text.hasPrefix("pid = ") else { continue }
            return Int(text.dropFirst("pid = ".count).trimmingCharacters(in: .whitespaces))
        }
        return nil
    }
}

// MARK: - Language and region

extension SimulatorSession: LocaleSession {
    public func deviceLocale() async throws -> DeviceLocale {
        try requireLanguageAndFiles("reading the language and region")
        let udid = device.id.rawValue
        let languages = try await simctl.run(["spawn", udid, "defaults", "read", "-g", "AppleLanguages"], timeout: .seconds(30))
        let locale = try await simctl.run(["spawn", udid, "defaults", "read", "-g", "AppleLocale"], timeout: .seconds(30))
        let identifier = locale.succeeded ? locale.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines) : nil
        guard
            let result = SimulatorLocales.locale(
                languages: languages.succeeded ? SimulatorLocales.languages(fromDefaults: languages.standardOutput) : [],
                localeIdentifier: identifier)
        else {
            throw DeviceError.operationFailed("\(device.name) does not say which language it uses.")
        }
        return result
    }

    public func setDeviceLocale(_ locale: DeviceLocale) async throws -> LocaleChange {
        try requireLanguageAndFiles("changing the language and region")
        let udid = device.id.rawValue
        for command in SimulatorLocales.writeCommands(for: locale) {
            let output = try await simctl.run(["spawn", udid] + command, timeout: .seconds(30))
            guard output.succeeded else {
                throw DeviceError.operationFailed("Could not change the language of \(device.name): \(output.failureMessage)")
            }
        }
        do {
            try await restartSpringBoard()
        } catch DeviceError.operationFailed(let reason) {
            throw DeviceError.operationFailed("The language was saved. " + reason)
        }
        return LocaleChange(restarted: ["the home screen"], runningAppsFollow: false)
    }

    /// Restarts the home screen on this simulator so it picks up a language or app change.
    func restartSpringBoard() async throws {
        let udid = device.id.rawValue
        let service = SimulatorLocales.springBoardService
        func currentPID() async -> Int? {
            guard let output = try? await simctl.run(["spawn", udid, "launchctl", "print", service], timeout: .seconds(15)), output.succeeded else { return nil }
            return SimulatorLocales.processID(fromPrint: output.standardOutput)
        }
        let before = await currentPID()
        try Task.checkCancellation()
        try checkOpen()
        let output = try await simctl.run(["spawn", udid, "launchctl", "kickstart", "-k", service], timeout: .seconds(30))
        guard output.succeeded else {
            throw DeviceError.operationFailed("The home screen of \(device.name) did not restart: \(output.failureMessage)")
        }
        guard before != nil else {
            try await Task.sleep(for: .seconds(8))
            return
        }
        let deadline = ContinuousClock.now + .seconds(30)
        while ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(500))
            if let now = await currentPID(), now != before {
                // It is running; give it a moment to draw before the next thing uses it.
                try await Task.sleep(for: .seconds(2))
                return
            }
        }
    }

    func requireLanguageAndFiles(_ operation: String) throws {
        try checkOpen()
        guard SimulatorAppActions.kinds(for: device.platform) != [] else { throw DeviceError.unsupported(operation) }
    }
}

// MARK: - App files

extension SimulatorSession: AppFilesSession {
    public func listAppFiles(of bundleID: String, group: String?, path: String) async throws -> [AppFileEntry] {
        let container = try await appContainer(of: bundleID, group: group, operation: "listing an app's files")
        return try Self.filesProblem { try container.list(path: path) }
    }

    public func appFileInfo(of bundleID: String, group: String?, path: String) async throws -> AppFileEntry? {
        let container = try await appContainer(of: bundleID, group: group, operation: "looking at an app's files")
        return try Self.filesProblem { try container.info(path: path) }
    }

    public func pullAppFile(of bundleID: String, group: String?, path: String, to destination: URL, limit: UInt64?) async throws -> UInt64 {
        let container = try await appContainer(of: bundleID, group: group, operation: "reading an app's files")
        return try await Task.detached { try Self.filesProblem { try container.pull(path: path, to: destination, limit: limit) } }.value
    }

    public func pushAppFile(of bundleID: String, group: String?, path: String, from source: URL) async throws {
        let container = try await appContainer(of: bundleID, group: group, operation: "writing an app's files")
        try await Task.detached { try Self.filesProblem { try container.push(path: path, from: source) } }.value
    }

    /// The folder of `bundleID`'s data container, or of the app group `group` names.
    private func appContainer(of bundleID: String, group: String?, operation: String) async throws -> LocalAppContainer {
        try requireLanguageAndFiles(operation)
        guard let bundleID = SimulatorAppActions.trimmed(bundleID) else {
            throw DeviceError.operationFailed("Say which app, by its bundle identifier.")
        }
        let udid = device.id.rawValue
        let data = try await simctl.run(["get_app_container", udid, bundleID, "data"], timeout: .seconds(30))
        let dataPath = data.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard data.succeeded, dataPath.hasPrefix("/") else {
            throw DeviceError.operationFailed("\(bundleID) is not installed on \(device.name), so it has no files to show. Install it first.")
        }
        try refuseLinks(dataPath)
        guard let group = SimulatorAppActions.trimmed(group) else { return LocalAppContainer(root: URL(filePath: dataPath)) }
        let listing = try await simctl.run(["get_app_container", udid, bundleID, "groups"], timeout: .seconds(30))
        let groups = listing.succeeded ? SimulatorUserDefaults.groups(inListing: listing.standardOutput) : []
        guard let found = groups.first(where: { $0.id == group }) else {
            let known = groups.map(\.id).sorted()
            throw DeviceError.operationFailed(
                "\(bundleID) has no app group \(group) on \(device.name)."
                    + (known.isEmpty ? " It belongs to no app group." : " Its app groups: \(known.joined(separator: ", ")).")
            )
        }
        try refuseLinks(found.path)
        return LocalAppContainer(root: URL(filePath: found.path))
    }

    /// A problem with a path or a file as the sentence it is, for the tool to show.
    private static func filesProblem<T>(_ body: () throws -> T) throws -> T {
        do {
            return try body()
        } catch let problem as AppFilesProblem {
            throw DeviceError.operationFailed(problem.message)
        }
    }
}
