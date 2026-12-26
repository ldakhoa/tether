import Darwin
import Foundation
import TetherCore

/// Starts a simulator without the background services an app under development does not use.
///
/// launchd_sim, the host process that runs a simulator's launchd, reads its job overrides from
/// `/private/var/tmp/com.apple.CoreSimulator.SimDevice.<udid>/disabled.plist` once, when it
/// starts, and applies them to every domain of the guest, `user/501` included (where the
/// services below run; `simctl boot --disabledJob` only reaches the system domain). A slim boot
/// adds `<label> = true` for every service below to that file, starts the boot, and puts the
/// file's earlier bytes back as soon as CoreSimulator's boot call returns. The running
/// launchd_sim keeps what it read, so this boot stays slim; the next boot, by Tether, Xcode or
/// Simulator.app, reads the restored file and runs every service.
///
/// If the process dies between writing the file and restoring it, the backup in
/// `pendingDirectory` lets the next Tether process restore it (`recoverInterruptedBoots`).
///
/// launchd_sim honours those overrides from iOS and iPadOS 18.5 on (`supports`); on 17.x and 18.3
/// the boot comes up with every service. A boot is reported slim (`isSlim`) only when the
/// simulator's launchd confirms it (`canary`), so a runtime that ignores the file reports full.
///
/// Measured with Xcode 27.2 on iOS 26.3 and iOS 27.0 iPhones and iPads, and an iPhone Duo on
/// iOS 27.1 (2026-12-19).
public enum SimulatorSlimBoot {
    /// Whether a device on this platform (`DevicePlatform.rawValue`) and runtime may boot slim: an
    /// iPhone or iPad on iOS or iPadOS 18.5 or later, the same runtimes that can start a service
    /// tier. Public so the app offers Restart as Slim Simulator only where a slim boot takes.
    public static func supports(platform: String?, runtimeVersion: String?) -> Bool {
        SimulatorServiceTier.supports(platform: platform.flatMap(DevicePlatform.init(rawValue:)), version: runtimeVersion)
    }

