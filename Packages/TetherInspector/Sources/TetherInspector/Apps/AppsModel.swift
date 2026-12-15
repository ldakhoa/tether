import AppKit
import Foundation
import Observation
import TetherCore

/// State and actions behind the Apps tab: the installed apps of one session.
@Observable @MainActor
public final class AppsModel {
    /// The groups of the picker at the top of the tab.
    public enum Filter: String, CaseIterable, Identifiable, Sendable {
        case all
        /// Apps installed for development, such as those from Xcode.
        case developer
        /// Apps that can be uninstalled.
        case removable
        /// Apps made by Apple.
        case apple

        public var id: String { rawValue }

        public var title: String {
            switch self {
            case .all: "All"
            case .developer: "Developer"
            case .removable: "Removable"
            case .apple: "Apple"
            }
        }

        /// The group's label for `platform`. On Android, `.developer` is user-installed apps
        /// and `.apple` filters pre-installed system apps.
        public func title(for platform: DevicePlatform) -> String {
            guard platform == .android else { return title }
            return switch self {
            case .all: "All"
            case .developer: "Installed"
            case .removable: "Removable"
            case .apple: "System"
            }
        }

        /// Whether `app` belongs to this group.
        public func includes(_ app: AppInfo) -> Bool {
            includes(app, platform: .iOS)
        }

        /// Whether `app` belongs to this group on `platform`.
        public func includes(_ app: AppInfo, platform: DevicePlatform) -> Bool {
            switch self {
            case .all: true
            case .developer: app.isDeveloperApp
            case .removable: app.isRemovable
            case .apple: platform == .android ? app.isSystemApp : AppsModel.isApple(app)
            }
        }
    }

    nonisolated static func isApple(_ app: AppInfo) -> Bool {
        app.bundleID.hasPrefix("com.apple.")
    }

    public enum InstallState: Equatable, Sendable {
        case idle
        /// Installing the file with this name.
        case installing(String)
        case failed(String)
    }

    /// File extensions `installApp(at:)` accepts.
    public static let installableExtensions: Set<String> = ["app", "ipa", "apk"]

    public let session: any DeviceSession

    /// Every installed app, sorted by name.
    public private(set) var apps: [AppInfo] = []
    public var filter: Filter = .all
    public var searchText = ""
    public private(set) var isLoading = false
    /// True once the first load has finished, whether or not it worked.
    public private(set) var hasLoaded = false
    /// The last failure of a load or an action. The view shows it until dismissed.
    public var errorMessage: String?
    public private(set) var installState: InstallState = .idle
    /// Bundle identifiers of apps with an action in flight.
    public private(set) var busyBundleIDs: Set<String> = []
    @ObservationIgnored private var refreshID = 0

    public init(session: any DeviceSession) {
        self.session = session
    }

    public var isAndroid: Bool { session.device.platform == .android }
    public var isSupported: Bool { session.capabilities.contains(.apps) }
    public var canDownloadAppData: Bool { session.capabilities.contains(.appData) }
    public var isInstalling: Bool {
        if case .installing = installState { return true }
        return false
    }

    /// File extensions accepted by this device's platform.
    public var allowedInstallExtensions: Set<String> {
        isAndroid ? ["apk"] : ["app", "ipa"]
    }

    public func isInstallable(_ url: URL) -> Bool {
        url.isFileURL && allowedInstallExtensions.contains(url.pathExtension.lowercased())
    }
    /// The last app data package downloaded for each bundle identifier, for Show in Finder.
    public private(set) var lastDownloads: [String: URL] = [:]

    /// Whether the App Data Container items apply to `app`: only apps installed for development
    /// let their data be downloaded and replaced.
    public func hasAppDataContainer(_ app: AppInfo) -> Bool {
        canDownloadAppData && app.isDeveloperApp
    }

    func canClearData(_ app: AppInfo) -> Bool {
        !app.isSystemApp && (session.androidUtilities != nil || (session.simulatorUtilities != nil && app.isDeveloperApp))
    }

    /// The installed app stays in place. A simulator replaces only its private container.
    func clearData(_ app: AppInfo) async -> String? {
        guard canClearData(app), !busyBundleIDs.contains(app.bundleID) else { return nil }
        var result: String?
        await perform(on: app) { session in
            result = try await session.utility("clear_app", bundleID: app.bundleID)
        }
        return result
    }

