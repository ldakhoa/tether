import Foundation
import Synchronization
import TetherCore

/// What `simctl` needs for each app action, as pure functions so they can be tested without a
/// simulator: the arguments, the reading of its output, and the sentences for what went wrong.
enum SimulatorAppActions {
    /// The actions a simulator of `platform` can do. Only iOS and iPadOS simulators are known to do
    /// all of them. The others get none: `simctl push`, `privacy`, `status_bar` and `keychain`
    /// accept any device, but they were not tried on a watchOS, tvOS or visionOS simulator, and
    /// answering "supported" for something that was not seen working would be a guess.
    static func kinds(for platform: DevicePlatform) -> AppActionKinds {
        switch platform {
        case .iOS, .iPadOS: .all
        case .watchOS, .tvOS, .visionOS, .android: []
        }
    }

    // MARK: Push notifications

    /// The bundle identifier to send to, after checking what can be checked without a device:
    /// throws the payload's `PushPayloadProblem`, or says that no app was named.
    static func validatedPushTarget(payload: Data, bundleID: String) throws -> String {
        if let problem = PushPayload.problem(in: payload) { throw problem }
        guard let bundleID = trimmed(bundleID) else {
            throw DeviceError.operationFailed("Say which app gets the notification, by its bundle identifier.")
        }
        return bundleID
    }

    static func pushArguments(udid: String, bundleID: String, payloadFile: URL) -> [String] {
        ["push", udid, bundleID, payloadFile.path]
    }

