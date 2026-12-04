import Foundation
import os
import Sparkle
import TetherCore

/// The live updater: Sparkle's standard controller, which shows its own windows and asks before
/// installing anything. It reads the feed and the public key from Info.plist (`SUFeedURL`,
/// `SUPublicEDKey`). A check that runs on its own and fails (the feed cannot be reached, for
/// example) is only logged; one the person asked for answers in a window.
@MainActor
final class SparkleUpdateDriver: NSObject, UpdateDriver, SPUUpdaterDelegate {
    private nonisolated static let logger = Logger(subsystem: Tether.identity.loggerSubsystem, category: "Updates")

    var onChange: (@MainActor () -> Void)?
    private var controller: SPUStandardUpdaterController!
    private var observations: [NSKeyValueObservation] = []

    override init() {
        super.init()
        controller = SPUStandardUpdaterController(startingUpdater: false, updaterDelegate: self, userDriverDelegate: nil)
        let updater = controller.updater
        let changed: @Sendable () -> Void = { [weak self] in
            MainActor.assumeIsolated { self?.onChange?() }
        }
        observations = [
            updater.observe(\.canCheckForUpdates) { _, _ in changed() },
            updater.observe(\.automaticallyChecksForUpdates) { _, _ in changed() },
            updater.observe(\.automaticallyDownloadsUpdates) { _, _ in changed() },
            updater.observe(\.lastUpdateCheckDate) { _, _ in changed() },
        ]
    }

    private var updater: SPUUpdater { controller.updater }

    var automaticallyChecksForUpdates: Bool {
        get { updater.automaticallyChecksForUpdates }
        set { updater.automaticallyChecksForUpdates = newValue }
    }

    var automaticallyDownloadsUpdates: Bool {
        get { updater.automaticallyDownloadsUpdates }
        set { updater.automaticallyDownloadsUpdates = newValue }
    }

    var lastUpdateCheckDate: Date? { updater.lastUpdateCheckDate }

    var canCheckForUpdates: Bool { updater.canCheckForUpdates }

    func start() throws {
        try updater.start()
    }

    func checkForUpdates() {
        controller.checkForUpdates(nil)
    }

    // MARK: SPUUpdaterDelegate

    func updater(_ updater: SPUUpdater, didFinishUpdateCycleFor updateCheck: SPUUpdateCheck, error: (any Error)?) {
        if let error = error as NSError?, !Self.isQuiet(error) {
            // Until the repository's releases are public the feed cannot be read; a check the
            // updater ran on its own ends here without a window.
            Self.logger.error("Update check failed: \(error.localizedDescription, privacy: .public) (\(error.domain, privacy: .public) \(error.code))")
        }
        onChange?()
    }

    /// No update, or the person cancelled: not failures.
    private static func isQuiet(_ error: NSError) -> Bool {
        error.domain == SUSparkleErrorDomain
            && (error.code == Int(SUError.noUpdateError.rawValue) || error.code == Int(SUError.installationCanceledError.rawValue))
    }

    nonisolated static func logStartFailure(_ error: any Error) {
        logger.error("The updater could not start: \(error.localizedDescription, privacy: .public)")
    }
}

extension UpdatesModel {
    /// The model for this launch: Sparkle when the launch may update, a fake that never touches
    /// the network otherwise.
    static func make(options: LaunchOptions, startsHidden: Bool, configuration: UpdateConfiguration = .main) -> UpdatesModel {
        let availability = UpdateAvailability.decide(configuration: configuration, options: options, startsHidden: startsHidden)
        let driver: any UpdateDriver = availability == .available ? SparkleUpdateDriver() : FakeUpdateDriver()
        return UpdatesModel(availability: availability, driver: driver)
    }

    nonisolated static func logStartFailure(_ error: any Error) {
        SparkleUpdateDriver.logStartFailure(error)
    }
}
