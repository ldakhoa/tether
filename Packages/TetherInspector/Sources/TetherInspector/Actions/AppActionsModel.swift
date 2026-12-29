import AppKit
import Foundation
import Observation
import TetherCore

/// State and actions behind the App Actions tab: push notifications, deep links, permissions,
/// the status bar, relaunching in another language or time zone, and resetting the keychain.
@Observable @MainActor
public final class AppActionsModel {
    /// One card's action, for its running, failed and done state.
    public enum Action: Hashable, Sendable, CaseIterable {
        case push, deepLink, permission, statusBar, relaunch, keychain
    }

    /// Where an action is: running, failed with a message, or done with a short confirmation.
    public enum Status: Equatable, Sendable {
        case running
        case succeeded(String)
        case failed(String)
    }

    public let session: any DeviceSession
    public let store: any AppActionsStore
    /// The session as an `AppActionsSession`, when it is one.
    public let actionsSession: (any AppActionsSession)?
    /// The time for confirmations. Tests replace it.
    @ObservationIgnored public var now: () -> Date = { Date() }

    public init(session: any DeviceSession, store: any AppActionsStore) {
        self.session = session
        self.store = store
        self.actionsSession = session as? any AppActionsSession
        let remembered = store.actions(for: session.device.id) ?? RememberedAppActions()
        targetBundleID = remembered.targetBundleID
        language = remembered.launchOverrides.language ?? ""
        locale = remembered.launchOverrides.locale ?? ""
        timeZone = remembered.launchOverrides.timeZone ?? ""
        savedPayloads = store.savedPayloads()
        savedLinks = store.savedLinks()
    }

    /// What each action last did. An action that has not run has no entry.
    public private(set) var statuses: [Action: Status] = [:]

    public func status(of action: Action) -> Status? { statuses[action] }
    public func isRunning(_ action: Action) -> Bool { statuses[action] == .running }

    /// Forgets a failure or a confirmation.
    public func dismissStatus(of action: Action) {
        if statuses[action] != .running { statuses[action] = nil }
    }

    // MARK: Support

    public var isAndroid: Bool { session.device.platform == .android }

    /// The actions this session's device can do.
    public var kinds: AppActionKinds { actionsSession?.appActions ?? [] }

    public func supports(_ kind: AppActionKinds) -> Bool { kinds.isSuperset(of: kind) }

    public var canListApps: Bool { session.capabilities.contains(.apps) }
    public var canOpenURLs: Bool { session.capabilities.contains(.openURL) }

    /// Only cards supported on the current device are shown; unavailable cards are hidden.
    public var showsPushCard: Bool { unsupportedReason(for: .push) == nil }
    public var showsDeepLinkCard: Bool { unsupportedReason(for: .deepLink) == nil }
    public var showsPermissionsCard: Bool { unsupportedReason(for: .permission) == nil }
    public var showsStatusBarCard: Bool { unsupportedReason(for: .statusBar) == nil }
    public var showsRelaunchCard: Bool { unsupportedReason(for: .relaunch) == nil }
    public var showsCameraCard: Bool { CameraFeedModel(session: session).unsupportedReason == nil }
    public var showsKeychainCard: Bool { unsupportedReason(for: .keychain) == nil }

    /// Target App is shown whenever at least one app-targeted card is visible.
    public var showsTargetAppCard: Bool {
        canListApps && (showsPushCard || showsPermissionsCard || showsRelaunchCard || showsCameraCard)
    }

    public var hasVisibleCards: Bool {
        showsTargetAppCard || showsPushCard || showsDeepLinkCard || showsPermissionsCard
            || showsStatusBarCard || showsRelaunchCard || showsCameraCard || showsKeychainCard
    }

    /// Android System UI Demo Mode has no carrier-name override; Apple status bars do.
    public var supportsStatusBarCarrier: Bool { !isAndroid }

    /// Android per-app locales (`cmd locale set-app-locales`) override language/locale, not time zone.
    public var supportsTimeZoneOverride: Bool { !isAndroid }

    /// Runtime permissions offered in the Permissions card for this platform.
    public var availablePrivacyServices: [PrivacyService] {
        PrivacyService.cases(for: session.device.platform)
    }

    /// The sentence a card shows when its action cannot be used on this device, or nil when it can.
    public func unsupportedReason(for action: Action) -> String? {
        let simulatorOnly = session.device.kind == .physical
        let phrase = session.device.kindPhrase
        switch action {
        case .push:
            guard !supports(.pushNotifications) else { return nil }
            return simulatorOnly ? "Push notifications can be sent to simulators only."
                : "Tether can’t send push notifications to \(phrase)."
        case .permission:
            guard !supports(.permissions) else { return nil }
            return simulatorOnly ? "Permissions can be changed on simulators only."
                : "Tether can’t change app permissions on \(phrase)."
        case .statusBar:
            guard !supports(.statusBar) else { return nil }
            return simulatorOnly ? "The status bar can be changed on simulators only."
                : "Tether can’t change the status bar of \(phrase)."
        case .keychain:
            guard !supports(.keychainReset) else { return nil }
            return simulatorOnly ? "The keychain can be reset on simulators only."
                : "Tether can’t reset the keychain of \(phrase)."
        case .deepLink:
            return canOpenURLs ? nil : "Tether can’t open links on \(phrase)."
        case .relaunch:
            return canListApps ? nil : "Tether can’t launch apps on \(phrase)."
        }
    }