    /// `bundleID` without surrounding white space, or nil when nothing is left.
    static func trimmed(_ bundleID: String?) -> String? {
        guard let text = bundleID?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return nil }
        return text
    }

    // MARK: Permissions

    /// The `simctl privacy` arguments, or the sentence that says why they cannot be built:
    /// `simctl` wants an app for grant and revoke, and only reset works for every app at once.
    static func privacyArguments(
        udid: String, change: PermissionChange, service: PrivacyService, bundleID: String?, deviceName: String
    ) throws -> [String] {
        let bundleID = trimmed(bundleID)
        if bundleID == nil, change != .reset {
            throw DeviceError.operationFailed(
                "To \(change.rawValue) access to \(service.rawValue), say which app by its bundle identifier. Only reset works for every app on \(deviceName) at once.")
        }
        return ["privacy", udid, change.rawValue, service.rawValue] + (bundleID.map { [$0] } ?? [])
    }

    // MARK: Status bar

    /// The flags of `simctl status_bar override`, one for each field `override` sets, or nil when
    /// it sets none and the status bar should only be cleared. An empty carrier name is passed as an
    /// empty argument, which is how `simctl` is told "no name".
    static func overrideFlags(for override: StatusBarOverride?) -> [String]? {
        guard let override = override?.clamped(), !override.isEmpty else { return nil }
        var flags: [String] = []
        if let time = override.time { flags += ["--time", time] }
        if let dataNetwork = override.dataNetwork { flags += ["--dataNetwork", dataNetwork.rawValue] }
        if let wifiMode = override.wifiMode { flags += ["--wifiMode", wifiMode.rawValue] }
        if let wifiBars = override.wifiBars { flags += ["--wifiBars", String(wifiBars)] }
        if let cellularMode = override.cellularMode { flags += ["--cellularMode", cellularMode.rawValue] }
        if let cellularBars = override.cellularBars { flags += ["--cellularBars", String(cellularBars)] }
        if let operatorName = override.operatorName { flags += ["--operatorName", operatorName] }
        if let batteryState = override.batteryState { flags += ["--batteryState", batteryState.rawValue] }
        if let batteryLevel = override.batteryLevel { flags += ["--batteryLevel", String(batteryLevel)] }
        return flags
    }

    /// A plain clock time ("10:00", "9:05") as today's date at that time in `timeZone`, in the
    /// one form of date `simctl` takes: with fractional seconds and the offset from UTC. Nil when
    /// `time` is not hours and minutes.
    static func datedTime(_ time: String, now: Date = Date(), timeZone: TimeZone = .current) -> String? {
        let parts = time.split(separator: ":", omittingEmptySubsequences: false)
        guard parts.count == 2, (1...2).contains(parts[0].count), parts[1].count == 2,
              parts.allSatisfy({ $0.allSatisfy(\.isASCII) && $0.allSatisfy(\.isNumber) }),
              let hour = Int(parts[0]), let minute = Int(parts[1]), hour < 24, minute < 60
        else { return nil }
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        let day = calendar.dateComponents([.year, .month, .day], from: now)
        guard let year = day.year, let month = day.month, let dayOfMonth = day.day else { return nil }
        let offset = timeZone.secondsFromGMT(for: now)
        let offsetMinutes = abs(offset) / 60
        return String(
            format: "%04d-%02d-%02dT%02d:%02d:00.000%@%02d:%02d",
            year, month, dayOfMonth, hour, minute, offset < 0 ? "-" : "+", offsetMinutes / 60, offsetMinutes % 60)
    }

    /// `override` with its clock time as a full date, to try once when `simctl` refused the plain
    /// time with `summary`. Nil when the refusal was about something else, or the time is not
    /// hours and minutes. The device then shows the time its own way, so 22:00 reads 10:00 on a
    /// 12-hour clock.
    static func datedRetry(
        of override: StatusBarOverride, refusedWith summary: String, now: Date = Date(), timeZone: TimeZone = .current
    ) -> StatusBarOverride? {
        guard summary.localizedCaseInsensitiveContains("date/time"), let time = override.clamped().time,
              let dated = datedTime(time, now: now, timeZone: timeZone)
        else { return nil }
        var retry = override
        retry.time = dated
        return retry
    }

    /// What to tell the person when `simctl` refused the status bar override. It rejects the clock
    /// text in ways its own help does not say: of the plain times tried on iOS 26.3, every one
    /// whose minutes are 00 (10:00, 9:00, 22:00) was refused and so was a date without fractional
    /// seconds, while 9:41, 10:30 and 2007-01-09T09:41:00.000-08:00 were taken. A refused plain
    /// time is tried again as a date (`datedRetry`), so this is for what is left.
    static func statusBarFailure(summary: String, override: StatusBarOverride, deviceName: String) -> String {
        var message = "Could not change the status bar of \(deviceName): \(summary)"
        if let time = override.clamped().time, summary.localizedCaseInsensitiveContains("date/time") {
            message += " The time \"\(time)\" was not accepted. Try another time such as 9:41, or a full date like 2007-01-09T09:41:00.000-08:00."
        }
        return message
    }

    // MARK: Reading what simctl says

    /// What is wrong with a finished `simctl` command, or nil when it worked. `simctl push` can
    /// exit with 0 after printing an error, so the output counts too.
    static func problem(in output: ProcessOutput) -> String? {
        let text = [output.standardError, output.standardOutput].joined(separator: "\n")
        guard !output.succeeded || text.contains(errorMarker) else { return nil }
        return summary(of: text.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    private static let errorMarker = "An error was encountered processing the command"

    /// Whether iOS refused a notification because nobody has allowed the app to show any.
    static func needsNotificationPermission(_ output: ProcessOutput) -> Bool {
        output.standardError.contains("Source is not authorized")
    }

    /// The few lines of `simctl`'s message that say something, without the "(domain=…, code=…)"
    /// header and the "Underlying error" lines, each said once.
    static func summary(of message: String) -> String {
        var seen: [String] = []
        for line in message.split(whereSeparator: \.isNewline) {
            let text = line.trimmingCharacters(in: .whitespaces)
            if text.isEmpty || text.hasPrefix(errorMarker) || text.hasPrefix("Underlying error") { continue }
            if !seen.contains(text) { seen.append(text) }
        }
        guard !seen.isEmpty else { return message.isEmpty ? "simctl reported an error." : message }
        return seen.map { $0.hasSuffix(".") ? $0 : $0 + "." }.joined(separator: " ")
    }
}

// MARK: - Reading the status bar

/// The output of `simctl status_bar <udid> list`, as `simctl` prints it:
///
///     Current Status Bar Overrides:
///     =============================
///     Time: 9:41
///     DataNetworkType: 11
///     WiFi Mode: 3, WiFi Bars: 3
///     Cell Mode: 3, Cell Bars: 4
///     Operator Name:
///     Battery State: 2, Battery Level: 100, Not Charging: 0
///
/// Nothing is printed under the heading while nothing is overridden. A line appears for a group
/// of values as soon as one of them is overridden, and the others of the group show their
/// default, so the list cannot say which of them were set. Observed on iOS 26.3:
///
/// - `--batteryLevel 5` alone lists `Battery State: 2, Battery Level: 5`.
/// - `--cellularBars 1` alone lists `DataNetworkType: 11`, the whole cell group and `Operator Name: Carrier`.
/// - `--dataNetwork 5g` and `--dataNetwork wifi` with `--cellularMode active` both list `DataNetworkType: 11`.
/// - `--operatorName` alone lists nothing.
///
/// So the list says reliably whether anything is overridden, and gives the time, the signal bars
/// and the battery. It cannot tell the data network `wifi` from the default.
struct StatusBarListing: Equatable, Sendable {
    var time: String?
    var dataNetworkCode: Int?
    var wifi: (mode: Int, bars: Int)?
    var cell: (mode: Int, bars: Int)?
    var operatorName: String?
    var battery: (state: Int, level: Int)?

    static func == (lhs: StatusBarListing, rhs: StatusBarListing) -> Bool {
        lhs.time == rhs.time && lhs.dataNetworkCode == rhs.dataNetworkCode
            && lhs.wifi?.mode == rhs.wifi?.mode && lhs.wifi?.bars == rhs.wifi?.bars
            && lhs.cell?.mode == rhs.cell?.mode && lhs.cell?.bars == rhs.cell?.bars
            && lhs.operatorName == rhs.operatorName
            && lhs.battery?.state == rhs.battery?.state && lhs.battery?.level == rhs.battery?.level
    }

    /// True when nothing is overridden.
    var isEmpty: Bool {
        time == nil && dataNetworkCode == nil && wifi == nil && cell == nil && operatorName == nil && battery == nil
    }

    /// Parses the output of `status_bar list`, or nil when it is not in the form above: a missing
    /// heading, or a line this does not know. Then the output cannot be trusted at all.
    init?(parsing output: String) {
        let lines = output.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespaces) }
        guard let heading = lines.firstIndex(of: "Current Status Bar Overrides:") else { return nil }
        for line in lines[(heading + 1)...] {
            if line.isEmpty || line.allSatisfy({ $0 == "=" }) { continue }
            if let value = Self.value(of: "Time:", in: line) {
                time = value
            } else if let value = Self.value(of: "DataNetworkType:", in: line) {
                guard let code = Int(value) else { return nil }
                dataNetworkCode = code
            } else if let value = Self.value(of: "Operator Name:", in: line) {
                operatorName = value
            } else if line.hasPrefix("WiFi Mode:") {
                guard let pair = Self.numbers(in: line, labels: ["WiFi Mode:", "WiFi Bars:"]) else { return nil }
                wifi = (pair[0], pair[1])
            } else if line.hasPrefix("Cell Mode:") {
                guard let pair = Self.numbers(in: line, labels: ["Cell Mode:", "Cell Bars:"]) else { return nil }
                cell = (pair[0], pair[1])
            } else if line.hasPrefix("Battery State:") {
                guard let values = Self.numbers(in: line, labels: ["Battery State:", "Battery Level:", "Not Charging:"]) else { return nil }
                battery = (values[0], values[1])
            } else {
                return nil
            }
        }
    }

    /// The text after `label` when `line` starts with it.
    private static func value(of label: String, in line: String) -> String? {
        guard line.hasPrefix(label) else { return nil }
        return line.dropFirst(label.count).trimmingCharacters(in: .whitespaces)
    }

    /// The whole numbers that follow `labels`, in order, in a line like "WiFi Mode: 3, WiFi Bars: 3".
    private static func numbers(in line: String, labels: [String]) -> [Int]? {
        var rest = Substring(line)
        var result: [Int] = []
        for label in labels {
            guard let range = rest.range(of: label) else { return nil }
            rest = rest[range.upperBound...]
            let digits = rest.drop { $0 == " " }.prefix { $0.isNumber || $0 == "-" }
            guard let number = Int(digits) else { return nil }
            result.append(number)
        }
        return result
    }

    // MARK: As an override

    /// The values the status bar shows, as an override. Values that only fill a group out (the wifi
    /// signal when the data network is cellular, and the carrier name `Carrier`) come back as
    /// they are listed. The data network is the least certain (see the type's note): the code 11
    /// next to a Wi-Fi signal is read as `wifi`, because the code means 5G only by default.
    var override: StatusBarOverride {
        var result = StatusBarOverride()
        result.time = time.flatMap { $0.isEmpty ? nil : $0 }
        result.operatorName = operatorName
        if let wifi {
            result.wifiMode = StatusBarOverride.WiFiMode(listedValue: wifi.mode)
            // A group filled with zeros is what a cellular data network lists for Wi-Fi.
            result.wifiBars = wifi.mode == 0 && wifi.bars == 0 ? nil : wifi.bars
        }
        if let cell {
            result.cellularMode = StatusBarOverride.CellularMode(listedValue: cell.mode)
            result.cellularBars = cell.bars
        }
        if let battery {
            result.batteryState = StatusBarOverride.BatteryState(listedValue: battery.state)
            result.batteryLevel = battery.level
        }
        if let code = dataNetworkCode {
            let wifiShown = (wifi?.mode ?? 0) != 0
            result.dataNetwork = code == 11 && wifiShown ? .wifi : StatusBarOverride.DataNetwork(listedCode: code)
        }
        return result
    }

    /// What to answer when the status bar shows `listing` and this session last set `remembered`:
    /// `remembered`, when the listing is what it would have produced, because it has what a
    /// listing cannot say (which fields were set, the data network, the carrier name); the
    /// listing's own reading when it is not, e.g. another tool changed the status bar since.
    ///
    /// The values compared are those a listing gives faithfully: time, signal and battery. A
    /// time or a battery value that is listed but was never set also counts as a change.
    static func reading(_ listing: StatusBarListing, remembered: StatusBarOverride?) -> StatusBarOverride {
        let listed = listing.override
        guard let remembered = remembered?.clamped(), !remembered.isEmpty else { return listed }
        func agrees<T: Equatable>(_ set: T?, _ shown: T?) -> Bool { set == nil || set == shown }
        let agreesOnValues =
            agrees(remembered.time, listed.time) && agrees(remembered.wifiMode, listed.wifiMode)
            && agrees(remembered.wifiBars, listed.wifiBars) && agrees(remembered.cellularMode, listed.cellularMode)
            && agrees(remembered.cellularBars, listed.cellularBars) && agrees(remembered.batteryState, listed.batteryState)
            && agrees(remembered.batteryLevel, listed.batteryLevel)
        let timeUnexpected = listed.time != nil && remembered.time == nil
        let batteryUnexpected = (listed.batteryState != nil || listed.batteryLevel != nil) && remembered.batteryState == nil && remembered.batteryLevel == nil
        return agreesOnValues && !timeUnexpected && !batteryUnexpected ? remembered : listed
    }
}

