import Foundation

/// An Apple developer team this Mac can sign with.
struct SigningTeam: Hashable, Identifiable, Sendable {
    /// The ten-character team ID.
    let id: String
    let name: String
    /// A free Personal Team: its profiles expire after 7 days.
    let isPersonal: Bool

    /// "Name (TEAMID)", or "Name (Personal Team)".
    var title: String {
        isPersonal ? "\(name) (Personal Team)" : "\(name) (\(id))"
    }
}

/// What the setup sheet needs to know about signing on this Mac.
struct SigningTeamListing: Equatable, Sendable {
    /// xcodebuild builds the runner; without Xcode nothing can be signed.
    var isXcodeInstalled: Bool
    /// The teams of the accounts in Xcode › Settings › Accounts.
    var teams: [SigningTeam]
    /// The team last chosen in Xcode, a sensible first choice.
    var lastSelectedTeamID: String?
}

/// Where the setup sheet finds the teams to offer.
protocol SigningTeamSource: Sendable {
    func listing() async -> SigningTeamListing
}

/// The teams Xcode keeps for the accounts in Settings › Accounts, read from Xcode's preferences.
/// Reading another app's preferences shows no prompt and touches neither the keychain nor the
/// network: the teams are a plain list of IDs and names. (The signing certificates in the
/// keychain would also give team IDs, but automatic signing needs an account in Xcode anyway,
/// so a team that is only in the keychain could not build the runner.)
struct XcodeAccountTeams: SigningTeamSource {
    static let domain = "com.apple.dt.Xcode"
    /// `[account identifier: [[teamID, teamName, isFreeProvisioningTeam, teamType]]]`. Older
    /// versions of Xcode used the second key with the same shape.
    static let teamKeys = ["IDEProvisioningTeamByIdentifier", "IDEProvisioningTeams"]
    static let lastSelectedKey = "IDEProvisioningTeamManagerLastSelectedTeamID"

    func listing() async -> SigningTeamListing {
        let installed = await Self.isXcodeInstalled()
        let domain = Self.domain as CFString
        // Xcode may have changed them since the app started.
        CFPreferencesAppSynchronize(domain)
        let value = Self.teamKeys.lazy.compactMap { CFPreferencesCopyAppValue($0 as CFString, domain) }.first
        let last = CFPreferencesCopyAppValue(Self.lastSelectedKey as CFString, domain) as? String
        return SigningTeamListing(isXcodeInstalled: installed, teams: Self.teams(from: value), lastSelectedTeamID: last)
    }

    /// The teams in Xcode's preference value, without duplicates (one team can be on two
    /// accounts), sorted by name.
    static func teams(from value: Any?) -> [SigningTeam] {
        guard let accounts = value as? [String: Any] else { return [] }
        var seen: [String: SigningTeam] = [:]
        for case let entries as [[String: Any]] in accounts.values {
            for entry in entries {
                guard let id = entry["teamID"] as? String, !id.isEmpty else { continue }
                let name = (entry["teamName"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? id
                let personal = entry["isFreeProvisioningTeam"] as? Bool ?? false
                seen[id] = SigningTeam(id: id, name: name, isPersonal: personal)
            }
        }
        return seen.values.sorted {
            $0.name.localizedStandardCompare($1.name) == .orderedAscending || ($0.name == $1.name && $0.id < $1.id)
        }
    }

    /// Whether xcrun finds xcodebuild: the Command Line Tools alone do not have it.
    static func isXcodeInstalled() async -> Bool {
        await withCheckedContinuation { continuation in
            let process = Process()
            process.executableURL = URL(filePath: "/usr/bin/xcrun")
            process.arguments = ["--find", "xcodebuild"]
            process.standardOutput = FileHandle.nullDevice
            process.standardError = FileHandle.nullDevice
            process.terminationHandler = { continuation.resume(returning: $0.terminationStatus == 0) }
            do {
                try process.run()
            } catch {
                process.terminationHandler = nil
                continuation.resume(returning: false)
            }
        }
    }
}

/// A fixed list, for tests and the demo.
struct FixedSigningTeams: SigningTeamSource {
    var value: SigningTeamListing

    func listing() async -> SigningTeamListing { value }
}