    // MARK: User defaults

    /// The session as one that can read and change an app's preferences, or nil when it cannot.
    private var preferencesSession: (any AppActionsSession)? {
        guard let session = session as? any AppActionsSession, session.appActions.contains(.userDefaults) else { return nil }
        return session
    }

    /// Whether the User Defaults item applies to `app`. System apps are left out: their
    /// preferences are not something to edit.
    public func canEditUserDefaults(_ app: AppInfo) -> Bool {
        preferencesSession != nil && !app.isSystemApp
    }

    /// The model for the User Defaults sheet of `app`; nil when the device cannot do it.
    public func userDefaultsModel(for app: AppInfo) -> UserDefaultsModel? {
        guard canEditUserDefaults(app), let session = preferencesSession else { return nil }
        return UserDefaultsModel(app: app, session: session)
    }

    /// Where the file chooser for Replace… starts: the folder of the last download for `app`.
    public func replaceStartDirectory(for app: AppInfo) -> URL? {
        lastDownloads[app.bundleID]?.deletingLastPathComponent()
    }

    // MARK: Icons

    /// The icons loaded so far, by bundle identifier. Apps without one aren't in it.
    public private(set) var icons: [String: NSImage] = [:]

    /// The most icon requests in flight at once.
    public static let maxConcurrentIconLoads = 4

    /// The version each bundle identifier's icon was last requested for, loaded or in flight.
    @ObservationIgnored private var iconRequests: [String: String?] = [:]
    @ObservationIgnored private var runningIconLoads = 0
    @ObservationIgnored private var iconWaiters: [CheckedContinuation<Void, Never>] = []

    /// The apps the filter and the search text let through.
    public var visibleApps: [AppInfo] {
        let query = searchText.trimmingCharacters(in: .whitespacesAndNewlines)
        let platform = session.device.platform
        return apps.filter { app in
            guard filter.includes(app, platform: platform) else { return false }
            guard !query.isEmpty else { return true }
            return app.name.localizedStandardContains(query) || app.bundleID.localizedStandardContains(query)
                || (app.version?.localizedStandardContains(query) ?? false)
        }
    }

    // MARK: Loading

    public func refresh() async {
        guard isSupported else { return }
        refreshID += 1
        let id = refreshID
        isLoading = true
        defer {
            if id == refreshID {
                isLoading = false
                hasLoaded = true
            }
        }
        do {
            let installed = try await session.installedApps()
            if id == refreshID { apps = installed.sorted(by: Self.byName) }
        } catch is CancellationError {
        } catch {
            if id == refreshID { errorMessage = describe(error) }
        }
    }

    // MARK: Actions

    public func launch(_ app: AppInfo) async {
        await perform(on: app) { session in
            _ = try await session.launchApp(bundleID: app.bundleID, options: AppLaunchOptions())
        }
    }

    public func terminate(_ app: AppInfo) async {
        await perform(on: app) { try await $0.terminateApp(bundleID: app.bundleID) }
    }

    /// Removes the app and its data. System apps are never removed.
    public func uninstall(_ app: AppInfo) async {
        guard !app.isSystemApp else {
            errorMessage = "\(app.name) is part of the system and can’t be removed."
            return
        }
        await perform(on: app) { try await $0.uninstallApp(bundleID: app.bundleID) }
    }

    /// Copies the app's data container into `directory`. Returns the `.xcappdata` package, or
    /// nil when it failed (the error is in `errorMessage`).
    @discardableResult
    public func downloadAppData(_ app: AppInfo, to directory: URL) async -> URL? {
        var result: URL?
        await perform(on: app) { session in
            result = try await session.downloadAppData(bundleID: app.bundleID, to: directory)
        }
        if let result { lastDownloads[app.bundleID] = result }
        return result
    }