    // MARK: Loading

    public private(set) var hasLoaded = false

    /// Loads the apps and picks the target, then reads the status bar.
    public func refresh() async {
        defer { hasLoaded = true }
        await loadApps()
        await loadStatusBar()
    }

    // MARK: Target app

    /// Every installed app: developer apps first, then the rest, each group by name.
    public private(set) var apps: [AppInfo] = []
    public private(set) var icons: [String: NSImage] = [:]
    /// Why the apps could not be listed, shown in the target card.
    public private(set) var appsError: String?
    /// The app push, permissions and relaunch act on.
    public private(set) var targetBundleID: String?

    public var targetApp: AppInfo? {
        guard let targetBundleID else { return nil }
        return apps.first { $0.bundleID == targetBundleID }
    }

    public func loadApps() async {
        guard canListApps else { return }
        do {
            let installed = try await session.installedApps()
            apps = installed.sorted { lhs, rhs in
                if lhs.isDeveloperApp != rhs.isDeveloperApp { return lhs.isDeveloperApp }
                return lhs.name.localizedStandardCompare(rhs.name) == .orderedAscending
            }
            appsError = nil
        } catch is CancellationError {
            return
        } catch {
            appsError = describe(error)
            return
        }
        if targetApp == nil {
            let foreground = try? await session.foregroundApp()
            targetBundleID = Self.defaultTarget(in: apps, foreground: foreground)?.bundleID
        }
        for app in apps where app.isDeveloperApp || app.bundleID == targetBundleID {
            await loadIcon(for: app)
        }
    }

