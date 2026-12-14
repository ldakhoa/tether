import SwiftUI
import os

/// Lakeside for Apple Watch: the booked trip at a glance, on one screen the Digital Crown scrolls.
/// It runs on its own (no iPhone app needed) and, like the phone app, starts from its launch
/// arguments and keeps nothing.
@main
struct LakesideWatchApp: App {
    @State private var favorite: Bool
    private let options: WatchOptions

    init() {
        options = WatchOptions(launchArguments: ProcessInfo.processInfo.arguments)
        _favorite = State(initialValue: options.favorite)
        // Before anything is drawn, so the system's fonts follow -LakesideLanguage.
        options.language.preferForThisRun()
        WatchLog.info(
            "launch screen=trip signedIn=yes scenario=success server=none remember=no"
                + " language=\(options.language.resolved.rawValue)")
    }

    var body: some Scene {
        WindowGroup {
            TripGlance(favorite: $favorite, language: options.language.resolved)
                .environment(\.locale, options.language == .system ? .current : options.language.resolved.locale)
        }
    }
}

/// The phone app's launch arguments that mean something here: `-LakesideFavorite YES` and
/// `-LakesideLanguage system|en|ja`.
struct WatchOptions {
    var favorite = false
    var language = LanguageChoice.system

    init(launchArguments: [String]) {
        favorite = ["yes", "true", "1", "on"].contains(Self.value(of: "-LakesideFavorite", in: launchArguments)?.lowercased() ?? "")
        if let value = Self.value(of: "-LakesideLanguage", in: launchArguments) {
            language = LanguageChoice(rawValue: value.lowercased()) ?? language
        }
    }

    private static func value(of name: String, in arguments: [String]) -> String? {
        guard let index = arguments.firstIndex(of: name), index + 1 < arguments.count else { return nil }
        return arguments[index + 1]
    }
}

/// The same log lines as the phone app, in the same subsystem and category.
enum WatchLog {
    private static let logger = Logger(subsystem: "com.example.LakesideDemo", category: "app")

    static func info(_ line: String) {
        logger.info("\(line, privacy: .public)")
    }
}