extension StatusBarOverride.WiFiMode {
    /// The number `status_bar list` prints. 0 is not a mode that can be set.
    init?(listedValue: Int) {
        switch listedValue {
        case 1: self = .searching
        case 2: self = .failed
        case 3: self = .active
        default: return nil
        }
    }
}

extension StatusBarOverride.CellularMode {
    init?(listedValue: Int) {
        switch listedValue {
        case 0: self = .notSupported
        case 1: self = .searching
        case 2: self = .failed
        case 3: self = .active
        default: return nil
        }
    }
}

extension StatusBarOverride.BatteryState {
    init?(listedValue: Int) {
        switch listedValue {
        case 0: self = .discharging
        case 1: self = .charging
        case 2: self = .charged
        default: return nil
        }
    }
}

extension StatusBarOverride.DataNetwork {
    /// The `DataNetworkType` number `status_bar list` prints. Nil for a number `simctl` has no flag for.
    init?(listedCode: Int) {
        switch listedCode {
        case 0: self = .hide
        case 1: self = .wifi
        case 6: self = .threeG
        case 7: self = .fourG
        case 8: self = .lte
        case 9: self = .lteAdvanced
        case 10: self = .ltePlus
        case 11: self = .fiveG
        case 12: self = .fiveGPlus
        case 13: self = .fiveGUWB
        case 14: self = .fiveGUC
        default: return nil
        }
    }
}

