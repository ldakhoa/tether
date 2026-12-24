import Foundation
import TetherCore

/// Starts an emulator without the Google apps an app under test does not use, and puts them back.
///
/// Android keeps an app that is turned off (`pm disable-user`) turned off over restarts, saved
/// states and copies of the device. So the guest itself carries the note that says which apps Tether
/// turned off: an app someone else turned off is never turned on again. The note can be written by
/// anyone who may change the guest's settings, and is trusted only as far as the list below: no
/// other package is ever touched.
enum AndroidServiceTiers {
    typealias Tier = SimulatorServiceTier

    /// The bundled apps a lean or slim start turns off, by the name `--keep` has for them. Nothing
    /// another app builds on is here: not Play services, its store, the system's WebView, Chrome, the
    /// launcher, a keyboard, the contacts, phone and messages apps with the roles they hold, or a
    /// provider of data. An app that opens a link or a file for one of these finds no app for it,
    /// as on a phone without it. Names are only ever added: a guest may hold a note about each.
    static let apps: [(name: String, feature: Tier.Feature)] = [
        // The search app: Discover, the assistant and its hotword, awake from the first minute on.
        ("com.google.android.googlequicksearchbox", .assistant),
        // Maps inside other apps are drawn by Play services, not by this app.
        ("com.google.android.apps.maps", .maps),
        // Android's own photo picker and the media store are system modules and stay.
        ("com.google.android.apps.photos", .photos),
        ("com.google.android.gm", .mail),
        // The calendar's data is in the system's provider, which stays.
        ("com.google.android.calendar", .calendar),
        // Video inside other apps is played by a web view or by the app itself.
        ("com.google.android.youtube", .youtube),
        ("com.google.android.apps.youtube.music", .music),
        // Files are chosen in the system's own picker; only Drive's folder is missing there.
        ("com.google.android.apps.docs", .drive),
        // Counts screen time in the background.
        ("com.google.android.apps.wellbeing", .wellbeing),
        // Projects to a car, which an emulator has none of.
        ("com.google.android.projection.gearhead", .car),
    ]

    private static let known = Set(apps.map { $0.name })

    /// What a tier turns off where it is installed. Lean and slim are the same for Android.
    static func packages(for tier: Tier) -> Set<String> {
        tier.name == .stock ? [] : Set(apps.filter { !tier.keep.contains($0.feature) }.map { $0.name })
    }

    // MARK: The note in the guest

    static let setting = "tether_service_tier"

    /// What the guest's note says. While apps are being turned off or on it names them with the
    /// stock tier, so that a start that ends half way leaves enough behind to undo it.
    struct Note: Equatable {
        var tier: Tier
        /// The apps Tether turned off, all of them from the list.
        var packages: Set<String>

        init(tier: Tier, packages: Set<String>) {
            self.tier = tier
            self.packages = packages
        }

        /// Nil when there is no note, or none that Tether wrote.
        init?(_ text: String) {
            let parts = text.trimmingCharacters(in: .whitespacesAndNewlines).split(separator: "/", omittingEmptySubsequences: false)
            guard parts.count == 3, let name = Tier.Name(rawValue: String(parts[0])) else { return nil }
            let keep = parts[1].split(separator: ",").compactMap { Tier.Feature(rawValue: String($0)) }
            tier = Tier(name, keep: Set(keep).intersection(Tier.Feature.emulator))
            packages = Set(parts[2].split(separator: ",").map(String.init)).intersection(known)
        }

        var text: String {
            [tier.name.rawValue, tier.keep.map(\.rawValue).sorted().joined(separator: ","), packages.sorted().joined(separator: ",")]
                .joined(separator: "/")
        }
    }

    /// The tier a note stands for; nil for a device with all its apps.
    static func tier(_ note: String) -> Tier? {
        Note(note).flatMap { $0.tier.name == .stock ? nil : $0.tier }
    }

    // MARK: Reading the guest

    struct Guest: Equatable {
        var installed: Set<String>
        var disabled: Set<String>
        /// The names in what Android says of its launcher, keyboard, WebView and package installer.
        var inUse: Set<String>
        var note: Note?

        static let script = [
            "echo '#installed'", "pm list packages --user 0",
            "echo '#disabled'", "pm list packages -d --user 0",
            "echo '#home'", "cmd package resolve-activity --brief --user 0 -a android.intent.action.MAIN -c android.intent.category.HOME",
            "echo '#others'", "settings get secure default_input_method", "dumpsys webviewupdate | grep -m1 'Current WebView package'",
            "cmd package resolve-activity --brief --user 0 -a android.intent.action.INSTALL_PACKAGE -d content://x -t application/vnd.android.package-archive",
            "echo '#note'", "settings get global \(setting)", "echo '#end'",
        ].joined(separator: "; ")

