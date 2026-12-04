import Foundation
import Observation

/// What the updater needs from the app's Info.plist: the appcast's address and the EdDSA public
/// key updates are signed with. Both come from build settings in `Project.swift`
/// (`TETHER_UPDATE_FEED_URL`, `TETHER_UPDATE_PUBLIC_KEY`).
struct UpdateConfiguration: Equatable, Sendable {
    static let feedURLKey = "SUFeedURL"
    static let publicKeyKey = "SUPublicEDKey"

    var feedURL: URL?
    var publicKey: String

    init(feedURL: URL?, publicKey: String) {
        self.feedURL = feedURL
        self.publicKey = publicKey
    }

    init(infoDictionary: [String: Any]) {
        let feed = (infoDictionary[Self.feedURLKey] as? String)?.trimmingCharacters(in: .whitespaces) ?? ""
        feedURL = feed.isEmpty ? nil : URL(string: feed)
        publicKey = (infoDictionary[Self.publicKeyKey] as? String)?.trimmingCharacters(in: .whitespaces) ?? ""
    }

    static var main: UpdateConfiguration {
        UpdateConfiguration(infoDictionary: Bundle.main.infoDictionary ?? [:])
    }

    /// A build can be updated only with a feed to read and a key to check what it downloads.
    var isComplete: Bool { feedURL != nil && !publicKey.isEmpty }
}

/// Whether this launch runs the updater, and if not, why.
enum UpdateAvailability: Equatable, Sendable {
    /// The updater runs: automatic checks as set, and Check for Updates….
    case available
    /// The build has no feed or no public key, so nothing it downloads could be trusted.
    case notConfigured
    /// A debug build, the test host, the demo or an agent's hidden launch: never checks.
    case development

    /// Decides once per launch. Development launches win over a missing key, so a debug build
    /// says why it never checks even when it has a key.
    static func decide(
        configuration: UpdateConfiguration,
        options: LaunchOptions,
        startsHidden: Bool,
        isDebugBuild: Bool = UpdateAvailability.isDebugBuild
    ) -> UpdateAvailability {
        if isDebugBuild || options.isTestHost || options.usesDemo || (options.launchedByAgent && startsHidden) {
            return .development
        }
        return configuration.isComplete ? .available : .notConfigured
    }

    static var isDebugBuild: Bool {
        #if DEBUG
        true
        #else
        false
        #endif
    }

    /// Why Check for Updates… is unavailable, for its tooltip and the Settings section.
    var explanation: String? {
        switch self {
        case .available: nil
        case .notConfigured: "Updates are not set up in this build: it has no key to check them with."
        case .development: "Updates are off in development builds, the demo and agent launches."
        }
    }
}

/// The updater as the app uses it. The live one is Sparkle's (`SparkleUpdateDriver`); tests and
/// launches that never update use `FakeUpdateDriver`, which never touches the network.
@MainActor
protocol UpdateDriver: AnyObject {
    var automaticallyChecksForUpdates: Bool { get set }
    /// Downloads updates in the background and installs them when the app quits or is idle.
    var automaticallyDownloadsUpdates: Bool { get set }
    var lastUpdateCheckDate: Date? { get }
    /// False while a check or an update is under way.
    var canCheckForUpdates: Bool { get }
    /// Called whenever one of the values above may have changed.
    var onChange: (@MainActor () -> Void)? { get set }
    /// Starts automatic checks. Called once, and only for `UpdateAvailability.available`.
    func start() throws
    /// A check the person asked for, with the standard window and its answer.
    func checkForUpdates()
}

/// An updater in memory, for tests and for launches that never update.
@MainActor
final class FakeUpdateDriver: UpdateDriver {
    var automaticallyChecksForUpdates = true { didSet { onChange?() } }
    var automaticallyDownloadsUpdates = false { didSet { onChange?() } }
    var lastUpdateCheckDate: Date?
    var canCheckForUpdates = true
    var onChange: (@MainActor () -> Void)?
    var startFailure: (any Error)?
    private(set) var startCount = 0
    private(set) var checkCount = 0

    init(lastUpdateCheckDate: Date? = nil) {
        self.lastUpdateCheckDate = lastUpdateCheckDate
    }

    func start() throws {
        if let startFailure { throw startFailure }
        startCount += 1
    }

    func checkForUpdates() {
        checkCount += 1
    }
}

/// Check for Updates… and Settings ▸ General ▸ Updates. Starts the updater only when the launch
/// allows it (`UpdateAvailability`); otherwise every control is disabled and says why.
@MainActor
@Observable
final class UpdatesModel {
    let availability: UpdateAvailability
    private(set) var checksAutomatically: Bool
    private(set) var downloadsAutomatically: Bool
    private(set) var lastCheck: Date?
    private(set) var isBusy: Bool
    /// Why the updater could not start, when it failed.
    private(set) var startError: String?
    @ObservationIgnored private let driver: any UpdateDriver

    init(availability: UpdateAvailability, driver: any UpdateDriver) {
        self.availability = availability
        self.driver = driver
        checksAutomatically = driver.automaticallyChecksForUpdates
        downloadsAutomatically = driver.automaticallyDownloadsUpdates
        lastCheck = driver.lastUpdateCheckDate
        isBusy = !driver.canCheckForUpdates
        driver.onChange = { [weak self] in self?.refresh() }
    }

    /// Starts the updater when the launch allows it. Safe to call more than once.
    func start() {
        guard availability == .available, !started else { return }
        started = true
        do {
            try driver.start()
            startError = nil
        } catch {
            startError = error.localizedDescription
            UpdatesModel.logStartFailure(error)
        }
        refresh()
    }

    @ObservationIgnored private var started = false

    var isRunning: Bool { started && startError == nil }

    /// Whether Check for Updates… and Check Now can be used now.
    var canCheck: Bool { isRunning && !isBusy }

    /// Whether the two switches can be changed.
    var canChangeSettings: Bool { isRunning }

    /// The tooltip for Check for Updates…, and the line in Settings, when it cannot be used.
    var unavailableReason: String? {
        if let explanation = availability.explanation { return explanation }
        if startError != nil { return "Tether could not start its updater. Its log in Console has the reason." }
        return nil
    }

    func setChecksAutomatically(_ on: Bool) {
        guard canChangeSettings else { return }
        driver.automaticallyChecksForUpdates = on
        refresh()
    }

    func setDownloadsAutomatically(_ on: Bool) {
        guard canChangeSettings else { return }
        driver.automaticallyDownloadsUpdates = on
        refresh()
    }

    func checkForUpdates() {
        guard canCheck else { return }
        driver.checkForUpdates()
        refresh()
    }

    func refresh() {
        checksAutomatically = driver.automaticallyChecksForUpdates
        downloadsAutomatically = driver.automaticallyDownloadsUpdates
        lastCheck = driver.lastUpdateCheckDate
        isBusy = !driver.canCheckForUpdates
    }

    /// The Settings line under Check Now.
    var lastCheckText: String {
        guard let lastCheck else { return "Never checked" }
        return "Last checked \(lastCheck.formatted(date: .abbreviated, time: .shortened))"
    }
}