/// What each simulator's status bar was last set to by this process, for as long as that boot
/// lasts. It is the fallback when `status_bar list` cannot be read, and it fills in what the
/// list cannot say (see `StatusBarListing`).
final class SimulatorStatusBarMemory: Sendable {
    static let shared = SimulatorStatusBarMemory()

    private struct Entry: Sendable {
        var bootTime: String?
        var override: StatusBarOverride
    }

    private let entries = Mutex<[String: Entry]>([:])

    func set(_ override: StatusBarOverride?, for udid: String, bootTime: String?) {
        entries.withLock { entries in
            if let override, !override.isEmpty {
                entries[udid] = Entry(bootTime: bootTime, override: override)
            } else {
                entries[udid] = nil
            }
        }
    }

    /// What was last set, unless the simulator has been rebooted since (which clears it).
    func override(for udid: String, bootTime: String?) -> StatusBarOverride? {
        entries.withLock { entries in
            guard let entry = entries[udid], entry.bootTime == bootTime else { return nil }
            return entry.override
        }
    }
}

// MARK: - The session

extension SimulatorSession: AppActionsSession {
    public var appActions: AppActionKinds { SimulatorAppActions.kinds(for: device.platform) }

    /// Sends the payload through `simctl push`, as a remote notification the app receives whether
    /// it is running or not. `simctl` itself says nothing when the app is not installed, so this
    /// looks first.
    public func sendPushNotification(_ payload: Data, to bundleID: String) async throws {
        try require(.pushNotifications, "push notifications")
        let bundleID = try SimulatorAppActions.validatedPushTarget(payload: payload, bundleID: bundleID)
        let udid = device.id.rawValue
        let container = try await simctl.run(["get_app_container", udid, bundleID], timeout: .seconds(30))
        guard container.succeeded else {
            throw DeviceError.operationFailed("\(bundleID) is not installed on \(device.name), so it cannot receive a notification. Install it first.")
        }

        let file = FileManager.default.temporaryDirectory.appending(path: "tether-push-\(UUID().uuidString).json")
        do {
            try payload.write(to: file, options: .atomic)
        } catch {
            throw DeviceError.operationFailed("Could not save the notification to send it: \(error.localizedDescription)")
        }
        defer { try? FileManager.default.removeItem(at: file) }
        let sent = try await simctl.run(
            SimulatorAppActions.pushArguments(udid: udid, bundleID: bundleID, payloadFile: file), timeout: .seconds(60))
        guard let problem = SimulatorAppActions.problem(in: sent) else { return }
        // A held device recognizes the first half of this sentence.
        throw DeviceError.operationFailed(
            SimulatorAppActions.needsNotificationPermission(sent)
                ? "\(bundleID) is not allowed to show notifications on \(device.name). Grant its notifications permission, then send it again."
                : "Could not send the notification to \(bundleID) on \(device.name): \(problem)")
    }