        /// Nil when Android did not say all of it: nothing is turned off on a guess.
        init?(output: String) {
            var sections: [String: [String]] = [:]
            var section = ""
            for line in output.split(whereSeparator: \.isNewline) {
                let line = line.trimmingCharacters(in: .whitespaces)
                if line.hasPrefix("#") { section = String(line.dropFirst()); sections[section] = [] } else { sections[section, default: []].append(line) }
            }
            func packages(_ section: String) -> Set<String> {
                Set((sections[section] ?? []).filter { $0.hasPrefix("package:") }.map { String($0.dropFirst("package:".count)) })
            }
            installed = packages("installed")
            disabled = packages("disabled")
            let home = sections["home"] ?? []
            guard sections["end"] != nil, !installed.isEmpty, home.contains(where: { $0.contains("/") }) else { return nil }
            let words = (home + (sections["others"] ?? [])).flatMap { line in
                line.split { !($0.isASCII && ($0.isLetter || $0.isNumber || $0 == "." || $0 == "_")) }
            }
            inUse = Set(words.map(String.init))
            note = sections["note"]?.first.flatMap { Note($0) }
        }

        static func read(_ adb: any AdbTransport) async throws -> Guest {
            guard let guest = Guest(output: try await adb.shell(script, timeout: .seconds(30)).output) else {
                throw DeviceError.operationFailed(DeviceError.serviceTierNotConfirmed)
            }
            return guest
        }
    }

    // MARK: Starting

    /// Gives a guest that has just booted the services of its start, before anyone is offered the
    /// device, and returns the tier it runs with. A tier the start asked for and did not get is an
    /// error, with the apps put back. The Mac's own choice leaves the device as it is then.
    static func prepare(_ start: SimulatorServicePolicy.Start?, over adb: any AdbTransport) async throws -> Tier? {
        let tier = start?.tier ?? Tier(.stock)
        do {
            // Most starts end here: all apps, and no note of any other start.
            if tier.name == .stock, try await note(adb) == nil { return nil }
            try await apply(tier, over: adb)
            return tier.name == .stock ? nil : tier
        } catch is CancellationError {
            throw CancellationError()
        } catch {
            guard start?.isExplicit == true else { return try? await note(adb).flatMap { $0.tier.name == .stock ? nil : $0.tier } }
            if tier.name != .stock { try? await apply(Tier(.stock), over: adb) }
            throw DeviceError.operationFailed(DeviceError.serviceTierNotConfirmed)
        }
    }

    /// A device that already ran is left as it is; asking for another tier than it has is an error.
    static func check(_ start: SimulatorServicePolicy.Start?, over adb: any AdbTransport) async throws {
        guard let start, start.isExplicit, let tier = start.tier else { return }
        let runs = try await note(adb)?.tier ?? Tier(.stock)
        guard tier.name == .stock ? runs.name == .stock : runs == tier else {
            throw DeviceError.operationFailed(DeviceError.serviceTierNotConfirmed)
        }
    }

    private static func note(_ adb: any AdbTransport) async throws -> Note? {
        let result = try await adb.shell("settings get global \(setting)", timeout: .seconds(10))
        guard result.succeeded else { throw DeviceError.operationFailed(DeviceError.serviceTierNotConfirmed) }
        return Note(result.output)
    }

    private static func apply(_ tier: Tier, over adb: any AdbTransport) async throws {
        let guest = try await Guest.read(adb)
        let ours = guest.note?.packages ?? []
        let off = packages(for: tier).intersection(guest.installed).subtracting(guest.inUse)
        // An app that is off and not in the note was turned off by someone else, and stays theirs.
        let mine = off.filter { ours.contains($0) || !guest.disabled.contains($0) }
        let back = ours.subtracting(mine).intersection(guest.disabled)
        let turnOff = mine.subtracting(guest.disabled)
        if !back.isEmpty || !turnOff.isEmpty {
            try await write(Note(tier: Tier(.stock), packages: mine.union(back)), over: adb)
            try await run("pm enable --user 0", on: back, over: adb)
            try await run("pm disable-user --user 0", on: turnOff, over: adb)
            let after = try await Guest.read(adb)
            guard off.isSubset(of: after.disabled), back.isDisjoint(with: after.disabled) else {
                throw DeviceError.operationFailed(DeviceError.serviceTierNotConfirmed)
            }
        }
        if tier.name == .stock {
            try await adb.check("settings delete global \(setting)", timeout: .seconds(10), operation: "forgetting the service tier")
        } else {
            try await write(Note(tier: tier, packages: mine), over: adb)
        }
    }

    private static func write(_ note: Note, over adb: any AdbTransport) async throws {
        try await adb.check(
            "settings put global \(setting) \(AndroidParsing.shellQuoted(note.text))", timeout: .seconds(10), operation: "noting the service tier")
        guard try await self.note(adb) == note else { throw DeviceError.operationFailed(DeviceError.serviceTierNotConfirmed) }
    }

    /// What the command answers is not read: the list of disabled apps afterwards decides.
    private static func run(_ command: String, on packages: Set<String>, over adb: any AdbTransport) async throws {
        guard !packages.isEmpty else { return }
        _ = try await adb.shell("for p in \(packages.sorted().joined(separator: " ")); do \(command) $p; done", timeout: .seconds(60))
    }
}