    /// Replaces the app's data container with the `.xcappdata` package at `url`. Returns whether
    /// it worked (otherwise the error is in `errorMessage`).
    @discardableResult
    public func replaceAppData(_ app: AppInfo, with url: URL) async -> Bool {
        guard url.pathExtension.lowercased() == "xcappdata" else {
            errorMessage = "\(url.lastPathComponent) isn’t an app data package. Choose an .xcappdata file."
            return false
        }
        guard app.isDeveloperApp else {
            errorMessage = "\(app.name) wasn’t installed for development, so its data can’t be replaced."
            return false
        }
        var replaced = false
        let accessing = url.startAccessingSecurityScopedResource()
        defer { if accessing { url.stopAccessingSecurityScopedResource() } }
        await perform(on: app) { session in
            try await session.replaceAppData(bundleID: app.bundleID, with: url)
            replaced = true
        }
        return replaced
    }

    public static func isInstallable(_ url: URL) -> Bool {
        installableExtensions.contains(url.pathExtension.lowercased())
    }

    /// Installs the `.app`, `.ipa` or `.apk` at `url`, then reloads the list. Returns whether it worked.
    @discardableResult
    public func install(from url: URL) async -> Bool {
        await install(from: [url])
    }

    /// Installs the selected files in order and reloads the list, including after a partial
    /// install. Stops at the first failure and reports it in `installState`.
    @discardableResult
    public func install(from urls: [URL]) async -> Bool {
        guard isSupported, !isInstalling, !urls.isEmpty else { return false }
        if let url = urls.first(where: { !isInstallable($0) }) {
            let expected = isAndroid ? "an .apk" : "an .app or .ipa"
            installState = .failed("\(url.lastPathComponent) isn’t an app. Choose \(expected) file.")
            return false
        }
        for (index, url) in urls.enumerated() {
            installState = .installing(url.lastPathComponent)
            do {
                let accessing = url.startAccessingSecurityScopedResource()
                defer { if accessing { url.stopAccessingSecurityScopedResource() } }
                try await session.installApp(at: url)
            } catch {
                if index > 0 { await refresh() }
                installState = .failed("Couldn’t install \(url.lastPathComponent): \(describe(error))")
                return false
            }
        }
        await refresh()
        installState = .idle
        return true
    }

    public func dismissInstallError() {
        if case .failed = installState { installState = .idle }
    }

    // MARK: Icons

    /// Loads the app's icon unless it already has one for this version. A failure or an app
    /// without an icon leaves the placeholder, and never sets `errorMessage`. Call it when a row
    /// appears; at most `maxConcurrentIconLoads` loads run at once.
    public func loadIcon(for app: AppInfo) async {
        let id = app.bundleID
        if let requested = iconRequests[id], requested == app.version { return }
        iconRequests[id] = .some(app.version)
        await acquireIconSlot()
        defer { releaseIconSlot() }

        func superseded() -> Bool { iconRequests[id].map { $0 != app.version } ?? true }
        guard !Task.isCancelled, !superseded() else {
            if !superseded() { iconRequests[id] = nil }
            return
        }
        let session = session
        var data: Data?
        do {
            data = try await session.appIcon(bundleID: id)
        } catch is CancellationError {
            if !superseded() { iconRequests[id] = nil }
            return
        } catch {
            data = nil
        }
        guard !superseded() else { return }
        if let data, let image = NSImage(data: data), image.isValid {
            icons[id] = image
        } else {
            icons[id] = nil
        }
    }

    private func acquireIconSlot() async {
        if runningIconLoads < Self.maxConcurrentIconLoads {
            runningIconLoads += 1
            return
        }
        await withCheckedContinuation { iconWaiters.append($0) }
    }

    private func releaseIconSlot() {
        if iconWaiters.isEmpty {
            runningIconLoads -= 1
        } else {
            iconWaiters.removeFirst().resume()
        }
    }

    // MARK: Private

    private func perform(on app: AppInfo, _ action: (any DeviceSession) async throws -> Void) async {
        busyBundleIDs.insert(app.bundleID)
        defer { busyBundleIDs.remove(app.bundleID) }
        do {
            try await action(session)
        } catch {
            errorMessage = describe(error)
        }
        await refresh()
    }

    private static func byName(_ lhs: AppInfo, _ rhs: AppInfo) -> Bool {
        switch lhs.name.localizedStandardCompare(rhs.name) {
        case .orderedAscending: true
        case .orderedDescending: false
        case .orderedSame: lhs.bundleID < rhs.bundleID
        }
    }
}