    /// Changes simulator permissions through TCC or `simctl privacy`.
    public func changePermission(_ change: PermissionChange, of service: PrivacyService, for bundleID: String?) async throws {
        try require(.permissions, "changing permissions")
        try checkOpen()
        let arguments = try SimulatorAppActions.privacyArguments(
            udid: device.id.rawValue, change: change, service: service, bundleID: bundleID, deviceName: device.name)
        let bundleID = SimulatorAppActions.trimmed(bundleID)
        switch service {
        case .notificationsCritical:
            try await requirePermissionStore().changeCriticalNotifications(change, for: bundleID)
            return
        case .notifications, .photosLimited, .camera, .speech, .faceID, .userTracking, .homeKit:
            let storageName = switch service {
            case .photosLimited: SimulatorPermissionService.photos.rawValue
            default: service.rawValue
            }
            guard let simulatorService = SimulatorPermissionService(rawValue: storageName) else {
                throw DeviceError.unsupported("changing \(service.rawValue) permissions")
            }
            let simulatorChange: SimulatorPermissionChange = switch change {
            case .grant where service == .photosLimited: .limited
            case .grant: .grant()
            case .revoke: .revoke
            case .reset: .reset
            }
            try await requirePermissionStore().change(simulatorChange, of: simulatorService, for: bundleID)
            return
        default:
            break
        }
        if permissionStore != nil, let simulatorService = SimulatorPermissionService(rawValue: service.rawValue),
            simulatorService.tccService != nil || (simulatorService == .all && change == .reset)
        {
            let simulatorChange: SimulatorPermissionChange = switch change {
            case .grant: .grant()
            case .revoke: .revoke
            case .reset: .reset
            }
            try await requirePermissionStore().change(simulatorChange, of: simulatorService, for: bundleID)
            return
        }
        try await perform(arguments, failure: "Could not \(change.rawValue) access to \(service.rawValue) on \(device.name)")
    }

