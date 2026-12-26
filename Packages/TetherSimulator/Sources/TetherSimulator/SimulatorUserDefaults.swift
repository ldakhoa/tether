import Foundation
import TetherCore

// Reading and changing an installed app's UserDefaults on a simulator.
//
// What was seen on iOS 26.3 (iPhone 17 simulator):
//
// - The simulator's `defaults` tool, run with `simctl spawn`, does not see an app's preferences
//   by bundle identifier: `defaults export com.example.app -` prints an empty dictionary for an
//   app that has saved values. It is looking at the simulator's own user, not the app's sandbox.
// - Naming the preferences file instead works: `defaults export "<data container>/Library/Preferences/<bundle id>" -`
//   prints what the app saved, and `defaults write` and `defaults delete` with the same path change
//   it. The data container comes from `simctl get_app_container <udid> <bundle id> data`.
// - An app group's preferences are the file `<group container>/Library/Preferences/<group id>`.
//   `simctl get_app_container <udid> <bundle id> groups` lists the groups an app belongs to as
//   "<group id> <TAB> <path>", one per line. A simulator app is given its groups from the
//   `application-groups` entitlement embedded in its binary, so an app signed without one lists none.
// - `defaults import <path> <file>` merges the file's top-level keys into the preferences: it
//   replaces those keys and keeps the others. Writing one key through a one-key property list is how a
//   value of any type goes in, including dates, data, arrays and dictionaries, without the quoting of
//   `defaults write -array`.
// - A running app sees an outside change by itself, about a second later (the fixture app's
//   `UserDefaults.standard` and its app group suite both read the new value without a relaunch).
//   An app that reads a preference once, at launch, keeps the old value until it is launched again.
//
// The domain is always one of the names found for the app, never text from the caller, so a
// request cannot point `defaults` at another file.

enum SimulatorUserDefaults {
    /// A domain and the preferences file it is kept in, without the `.plist` the file has.
    struct Location: Hashable, Sendable {
        var domain: DefaultsDomain
        var path: String
    }

    /// The preferences of a domain kept in `container`, as the path `defaults` takes.
    static func preferencesPath(container: String, domain: String) -> String {
        URL(filePath: container).appending(path: "Library").appending(path: "Preferences").appending(path: domain).path
    }

    /// The app groups in the output of `simctl get_app_container <udid> <bundle id> groups`:
    /// lines of the group identifier, a tab and the path. Lines that are not in that form are
    /// skipped.
    static func groups(inListing output: String) -> [(id: String, path: String)] {
        output.split(whereSeparator: \.isNewline).compactMap { line in
            let parts = line.split(separator: "\t", maxSplits: 1, omittingEmptySubsequences: true)
            guard parts.count == 2 else { return nil }
            let id = parts[0].trimmingCharacters(in: .whitespaces)
            let path = parts[1].trimmingCharacters(in: .whitespaces)
            guard !id.isEmpty, path.hasPrefix("/") else { return nil }
            return (id, path)
        }
    }

    /// The domains of an app: its own first, then its groups in name order.
    static func locations(bundleID: String, dataContainer: String, groups: [(id: String, path: String)]) -> [Location] {
        let own = Location(
            domain: DefaultsDomain(name: bundleID, kind: .app),
            path: preferencesPath(container: dataContainer, domain: bundleID))
        let shared = groups.sorted { $0.id < $1.id }.map {
            Location(domain: DefaultsDomain(name: $0.id, kind: .appGroup), path: preferencesPath(container: $0.path, domain: $0.id))
        }
        return [own] + shared
    }

    /// The location of `domain` among `locations`; the app's own for nil. Throws when there is none.
    static func location(of domain: String?, in locations: [Location]) throws -> Location {
        guard let domain = domain?.trimmingCharacters(in: .whitespacesAndNewlines), !domain.isEmpty else { return locations[0] }
        guard let found = locations.first(where: { $0.domain.name == domain }) else {
            throw UserDefaultsProblem.unknownDomain(name: domain, known: locations.map(\.domain.name))
        }
        return found
    }

    /// What `defaults export <path> -` printed, as entries. An empty or missing document is no entries.
    static func entries(fromExport text: String) throws -> [DefaultsEntry] {
        guard let data = text.data(using: .utf8), !data.isEmpty else { return [] }
        let plist: Any
        do {
            plist = try PropertyListSerialization.propertyList(from: data, format: nil)
        } catch {
            throw DeviceError.operationFailed("The preferences are not a property list: \(error.localizedDescription)")
        }
        guard let dictionary = plist as? [String: Any] else {
            throw DeviceError.operationFailed("The preferences are not a dictionary.")
        }
        return dictionary.compactMap { key, value in DefaultsValue(plist: value).map { DefaultsEntry(key: key, value: $0) } }
    }

