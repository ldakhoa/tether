import TetherCore

extension SimulatorSlimBoot {
    private typealias Feature = SimulatorServiceTier.Feature

    private static let groups: [Feature: Set<String>] = [
        .push: ["apsd", "webkit.webpushd"],
        .storekit: ["storekitd", "itunesstored", "appstored", "amsaccountsd", "amsengagementd", "appstorecomponentsd", "askpermissiond"],
        .appStore: ["itunescloudd", "storebookkeeperd", "appstored"],
        .universalLinks: ["swcd"],
        .spotlight: ["corespotlightservice", "searchd", "searchtoold", "spotlightknowledged", "spotlightknowledged.updater", "parsecd", "parsec-fbf", "suggestd"],
        .siri: [
            "assistantd", "assistant_cdmd", "assistant_service", "corespeechd", "siri.acousticsignature", "siri.context.service", "siriactionsd",
            "siriinferenced", "siriknowledged", "sirittsd", "speechmodeltrainingd", "voicebankingd", "voiced", "generativeexperiencesd",
            "intelligencecontextd", "intelligenceflowd", "intelligenceplatformd", "intelligencetasksd", "knowledgeconstructiond", "linkd",
            "mlhostd", "mlruntimed", "mobileassetd", "modelcatalogd", "modelmanagerd", "naturallanguaged", "textunderstandingd", "managedassetsd",
        ],
        .icloud: ["akd", "appleaccountd", "appleaccounttransparencyd", "appleidsetupd", "bird", "cloudd", "ckdiscretionaryd", "cloudsettingssyncagent", "icloudsubscriptionoptimizerd", "syncdefaultsd"],
        .keychainSync: ["SecureBackupDaemon", "TrustedPeersHelper", "cdpd", "protectedcloudstorage.protectedcloudkeysyncing", "security.cloudkeychainproxy3", "sosd"],
        .contacts: ["contactsd", "contacts.postersyncd", "dataaccess.dataaccessd", "exchangesyncd", "peopled"],
        .calendar: ["calaccessd", "dataaccess.dataaccessd", "exchangesyncd"],
        .reminders: ["remindd"],
        .mail: ["email.maild", "icloudmailagent", "dataaccess.dataaccessd", "exchangesyncd"],
        .photos: ["assetsd", "assetsd.nebulad", "cloudphotod", "mediaanalysisd", "mediaanalysisd.service", "mediastream.mstreamd", "photoanalysisd", "photosface"],
        .health: ["activityawardsd", "activitysharingd", "fitcore", "fitcore.session", "fitnesscoachingd", "fitnessintelligenced", "healthappd", "healthcontentd", "healthd", "healtheventsd", "healthrecordsd"],
        .homekit: ["homed", "homeeventsd", "rapportd"],
        .imessage: ["identityservicesd", "ids_simd", "imautomatichistorydeletionagent", "imcore.imtransferagent", "imdpersistence.IMDPersistenceAgent", "facetimemessagestored", "stickersd", "telephonyutilities.callservicesd"],
        .widgets: ["chronod", "liveactivitiesd", "navd", "linkd"],
        .wallet: ["passd", "financed", "merchantd", "finhealthd", "coreidvd"],
        .maps: ["MapKit.SnapshotService", "Maps.geocorrectiond", "Maps.mapspushd", "Maps.mapssyncd", "maps.destinationd", "navd", "geoanalyticsd"],
        .weather: ["weatherd"],
        .news: ["newsd"],
        .gameCenter: ["gamed", "gamesaved", "GameController.gamecontrollerd"],
        .findMy: ["findmy.findmylocated"],
        .screenTime: ["FamilyControlsAgent", "ScreenTimeAgent", "ScreenTimeSettingsAgent", "UsageTrackingAgent"],
    ]

    private static let dependencies: [Feature: Set<Feature>] = [
        .appStore: [.storekit], .storekit: [.icloud, .wallet], .siri: [.spotlight], .keychainSync: [.icloud],
        .icloud: [.push], .reminders: [.calendar], .mail: [.icloud], .photos: [.icloud], .homekit: [.keychainSync],
        .imessage: [.contacts, .icloud], .wallet: [.push], .gameCenter: [.icloud], .findMy: [.icloud],
    ]

    private static let lean: Set<String> = {
        let off: [Feature] = [.siri, .keychainSync, .homekit, .imessage, .news, .findMy, .screenTime]
        return Set(off.flatMap { groups[$0] ?? [] }).subtracting([
            "corespeechd", "telephonyutilities.callservicesd", "mobileassetd", "managedassetsd", "linkd",
        ]).union([
            "triald", "carkitd", "companiond", "healthappd", "fitnesscoachingd", "photoanalysisd", "mediaanalysisd",
            "mediaanalysisd.service", "Maps.mapssyncd", "Maps.mapspushd", "SafariBookmarksSyncAgent", "WebBookmarks.webbookmarksd",
            "diagnosticextensionsd", "geoanalyticsd", "rtcreportingd", "feedbackd", "ap.promotedcontentd",
        ])
    }()

    /// The services `slim-disable` may name: a slim tier turns them off already, a Slim Simulator
    /// start leaves them on. Everything the device or Tether's control needs is not here. The
    /// `tether` command checks the same list.
    static let optionalServices: Set<String> = [
        "amsaccountsd", "amsengagementd", "appstored", "apsd", "assetsd", "calaccessd",
        "chronod", "contactsd", "financed", "itunesstored", "linkd", "liveactivitiesd",
        "navd", "passd", "security.cloudkeychainproxy3", "storebookkeeperd", "storekitd", "swcd",
    ]

    /// The services a Slim Simulator start leaves off, with what this Mac keeps and adds.
    static func slimServices(keep: Set<SimulatorServiceTier.Feature>, disable: Set<String>) -> [String] {
        guard !keep.isEmpty || !disable.isEmpty else { return disabledServices }
        let off = Set(disabledServices.map { String($0.dropFirst("com.apple.".count)) })
        return labels(off: off.union(disable.intersection(optionalServices)), keep: keep)
    }

    static func services(for tier: SimulatorServiceTier, disable: Set<String> = []) -> [String] {
        guard tier.name != .stock else { return [] }
        var off = lean
        if tier.name == .slim {
            off.formUnion(disabledServices.map { String($0.dropFirst("com.apple.".count)) })
            for labels in groups.values { off.formUnion(labels) }
            off.formUnion(disable.intersection(optionalServices))
        }
        for feature in tier.except { off.formUnion(groups[feature] ?? []) }
        return labels(off: off, keep: tier.keep)
    }

    // What is kept, and what that depends on, wins over what is turned off.
    private static func labels(off: Set<String>, keep: Set<SimulatorServiceTier.Feature>) -> [String] {
        var off = off
        var keep = keep
        var remaining = Array(keep)
        while let feature = remaining.popLast() {
            off.subtract(groups[feature] ?? [])
            for dependency in dependencies[feature] ?? [] where keep.insert(dependency).inserted {
                remaining.append(dependency)
            }
        }
        return off.map { "com.apple.\($0)" }.filter { !neverDisabled.contains($0) }.sorted()
    }
}

public extension SimulatorBackend {
    /// The services `--slim-disable` may name, without `com.apple.`.
    static var optionalServices: Set<String> { SimulatorSlimBoot.optionalServices }
}