    /// Changes a simulator permission, including limited access, critical alerts and location levels.
    public func changePermission(
        _ change: SimulatorPermissionChange, for service: SimulatorPermissionService, bundleID: String?
    ) async throws {
        try require(.permissions, "changing permissions")
        try checkOpen()
        try await requirePermissionStore().change(change, of: service, for: bundleID)
    }

    /// Reads saved permissions for an app, or for every app when `bundleID` is nil.
    public func listPermissions(for bundleID: String?) async throws -> AppPermissionsSnapshot {
        try require(.permissions, "listing permissions")
        try checkOpen()
        let snapshot = try await requirePermissionStore().listPermissions(for: bundleID)
        let tcc: [AppPermissionEntry] = snapshot.tcc.compactMap { entry in
            guard let service = PrivacyService(rawValue: entry.service.rawValue) else { return nil }
            let authorization = switch entry.authorization {
            case .granted: "granted"
            case .denied: "denied"
            case .limited: "limited"
            default: "unknown"
            }
            return .init(bundleID: entry.bundleID, service: service, authorization: authorization,
                         authValue: entry.authValue, authVersion: entry.authVersion)
        }
        let notifications: [AppPermissionEntry] = snapshot.notifications.flatMap { entry in
            [.init(bundleID: entry.bundleID, service: .notifications, authorization: entry.allowed ? "granted" : "denied"),
             .init(bundleID: entry.bundleID, service: .notificationsCritical, authorization: entry.critical ? "granted" : "denied")]
        }
        let location = snapshot.location.map {
            AppPermissionEntry(bundleID: $0.bundleID, service: $0.authorization == .always ? .locationAlways : .location,
                               authorization: $0.authorization == .never ? "denied" : "granted")
        }
        return AppPermissionsSnapshot(entries: tcc + notifications + location)
    }

    private var permissionStore: SimulatorPermissionsStore? {
        guard let path = bridgeDevice.info().dataPath, !path.isEmpty else { return nil }
        let guest = SimulatorGuest(simctl: simctl, udid: device.id.rawValue)
        var store = SimulatorPermissionsStore(
            dataPath: URL(filePath: path, directoryHint: .isDirectory), simctl: simctl, udid: guest.udid)
        if device.platform == .iOS || device.platform == .iPadOS {
            store.changeInGuest = { change, apps in
                try await SimulatorUtilityHelper.changeNotificationSettings(change, of: apps, in: guest)
            }
        }
        return store
    }

    private func requirePermissionStore() throws -> SimulatorPermissionsStore {
        guard let permissionStore else {
            throw DeviceError.operationFailed("CoreSimulator did not report a data directory for \(device.name).")
        }
        try refuseLinks(
            "Library/TCC/TCC.db", "Library/BulletinBoard/VersionedSectionInfo.plist", "var/root/Library/Caches/locationd/clients.plist",
            "Library/Caches/locationd/clients.plist", "Library/locationd/clients.plist")
        return permissionStore
    }