    /// A property list holding just `key`, for `defaults import`.
    static func importDocument(key: String, value: DefaultsValue) throws -> Data {
        guard !key.isEmpty else { throw UserDefaultsProblem.emptyKey }
        return try PropertyListSerialization.data(fromPropertyList: [key: value.plistObject], format: .xml, options: 0)
    }

    /// `defaults` says a domain "does not exist" for preferences nothing has saved yet, which is
    /// the same as having no keys.
    static func isMissingDomain(_ output: ProcessOutput) -> Bool {
        let message = output.failureMessage
        return message.contains("does not exist") || message.localizedCaseInsensitiveContains("not found")
    }
}

// MARK: - The session

extension SimulatorSession {
    public func userDefaults(of bundleID: String, in domain: String?) async throws -> [DefaultsDomainContents] {
        try requireUserDefaults()
        let locations = try await userDefaultsLocations(of: bundleID)
        let chosen = domain == nil ? locations : [try SimulatorUserDefaults.location(of: domain, in: locations)]
        var result: [DefaultsDomainContents] = []
        for location in chosen {
            result.append(DefaultsDomainContents(domain: location.domain, entries: try await exportedEntries(at: location)))
        }
        return result
    }

    public func setUserDefault(_ value: DefaultsValue, forKey key: String, in domain: String?, of bundleID: String) async throws {
        try requireUserDefaults()
        let document = try SimulatorUserDefaults.importDocument(key: key, value: value)
        let location = try SimulatorUserDefaults.location(of: domain, in: try await userDefaultsLocations(of: bundleID))
        let file = (stagingDirectory ?? FileManager.default.temporaryDirectory).appending(path: "tether-defaults-\(UUID().uuidString).plist")
        do {
            try document.write(to: file, options: .atomic)
        } catch {
            throw DeviceError.operationFailed("Could not save the value to write it: \(error.localizedDescription)")
        }
        defer { try? FileManager.default.removeItem(at: file) }
        let output = try await simctl.run(["spawn", device.id.rawValue, "defaults", "import", location.path, file.path], timeout: .seconds(30))
        guard output.succeeded else {
            throw DeviceError.operationFailed("Could not save \(key) in \(location.domain.name) on \(device.name): \(output.failureMessage)")
        }
    }

    @discardableResult
    public func removeUserDefault(forKey key: String, in domain: String?, of bundleID: String) async throws -> Bool {
        try requireUserDefaults()
        guard !key.isEmpty else { throw UserDefaultsProblem.emptyKey }
        let location = try SimulatorUserDefaults.location(of: domain, in: try await userDefaultsLocations(of: bundleID))
        // `defaults delete` answers a missing key with a message about the domain, so look first.
        guard try await exportedEntries(at: location).contains(where: { $0.key == key }) else { return false }
        let output = try await simctl.run(["spawn", device.id.rawValue, "defaults", "delete", location.path, key], timeout: .seconds(30))
        guard output.succeeded else {
            throw DeviceError.operationFailed("Could not delete \(key) from \(location.domain.name) on \(device.name): \(output.failureMessage)")
        }
        return true
    }

    // MARK: Helpers

    private func requireUserDefaults() throws {
        guard appActions.contains(.userDefaults) else { throw DeviceError.unsupported("reading an app's preferences") }
    }

    /// The app's own domain and the app groups the simulator gives it.
    private func userDefaultsLocations(of bundleID: String) async throws -> [SimulatorUserDefaults.Location] {
        guard let bundleID = SimulatorAppActions.trimmed(bundleID) else {
            throw DeviceError.operationFailed("Say which app, by its bundle identifier.")
        }
        let udid = device.id.rawValue
        let container = try await simctl.run(["get_app_container", udid, bundleID, "data"], timeout: .seconds(30))
        let dataContainer = container.standardOutput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard container.succeeded, dataContainer.hasPrefix("/") else {
            throw DeviceError.operationFailed("\(bundleID) is not installed on \(device.name), so it has no preferences to show. Install it first.")
        }
        // An app without app groups answers this with an error or nothing; either is "no groups".
        let listing = try await simctl.run(["get_app_container", udid, bundleID, "groups"], timeout: .seconds(30))
        let groups = listing.succeeded ? SimulatorUserDefaults.groups(inListing: listing.standardOutput) : []
        return SimulatorUserDefaults.locations(bundleID: bundleID, dataContainer: dataContainer, groups: groups)
    }

    private func exportedEntries(at location: SimulatorUserDefaults.Location) async throws -> [DefaultsEntry] {
        let output = try await simctl.run(["spawn", device.id.rawValue, "defaults", "export", location.path, "-"], timeout: .seconds(30))
        guard output.succeeded else {
            if SimulatorUserDefaults.isMissingDomain(output) { return [] }
            throw DeviceError.operationFailed("Could not read \(location.domain.name) on \(device.name): \(output.failureMessage)")
        }
        return try SimulatorUserDefaults.entries(fromExport: output.standardOutput)
    }
}