    /// The foreground app when it is a developer app, otherwise the first developer app by name.
    public nonisolated static func defaultTarget(in apps: [AppInfo], foreground: AppInfo?) -> AppInfo? {
        if let foreground, foreground.isDeveloperApp, apps.contains(where: { $0.bundleID == foreground.bundleID }) {
            return foreground
        }
        return apps.filter(\.isDeveloperApp)
            .min { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }

    public func selectTarget(_ bundleID: String) {
        guard apps.contains(where: { $0.bundleID == bundleID }) else { return }
        targetBundleID = bundleID
        remember()
        if let app = targetApp, icons[bundleID] == nil {
            Task { await loadIcon(for: app) }
        }
    }

    /// Fetches an app's icon once, for a row that has just come into view.
    public func loadIconIfNeeded(for app: AppInfo) {
        guard icons[app.bundleID] == nil, iconRequests.insert(app.bundleID).inserted else { return }
        Task { await loadIcon(for: app) }
    }

    @ObservationIgnored private var iconRequests: Set<String> = []

    private func loadIcon(for app: AppInfo) async {
        guard icons[app.bundleID] == nil,
            let data = try? await session.appIcon(bundleID: app.bundleID),
            let image = NSImage(data: data)
        else { return }
        icons[app.bundleID] = image
    }

    private func remember() {
        store.save(
            RememberedAppActions(targetBundleID: targetBundleID, launchOverrides: launchOverrides),
            for: session.device.id
        )
    }

    // MARK: Push notifications

    public var payloadText = PushPayload.example

    /// What is wrong with the payload as typed, or nil when it can be sent.
    public var payloadProblem: PushPayloadProblem? { PushPayload.problem(in: Data(payloadText.utf8)) }

    public var canSendPush: Bool {
        supports(.pushNotifications) && targetApp != nil && payloadProblem == nil && !isRunning(.push)
    }

    public private(set) var savedPayloads: [SavedPushPayload]

    public func sendPush() async {
        guard canSendPush, let actionsSession, let app = targetApp else { return }
        let payload = Data(payloadText.utf8)
        await run(.push, done: "Sent to \(app.name)") {
            PersonInput.shared.note(actionsSession.device.id)
            try await actionsSession.sendPushNotification(payload, to: app.bundleID)
        }
    }

    /// Saves the payload as typed under `name`, replacing one saved with the same name.
    public func savePayload(named name: String) {
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else { return }
        savedPayloads.removeAll { $0.name == name }
        savedPayloads.append(SavedPushPayload(name: name, json: payloadText))
        savedPayloads.sort { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        store.savePayloads(savedPayloads)
    }

    public func loadPayload(_ payload: SavedPushPayload) {
        useTargetNamed(in: payload.json)
        payloadText = payload.json
    }

    public func deletePayload(_ payload: SavedPushPayload) {
        savedPayloads.removeAll { $0.name == payload.name }
        store.savePayloads(savedPayloads)
    }

    /// The extensions a payload file may have.
    public static let payloadExtensions: Set<String> = ["json", "apns"]

    /// Puts the payload in the file at `url` in the editor. When the file names an installed app
    /// under `PushPayload.targetBundleKey`, that app becomes the target.
    public func openPayloadFile(at url: URL) {
        guard Self.payloadExtensions.contains(url.pathExtension.lowercased()) else {
            statuses[.push] = .failed("\(url.lastPathComponent) isn’t a payload file. Choose a .json or .apns file.")
            return
        }
        let accessing = url.startAccessingSecurityScopedResource()
        defer { if accessing { url.stopAccessingSecurityScopedResource() } }
        do {
            let data = try Data(contentsOf: url)
            guard let text = String(data: data, encoding: .utf8) else {
                statuses[.push] = .failed("\(url.lastPathComponent) isn’t a text file.")
                return
            }
            payloadText = text
            useTargetNamed(in: text)
            if statuses[.push] != .running { statuses[.push] = nil }
        } catch {
            statuses[.push] = .failed(describe(error))
        }
    }

    private func useTargetNamed(in json: String) {
        guard let bundleID = PushPayload.targetBundleID(in: Data(json.utf8)),
            apps.contains(where: { $0.bundleID == bundleID })
        else { return }
        selectTarget(bundleID)
    }

    // MARK: Deep links

    /// The link as typed; it may hold `{name}` placeholders.
    public var linkText = ""
    /// What is typed for each placeholder, by name.
    public var placeholderValues: [String: String] = [:]
    public private(set) var savedLinks: [SavedDeepLink]

    public var linkPlaceholders: [String] { DeepLinkTemplate.placeholders(in: linkText) }

    /// The link with every placeholder filled in, when it is a URL with a scheme.
    public var resolvedLink: URL? {
        let trimmed = linkText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
            linkPlaceholders.allSatisfy({ !(placeholderValues[$0] ?? "").isEmpty })
        else { return nil }
        let text = DeepLinkTemplate.substitute(trimmed, values: placeholderValues)
        guard let url = URL(string: text), let scheme = url.scheme, !scheme.isEmpty else { return nil }
        return url
    }

    /// Why the link cannot be opened, or nil when it can or nothing is typed yet.
    public var linkProblem: String? {
        let trimmed = linkText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let empty = linkPlaceholders.filter { (placeholderValues[$0] ?? "").isEmpty }
        if !empty.isEmpty {
            return "Fill in " + empty.map { "{\($0)}" }.formatted(.list(type: .and)) + "."
        }
        guard resolvedLink != nil else { return "Enter a URL with a scheme, such as myapp://path." }
        return nil
    }

    public var canOpenLink: Bool { canOpenURLs && resolvedLink != nil && !isRunning(.deepLink) }

    public func openLink() async {
        guard canOpenURLs, let url = resolvedLink, !isRunning(.deepLink) else { return }
        await run(.deepLink, done: "Opened") {
            PersonInput.shared.note(self.session.device.id)
            try await self.session.openURL(url)
        }
    }

    /// Saves the link as typed, placeholders and all, replacing one with the same name.
    public func saveLink(named name: String) {
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let url = linkText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty, !url.isEmpty else { return }
        savedLinks.removeAll { $0.name == name }
        savedLinks.append(SavedDeepLink(name: name, url: url))
        savedLinks.sort { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        store.saveLinks(savedLinks)
    }

    /// Puts the saved link in the field.
    public func useLink(_ link: SavedDeepLink) {
        linkText = link.url
    }

    /// Puts the saved link in the field and opens it when every placeholder has a value.
    public func openSavedLink(_ link: SavedDeepLink) async {
        useLink(link)
        guard resolvedLink != nil else { return }
        await openLink()
    }

    public func deleteLink(_ link: SavedDeepLink) {
        savedLinks.removeAll { $0.name == link.name }
        store.saveLinks(savedLinks)
    }

    // MARK: Permissions

    public var privacyService: PrivacyService = .location
    public private(set) var permissionEntries: [AppPermissionEntry]?
    public private(set) var permissionReadError: String?
    private var permissionReadID: UUID?

    public func loadPermissions() async {
        permissionEntries = nil
        permissionReadError = nil
        guard !isAndroid, supports(.permissions), let actionsSession, let bundleID = targetBundleID else { return }
        let requestID = UUID()
        permissionReadID = requestID
        do {
            let snapshot = try await actionsSession.listPermissions(for: bundleID)
            guard permissionReadID == requestID, targetBundleID == bundleID, !Task.isCancelled else { return }
            permissionEntries = snapshot.entries
        } catch is CancellationError {
        } catch {
            guard permissionReadID == requestID, targetBundleID == bundleID, !Task.isCancelled else { return }
            permissionReadError = describe(error)
        }
    }

    public var canChangePermission: Bool { supports(.permissions) && targetApp != nil && !isRunning(.permission) }

    public func changePermission(_ change: PermissionChange) async {
        guard canChangePermission, let actionsSession, let app = targetApp else { return }
        let service = privacyService
        let label = service.title(for: session.device.platform)
        await run(.permission, done: "\(change.pastTense) \(label) for \(app.name)") {
            // Changing a permission ends the app if it runs.
            PersonInput.shared.note(actionsSession.device.id)
            try await actionsSession.changePermission(change, of: service, for: app.bundleID)
        }
        await loadPermissions()
    }

    // MARK: Status bar

    public var statusBarFields = StatusBarFields()

    public var canApplyStatusBar: Bool {
        supports(.statusBar) && statusBarFields.problem == nil && !isRunning(.statusBar)
    }

    /// Fills the fields with what the status bar is overridden with now.
    public func loadStatusBar() async {
        guard supports(.statusBar), let actionsSession else { return }
        do {
            statusBarFields = StatusBarFields(try await actionsSession.statusBarOverride())
        } catch is CancellationError {
        } catch {
            statuses[.statusBar] = .failed(describe(error))
        }
    }

    /// Fills the fields with Apple's screenshot status bar and applies it.
    public func applyCleanStatusBar() async {
        statusBarFields = StatusBarFields(.clean)
        await applyStatusBar()
    }

    /// Applies exactly what the fields show.
    public func applyStatusBar() async {
        guard canApplyStatusBar, let actionsSession, let override = statusBarFields.override else { return }
        await run(.statusBar, done: "Applied") {
            try await actionsSession.setStatusBarOverride(override.isEmpty ? nil : override)
        }
    }

    /// Removes every override, so the status bar shows the real values.
    public func resetStatusBar() async {
        guard supports(.statusBar), let actionsSession, !isRunning(.statusBar) else { return }
        await run(.statusBar, done: "Reset") {
            try await actionsSession.setStatusBarOverride(nil)
        }
        if case .succeeded = statuses[.statusBar] { statusBarFields = StatusBarFields() }
    }

    // MARK: Relaunch

    /// A language tag, e.g. "fr"; empty keeps the device's.
    public var language = ""
    /// A locale identifier, e.g. "fr_FR"; empty keeps the device's.
    public var locale = ""
    /// A time zone identifier as typed; empty keeps the device's.
    public var timeZone = ""

    /// The curated choice the language and region match, if any.
    public var localeChoice: LocaleChoice? {
        LocaleChoice.common.first { $0.language == language && $0.locale == locale }
    }

    public func useLocale(_ choice: LocaleChoice?) {
        language = choice?.language ?? ""
        locale = choice?.locale ?? ""
    }

    public var timeZoneProblem: String? {
        let trimmed = timeZone.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, CommonTimeZones.identifier(matching: trimmed) == nil else { return nil }
        return "“\(trimmed)” isn’t a time zone. Use a name such as Europe/Paris."
    }

    public var launchOverrides: LaunchOverrides {
        let zone = supportsTimeZoneOverride ? CommonTimeZones.identifier(matching: timeZone) : nil
        func value(_ text: String) -> String? {
            let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? nil : trimmed
        }
        return LaunchOverrides(language: value(language), locale: value(locale), timeZone: zone)
    }

    public var canRelaunch: Bool {
        canListApps && targetApp != nil && (!supportsTimeZoneOverride || timeZoneProblem == nil) && !isRunning(.relaunch)
    }

    public func relaunch() async {
        guard canRelaunch, let app = targetApp else { return }
        let overrides = launchOverrides
        remember()
        await run(.relaunch, done: "Relaunched \(app.name)") {
            PersonInput.shared.note(self.session.device.id)
            _ = try await self.session.launchApp(bundleID: app.bundleID, options: overrides.relaunchOptions)
        }
    }

    // MARK: Keychain

    public var canResetKeychain: Bool { supports(.keychainReset) && !isRunning(.keychain) }

    public func resetKeychain() async {
        guard canResetKeychain, let actionsSession else { return }
        await run(.keychain, done: "Keychain reset") {
            try await actionsSession.resetKeychain()
        }
    }

    // MARK: Running

    private func run(_ action: Action, done message: String, _ work: () async throws -> Void) async {
        statuses[action] = .running
        do {
            try await work()
            let time = now().formatted(date: .omitted, time: .shortened)
            statuses[action] = .succeeded("\(message) · \(time)")
        } catch {
            statuses[action] = .failed(describe(error))
        }
    }
}