    // The service list comes from simslim (https://github.com/MobAI-App/simslim, profiles.go at
    // 2af7893), used under the MIT License:
    //
    //   Copyright (c) 2026 Interlap
    //
    //   Permission is hereby granted, free of charge, to any person obtaining a copy of this
    //   software and associated documentation files (the "Software"), to deal in the Software
    //   without restriction, including without limitation the rights to use, copy, modify, merge,
    //   publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons
    //   to whom the Software is furnished to do so, subject to the following conditions:
    //
    //   The above copyright notice and this permission notice shall be included in all copies or
    //   substantial portions of the Software.
    //
    //   THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED,
    //   INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR
    //   PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE
    //   FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
    //   OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
    //   DEALINGS IN THE SOFTWARE.
    //
    // Left out of simslim's list so they keep working on a slim boot: push (apsd), StoreKit and
    // the App Store (storekitd, itunesstored, appstored, the AMS daemons, passd, financed),
    // universal links (swcd), the Photos, Contacts and Calendar pickers (assetsd, contactsd,
    // calaccessd), and the Home Screen's wallpaper and widgets (PosterBoard, chronod,
    // liveactivitiesd, navd, and linkd, which runs the App Intent behind a widget's button).
    /// The launchd labels a slim boot leaves off. None of them is in `neverDisabled`.
    static let disabledServices: [String] = [
        "com.apple.ClipServices.clipserviced", "com.apple.FamilyControlsAgent", "com.apple.GameController.gamecontrollerd",
        "com.apple.MapKit.SnapshotService", "com.apple.Maps.geocorrectiond", "com.apple.Maps.mapspushd",
        "com.apple.Maps.mapssyncd", "com.apple.RemoteManagementAgent", "com.apple.Safari.History",
        "com.apple.Safari.SafeBrowsing.Service", "com.apple.Safari.passwordbreachd", "com.apple.SafariBookmarksSyncAgent",
        "com.apple.ScreenTimeAgent", "com.apple.ScreenTimeSettingsAgent", "com.apple.SecureBackupDaemon",
        "com.apple.StatusKitAgent", "com.apple.TrustedPeersHelper", "com.apple.UsageTrackingAgent",
        "com.apple.WebBookmarks.webbookmarksd", "com.apple.accessibility.axassetsd", "com.apple.activityawardsd",
        "com.apple.activitysharingd", "com.apple.akd", "com.apple.announced", "com.apple.ap.adprivacyd",
        "com.apple.ap.promotedcontentd", "com.apple.appleaccountd", "com.apple.appleaccounttransparencyd",
        "com.apple.appleidsetupd", "com.apple.appstorecomponentsd", "com.apple.askpermissiond", "com.apple.asktod",
        "com.apple.assetsd.nebulad", "com.apple.assetsubscriptiond", "com.apple.assistant_cdmd", "com.apple.assistant_service",
        "com.apple.avatarsd", "com.apple.bird", "com.apple.businessservicesd", "com.apple.carkitd", "com.apple.cdpd",
        "com.apple.ckdiscretionaryd", "com.apple.cloudd", "com.apple.cloudphotod", "com.apple.cloudsettingssyncagent",
        "com.apple.communicationtrustd", "com.apple.companiond", "com.apple.contacts.postersyncd", "com.apple.coreidvd",
        "com.apple.corespeechd", "com.apple.corespotlightservice", "com.apple.countryd", "com.apple.dataaccess.dataaccessd",
        "com.apple.deviceaccessd", "com.apple.devicecheckd", "com.apple.diagnosticextensionsd", "com.apple.email.maild",
        "com.apple.exchangesyncd", "com.apple.facetimemessagestored", "com.apple.familycircled", "com.apple.familynotification",
        "com.apple.feedbackd", "com.apple.findmy.findmylocated", "com.apple.finhealthd", "com.apple.fitcore",
        "com.apple.fitcore.session", "com.apple.fitnesscoachingd", "com.apple.fitnessintelligenced", "com.apple.followupd",
        "com.apple.gamesaved", "com.apple.generativeexperiencesd", "com.apple.geoanalyticsd", "com.apple.healthappd",
        "com.apple.healthcontentd", "com.apple.healthd", "com.apple.healtheventsd", "com.apple.healthrecordsd",
        "com.apple.homed", "com.apple.homeeventsd", "com.apple.icloudmailagent", "com.apple.icloudsubscriptionoptimizerd",
        "com.apple.identityservicesd", "com.apple.ids_simd", "com.apple.imautomatichistorydeletionagent",
        "com.apple.imcore.imtransferagent", "com.apple.imdpersistence.IMDPersistenceAgent", "com.apple.ind",
        "com.apple.intelligencecontextd", "com.apple.intelligenceflowd", "com.apple.intelligenceplatformd",
        "com.apple.intelligencetasksd", "com.apple.itunescloudd", "com.apple.jetpackassetd", "com.apple.knowledgeconstructiond",
        "com.apple.managedassetsd", "com.apple.managedconfiguration.passcodenagd",
        "com.apple.maps.destinationd", "com.apple.mediaanalysisd", "com.apple.mediaanalysisd.service",
        "com.apple.medialibraryd", "com.apple.mediastream.mstreamd", "com.apple.merchantd", "com.apple.mlhostd",
        "com.apple.mlruntimed", "com.apple.mobileassetd", "com.apple.modelcatalogd", "com.apple.modelmanagerd",
        "com.apple.musicd", "com.apple.naturallanguaged", "com.apple.newsd", "com.apple.parsec-fbf", "com.apple.parsecd",
        "com.apple.peopled", "com.apple.photoanalysisd", "com.apple.photosface", "com.apple.proactiveeventtrackerd",
        "com.apple.protectedcloudstorage.protectedcloudkeysyncing", "com.apple.purplebuddy.budd", "com.apple.rapportd",
        "com.apple.remindd", "com.apple.remotemanagementd", "com.apple.replicatord", "com.apple.rtcreportingd",
        "com.apple.safarifetcherd", "com.apple.searchd", "com.apple.searchtoold", "com.apple.securityuploadd",
        "com.apple.siri.acousticsignature", "com.apple.siri.context.service", "com.apple.siriactionsd",
        "com.apple.siriinferenced", "com.apple.siriknowledged", "com.apple.sirittsd", "com.apple.sociallayerd",
        "com.apple.sosd", "com.apple.speechmodeltrainingd", "com.apple.spotlightknowledged",
        "com.apple.spotlightknowledged.updater", "com.apple.stickersd", "com.apple.storagedatad", "com.apple.suggestd",
        "com.apple.syncdefaultsd", "com.apple.telephonyutilities.callservicesd", "com.apple.textunderstandingd",
        "com.apple.tipsd", "com.apple.triald", "com.apple.tvremoted", "com.apple.videosubscriptionsd",
        "com.apple.voicebankingd", "com.apple.voiced", "com.apple.wcd", "com.apple.weatherd", "com.apple.webkit.adattributiond",
        "com.apple.webkit.webpushd", "com.apple.webprivacyd",
    ]

    /// Services no boot turns off, whatever the tier or the features kept: `sharingd` runs the
    /// system share sheets, `assistantd` hosts dictation (without it the system Spotlight app
    /// leaks memory), and `gamed` is what an XCUITest app launch waits for (DTServiceHub, GameKit).
    static let neverDisabled: Set<String> = ["com.apple.sharingd", "com.apple.assistantd", "com.apple.gamed"]

    /// A service whose override is read back after boot to confirm the boot really is slim.
    static let canary = "com.apple.triald"

    static func storeURL(udid: String, root: URL = URL(filePath: "/private/var/tmp", directoryHint: .isDirectory)) -> URL {
        root.appending(path: "com.apple.CoreSimulator.SimDevice.\(udid)/disabled.plist")
    }

    /// Where the store's earlier bytes wait while a slim boot starts:
    /// ~/Library/Application Support/dev.tether.simulator/slim-pending/<udid>.plist (an empty file
    /// stands for "there was no store").
    static var pendingDirectory: URL {
        SimulatorBootState.defaultDirectory.deletingLastPathComponent().appending(path: "slim-pending", directoryHint: .isDirectory)
    }

