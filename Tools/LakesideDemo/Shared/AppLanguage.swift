import Foundation

/// The languages Lakeside's own texts come in. Both apps (iPhone and Apple Watch) build this file.
///
/// Every text is written in English in the code and looked up by that English text in
/// `ja.lproj/Localizable.strings`; English needs no table. The look-up goes to the language
/// chosen at launch rather than to the bundle's preferred localization, so that
/// `-LakesideLanguage ja` shows Japanese on an English device and the other way round.
enum AppLanguage: String, Sendable {
    case en, ja

    /// The device's language as the app counts it: Japanese when the first preferred language is
    /// Japanese (the device's, or the per-app language chosen in Settings), English otherwise.
    static var device: AppLanguage {
        Locale.preferredLanguages.first?.hasPrefix("ja") == true ? .ja : .en
    }

    /// The text shown for `english` in this language.
    func callAsFunction(_ english: String) -> String {
        guard self == .ja, let bundle = Self.japanese else { return english }
        return bundle.localizedString(forKey: english, value: english, table: nil)
    }

    /// The text shown for the format `english` (such as `"Photo %lld of %lld"`), filled in.
    func callAsFunction(format english: String, _ arguments: any CVarArg...) -> String {
        String(format: self(english), locale: locale, arguments: arguments)
    }

    var locale: Locale { Locale(identifier: rawValue) }

    private static let japanese: Bundle? = Bundle.main.path(forResource: "ja", ofType: "lproj").flatMap(Bundle.init(path:))
}

/// `-LakesideLanguage`: the device's language, or one of the two whatever the device's is.
enum LanguageChoice: String, Sendable {
    case system, en, ja

    /// With `en` or `ja`, makes that language the app's preferred one for this run only, as
    /// Xcode's App Language option does with `-AppleLanguages`: the system then sets Japanese text
    /// in a Japanese font and shows its own texts for the app in that language where it can.
    /// Nothing is saved; with `system` nothing changes.
    func preferForThisRun() {
        guard self != .system else { return }
        let defaults = UserDefaults.standard
        var arguments = defaults.volatileDomain(forName: UserDefaults.argumentDomain)
        arguments["AppleLanguages"] = [rawValue]
        defaults.setVolatileDomain(arguments, forName: UserDefaults.argumentDomain)
    }

    var resolved: AppLanguage {
        switch self {
        case .system: .device
        case .en: .en
        case .ja: .ja
        }
    }
}