    /// Reads `simctl status_bar list`. Its output says whether anything is overridden, and the time,
    /// signal bars and battery. It cannot say which fields were set, or tell the data network
    /// `wifi` from the default (see `StatusBarListing`), so what this session last set is used to
    /// fill that in, as long as the list agrees with it. When the output cannot be parsed, the
    /// answer is that last setting alone (nil when this session has not set one since the boot).
    public func statusBarOverride() async throws -> StatusBarOverride? {
        try require(.statusBar, "status bar overrides")
        let udid = device.id.rawValue
        let remembered = SimulatorStatusBarMemory.shared.override(for: udid, bootTime: bootTime)
        let output = try await perform(["status_bar", udid, "list"], failure: "Could not read the status bar of \(device.name)")
        guard let listing = StatusBarListing(parsing: output.standardOutput) else { return remembered }
        guard !listing.isEmpty else {
            SimulatorStatusBarMemory.shared.set(nil, for: udid, bootTime: bootTime)
            return nil
        }
        return StatusBarListing.reading(listing, remembered: remembered)
    }

    /// Clears every override, then sets those of `override`. `simctl` is picky about the time (see
    /// `SimulatorAppActions.statusBarFailure`): a plain time it refuses is tried once more as
    /// today's date at that time. When it refuses that too, the status bar is left cleared.
    public func setStatusBarOverride(_ override: StatusBarOverride?) async throws {
        try require(.statusBar, "status bar overrides")
        let udid = device.id.rawValue
        let memory = SimulatorStatusBarMemory.shared
        try await perform(["status_bar", udid, "clear"], failure: "Could not clear the status bar of \(device.name)")
        memory.set(nil, for: udid, bootTime: bootTime)
        guard let flags = SimulatorAppActions.overrideFlags(for: override), let override else { return }
        do {
            try await perform(["status_bar", udid, "override"] + flags, failure: "")
        } catch let error as DeviceError {
            guard case .operationFailed(let summary) = error else { throw error }
            let failure = DeviceError.operationFailed(
                SimulatorAppActions.statusBarFailure(summary: summary, override: override, deviceName: device.name))
            guard let retry = SimulatorAppActions.datedRetry(of: override, refusedWith: summary),
                  let retryFlags = SimulatorAppActions.overrideFlags(for: retry)
            else { throw failure }
            do {
                try await perform(["status_bar", udid, "override"] + retryFlags, failure: "")
            } catch is DeviceError {
                throw failure
            }
        }
        memory.set(override.clamped(), for: udid, bootTime: bootTime)
    }

    /// `simctl keychain reset`: every password, key and certificate the apps saved is gone, and
    /// they come back to an empty keychain. Observed on iOS 26.3: it does **not** remove the root
    /// certificates added with `simctl keychain add-root-cert`. That is the trust Tether's network
    /// capture sets up (`setNetworkRoute`), and a certificate stayed trusted by the apps after
    /// the reset, also when the reset ran while an app was running, so a reset cannot break
    /// HTTPS capture. (The certificates live in trustd's own store, not in the keychain.)
    public func resetKeychain() async throws {
        try require(.keychainReset, "resetting the keychain")
        try await perform(["keychain", device.id.rawValue, "reset"], failure: "Could not reset the keychain of \(device.name)")
    }

    // MARK: Helpers

    private func require(_ kind: AppActionKinds, _ name: String) throws {
        guard appActions.contains(kind) else { throw DeviceError.unsupported(name) }
    }

    /// Runs `simctl` and throws `DeviceError.operationFailed` with `failure` and the readable
    /// part of its message when it fails.
    @discardableResult
    private func perform(_ arguments: [String], failure: String) async throws -> ProcessOutput {
        let output = try await simctl.run(arguments, timeout: .seconds(60))
        if let problem = SimulatorAppActions.problem(in: output) {
            throw DeviceError.operationFailed(failure.isEmpty ? problem : "\(failure): \(problem)")
        }
        return output
    }
}