    /// The store with every service in `disabledServices` set to disabled, other entries kept.
    static func slimmed(_ original: Data?, services: [String] = disabledServices) throws -> Data {
        var entries: [String: Any] = [:]
        if let original, !original.isEmpty {
            guard let dictionary = try PropertyListSerialization.propertyList(from: original, format: nil) as? [String: Any] else {
                throw CocoaError(.propertyListReadCorrupt)
            }
            entries = dictionary
        }
        for label in services where !neverDisabled.contains(label) { entries[label] = true }
        return try PropertyListSerialization.data(fromPropertyList: entries, format: .xml, options: 0)
    }

    /// The guest can change files in its scratch folder. Open the folder relative to
    /// the Mac's temporary directory and keep that same folder for the whole update.
    private static func openStore(_ store: URL, create: Bool) throws -> Int32? {
        let directory = store.deletingLastPathComponent()
        let root = SimulatorStateFile.absolutePath(directory.deletingLastPathComponent())
        let parent = open(root, O_RDONLY | O_DIRECTORY | O_NOFOLLOW_ANY | O_CLOEXEC)
        guard parent >= 0 else { throw CocoaError(.fileReadUnknown) }
        defer { close(parent) }
        let name = directory.lastPathComponent
        if create, mkdirat(parent, name, 0o700) != 0, errno != EEXIST { throw CocoaError(.fileWriteUnknown) }
        let folder = openat(parent, name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        if folder < 0, !create, errno == ENOENT { return nil }
        guard folder >= 0 else { throw CocoaError(.fileReadUnknown) }
        var info = stat()
        guard fstat(folder, &info) == 0, info.st_uid == geteuid() else {
            close(folder)
            throw CocoaError(.fileReadNoPermission)
        }
        return folder
    }

    /// Writes the slim store for a shut-down device and remembers how to undo it.
    static func prepare(udid: String, services: [String] = disabledServices, storeRoot: URL? = nil, pending: URL = pendingDirectory) throws {
        guard !udid.isEmpty, !udid.contains("/") else { throw CocoaError(.fileWriteInvalidFileName) }
        let store = storeRoot.map { storeURL(udid: udid, root: $0) } ?? storeURL(udid: udid)
        guard let folder = try openStore(store, create: true) else { throw CocoaError(.fileWriteUnknown) }
        defer { close(folder) }
        let backup = pending.appending(path: "\(udid).plist")
        let current = try SimulatorStateFile.setting(store.lastPathComponent, in: folder)
        let interrupted = FileManager.default.fileExists(atPath: backup.path)
        let original = interrupted ? try Data(contentsOf: backup) : current
        let overrides = try slimmed(original, services: services)
        try FileManager.default.createDirectory(at: pending, withIntermediateDirectories: true)
        // A backup left by an interrupted boot already holds the bytes from before it.
        if !interrupted {
            try (original ?? Data()).write(to: backup, options: .atomic)
        }
        try SimulatorStateFile.replaceSetting(store.lastPathComponent, in: folder, with: overrides)
    }

    /// Puts the store back as it was before `prepare`; does nothing when no boot is pending.
    @discardableResult
    static func restore(udid: String, storeRoot: URL? = nil, pending: URL = pendingDirectory) -> Bool {
        guard !udid.isEmpty, !udid.contains("/") else { return false }
        let store = storeRoot.map { storeURL(udid: udid, root: $0) } ?? storeURL(udid: udid)
        let backup = pending.appending(path: "\(udid).plist")
        guard FileManager.default.fileExists(atPath: backup.path) else { return true }
        do {
            let original = try Data(contentsOf: backup)
            if let folder = try openStore(store, create: !original.isEmpty) {
                defer { close(folder) }
                let name = store.lastPathComponent
                let exists = try SimulatorStateFile.hasSetting(name, in: folder)
                if original.isEmpty {
                    if exists, unlinkat(folder, name, 0) != 0 { return false }
                } else {
                    try SimulatorStateFile.replaceSetting(name, in: folder, with: original)
                }
            }
            try FileManager.default.removeItem(at: backup)
            return true
        } catch {
            return false
        }
    }

    /// Restores the store of every device whose slim boot a dead process left half done. Call it
    /// once when a process that boots simulators starts, before it boots any.
    public static func recoverInterruptedBoots() {
        recoverInterruptedBoots(pending: pendingDirectory)
    }

    static func recoverInterruptedBoots(pending: URL, storeRoot: URL? = nil) {
        let files = (try? FileManager.default.contentsOfDirectory(at: pending, includingPropertiesForKeys: nil)) ?? []
        for file in files where file.pathExtension == "plist" {
            restore(udid: file.deletingPathExtension().lastPathComponent, storeRoot: storeRoot, pending: pending)
        }
    }

    /// Whether `launchctl print-disabled system` output shows the canary turned off.
    static func isCanaryDisabled(printDisabledOutput output: String) -> Bool {
        output.split(separator: "\n").contains { line in
            line.contains("\"\(canary)\"") && (line.contains("=> disabled") || line.contains("=> true"))
        }
    }
}
