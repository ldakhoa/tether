#if os(macOS)
import Foundation
import TetherCore
import TetherNetworkFilter
import TetherRemoteKit

actor BrowserSimulatorNetwork {
    static let tool = "simulator_network"
    /// Listed beside `tool` when this Mac can also tell the app under test that it is offline:
    /// `{"offline":true,"app":"<bundle id>"}` restarts that app with the offline notice.
    static let appCapability = "simulator_network_app"

    /// The app on one simulator that was restarted with the offline notice. Revoking the hold
    /// or the permission brings the app back online, so it is never left offline.
    private final class Notice: Sendable {
        let id = UUID()
        let app: String
        let notice: any OfflineNoticeSimulation
        let access: SessionAccessGrant
        let tools: SessionAccessGrant
        let session: any DeviceSession

        init(app: String, notice: any OfflineNoticeSimulation, access: SessionAccessGrant, tools: SessionAccessGrant,
             session: any DeviceSession) {
            self.app = app
            self.notice = notice
            self.access = access
            self.tools = tools
            self.session = session
            access.whenRevoked(id) { notice.clearOfflineNotice() }
            tools.whenRevoked(id) { notice.clearOfflineNotice() }
        }

        deinit {
            access.removeHandler(id)
            tools.removeHandler(id)
            notice.clearOfflineNotice()
        }
    }

    private final class Lease: Sendable {
        let id = UUID()
        let channel: any FilterChannel
        let access: SessionAccessGrant
        let tools: SessionAccessGrant
        let session: any DeviceSession

        init(channel: any FilterChannel, access: SessionAccessGrant, tools: SessionAccessGrant, session: any DeviceSession) {
            self.channel = channel
            self.access = access
            self.tools = tools
            self.session = session
            access.whenRevoked(id) { channel.close() }
            tools.whenRevoked(id) { channel.close() }
        }

        var valid: Bool { access.isValid && tools.isValid && !session.remoteAccessEnded }

        deinit {
            access.removeHandler(id)
            tools.removeHandler(id)
            channel.close()
        }
    }

    private let connect: @Sendable () -> (any FilterChannel)?
    private let renewal: Duration
    private var leases: [UUID: Lease] = [:]
    private var renewals: [UUID: Task<Void, Never>] = [:]
    private var pending: Set<UUID> = []
    private var notices: [UUID: Notice] = [:]
    private let acknowledgement: Duration
    private let noticeOf: @Sendable (any DeviceSession) -> (any OfflineNoticeSimulation)?

    init(renewal: Duration = .seconds(3), acknowledgement: Duration = .seconds(3),
         connect: @escaping @Sendable () -> (any FilterChannel)? = { SystemFilterChannel() },
         notice: @escaping @Sendable (any DeviceSession) -> (any OfflineNoticeSimulation)? = { $0 as? any OfflineNoticeSimulation }) {
        self.renewal = renewal
        self.acknowledgement = acknowledgement
        self.noticeOf = notice
        self.connect = connect
    }

    /// The operation and, for `{"offline":true|false,"app":"<bundle id>"}`, the app under test to
    /// tell. The app is named only with a state, never to read.
    static func request(_ arguments: String) throws -> (operation: FilterOperation, app: String?) {
        if arguments.utf8.count <= 300, let match = arguments.wholeMatch(
            of: /[ \t\n\r]*\{[ \t\n\r]*"offline"[ \t\n\r]*:[ \t\n\r]*(true|false)[ \t\n\r]*,[ \t\n\r]*"app"[ \t\n\r]*:[ \t\n\r]*"([A-Za-z0-9][A-Za-z0-9.\-]{0,154})"[ \t\n\r]*\}[ \t\n\r]*/
        ) {
            return (match.1 == "true" ? .takeOffline : .bringOnline, String(match.2))
        }
        return (try operation(arguments), nil)
    }

    /// Whether a browser may have an app restarted with the notice. It takes what launching an app
    /// takes: `launch_app` offered, and without a question at the Mac.
    static func mayRestartApps(tools: [RemoteTool], asking: Set<String>) -> Bool {
        tools.contains { $0.name == "launch_app" } && !asking.contains("launch_app")
    }

    /// Refuses to restart an app for a browser that may not launch one. Bringing an app back
    /// online restarts nothing, so it is always possible.
    static func checkMayRestartApp(_ arguments: String, tools: [RemoteTool], asking: Set<String>) throws {
        let request = try request(arguments)
        guard request.app == nil || request.operation != .takeOffline || mayRestartApps(tools: tools, asking: asking) else {
            throw RemoteToolRefusal("This Mac does not let a browser launch apps, so it cannot restart one to tell it that it is offline.")
        }
    }

    static func operation(_ arguments: String) throws -> FilterOperation {
        guard arguments.utf8.count <= 128,
              let match = arguments.wholeMatch(of: /[ \t\n\r]*\{[ \t\n\r]*(?:"offline"[ \t\n\r]*:[ \t\n\r]*(true|false)[ \t\n\r]*)?\}[ \t\n\r]*/) else {
            throw RemoteToolRefusal("Specify only whether to take this simulator offline.")
        }
        guard let offline = match.1 else { return .read }
        return offline == "true" ? .takeOffline : .bringOnline
    }

    func prepareReplay(_ call: RemoteToolCall, session: any DeviceSession, access: SessionAccessGrant,
                       tools: SessionAccessGrant) async throws {
        let device = session.device
        guard device.kind == .simulator, device.platform == .iOS || device.platform == .iPadOS,
              device.id.rawValue == call.deviceID, device.state == .booted, let identifier = UUID(uuidString: call.deviceID),
              !session.remoteAccessEnded, access.isValid, tools.isValid, !Task.isCancelled,
              !pending.contains(identifier) else { throw RemoteToolRefusal("Check the simulator network before replay.") }
        if let notice = notices[identifier] {
            guard notice.session === session, notice.access === access, notice.tools === tools else {
                throw RemoteToolRefusal("Another session controls this simulator’s network.")
            }
            _ = removeNotice(identifier)
        }
        guard let lease = leases[identifier] else {
            // The extension may still hold a previous block after a lost reply
            // or channel invalidation. A fresh reader must never adopt or lift it.
            guard let channel = connect() else { throw RemoteToolRefusal("Check the simulator network before replay.") }
            pending.insert(identifier)
            defer { pending.remove(identifier) }
            let reader = Lease(channel: channel, access: access, tools: tools, session: session)
            let report = await reader.channel.request(.read, device: identifier)
            guard reader.valid, !Task.isCancelled, report == .online else {
                throw RemoteToolRefusal("The Mac could not confirm this simulator is online. Check its network before replay.")
            }
            return
        }
        guard lease.session === session, lease.access === access, lease.tools === tools else {
            throw RemoteToolRefusal("Another session controls this simulator’s network.")
        }
        var request = call
        request.tool = Self.tool
        request.argumentsJSON = #"{"offline":false}"#
        let output = try await run(request, session: session, access: access, tools: tools)
        guard output.text == #"{"offline":false}"# else { throw RemoteToolRefusal("This simulator is still offline.") }
    }

    func run(_ call: RemoteToolCall, session: any DeviceSession, access: SessionAccessGrant,
             tools: SessionAccessGrant) async throws -> RemoteToolOutput {
        let device = session.device
        guard call.tool == Self.tool, device.kind == .simulator, device.platform == .iOS || device.platform == .iPadOS,
              device.state == .booted, device.id.rawValue == call.deviceID, let identifier = UUID(uuidString: call.deviceID),
              !session.remoteAccessEnded, access.isValid, tools.isValid, !Task.isCancelled else {
            throw RemoteToolRefusal("Network control needs the current holder of a running iPhone or iPad simulator.")
        }
        let (operation, app) = try Self.request(call.argumentsJSON)
        guard pending.insert(identifier).inserted else {
            throw RemoteToolRefusal("A network change is already in progress. Check again.", code: .busy)
        }
        defer { pending.remove(identifier) }
        await renewals[identifier]?.value
        guard access.isValid, tools.isValid, !Task.isCancelled, !session.remoteAccessEnded else {
            throw RemoteToolRefusal("The session ended before the network change started.")
        }
        if let existing = notices[identifier], existing.session !== session || existing.access !== access || existing.tools !== tools {
            _ = removeNotice(identifier)
        }
        if let app {
            return try await tellApp(app, offline: operation == .takeOffline, identifier: identifier,
                                     session: session, access: access, tools: tools)
        }
        if operation == .read, let notice = notices[identifier] {
            // The app under test is offline: say so, and how, whether or not this Mac has a filter.
            var scope = "app"
            if leases[identifier] != nil {
                let device = try await filter(.read, identifier: identifier, session: session, access: access, tools: tools)
                if device.text == #"{"offline":true}"# { scope = "device" }
            }
            // Asked again rather than remembered: the app may have ended, or been launched since
            // without the notice.
            let confirmation = await notice.notice.setOfflineNotice(offline: true, timeout: acknowledgement)
            guard access.isValid, tools.isValid, notices[identifier] === notice else {
                throw RemoteToolRefusal("The network changed while it was read. Check again.")
            }
            if confirmation == nil, !notice.notice.offlineNoticeAppRuns() {
                _ = removeNotice(identifier)
                if scope == "app" {
                    return RemoteToolOutput(text: Self.appAnswer(offline: false, scope: nil, app: nil, confirmation: nil))
                }
            }
            return RemoteToolOutput(text: Self.appAnswer(offline: true, scope: scope, app: notice.app, confirmation: confirmation))
        }
        if operation == .bringOnline, let notice = notices[identifier], leases[identifier] == nil {
            // Only the app is offline, so no filter is needed to bring it back.
            _ = try await tellApp(notice.app, offline: false, identifier: identifier, session: session, access: access, tools: tools)
            return RemoteToolOutput(text: #"{"offline":false}"#)
        }
        let output = try await filter(operation, identifier: identifier, session: session, access: access, tools: tools)
        if output.text == #"{"offline":false}"#, let notice = removeNotice(identifier) {
            // Bringing the simulator online brings the told app online too.
            _ = await notice.notice.setOfflineNotice(offline: false, timeout: acknowledgement)
        }
        return output
    }

    /// The answer about the app under test: `appTold` is true only when every group the guide
    /// promises works in the app, and `appParts` names the groups that do.
    static func appAnswer(offline: Bool, scope: String?, app: String?, confirmation: OfflineNoticeConfirmation?) -> String {
        var fields = [#""offline":\#(offline)"#]
        if let scope { fields.append(#""scope":"\#(scope)""#) }
        if let app { fields.append(#""app":"\#(app)""#) }
        fields.append(#""appTold":\#(confirmation?.told ?? false)"#)
        let parts = (confirmation?.parts ?? []).sorted().map { #""\#($0.rawValue)""# }
        fields.append(#""appParts":[\#(parts.joined(separator: ","))]"#)
        return "{" + fields.joined(separator: ",") + "}"
    }

    private func removeNotice(_ identifier: UUID) -> Notice? {
        notices.removeValue(forKey: identifier)
    }

    /// Restarts `app` with the offline notice when taking it offline, then takes the simulator
    /// offline through the filter where there is one (`device`) or the app alone (`app`).
    private func tellApp(_ app: String, offline: Bool, identifier: UUID, session: any DeviceSession,
                         access: SessionAccessGrant, tools: SessionAccessGrant) async throws -> RemoteToolOutput {
        guard let simulation = noticeOf(session) else {
            throw RemoteToolRefusal("This Mac cannot tell an app that it is offline. Update Tether on the Mac.", code: .unsupported)
        }
        if !offline {
            let notice = removeNotice(identifier)
            let confirmation = await notice?.notice.setOfflineNotice(offline: false, timeout: acknowledgement)
            if leases[identifier] != nil {
                let device = try await filter(.bringOnline, identifier: identifier, session: session, access: access, tools: tools)
                guard device.text == #"{"offline":false}"# else { throw RemoteToolRefusal("This simulator is still offline.") }
            } else if let channel = connect() {
                // A filter may still block the simulator for someone else, or for a host that ended.
                let reader = Lease(channel: channel, access: access, tools: tools, session: session)
                if case .refused(let sentence) = Self.filterAvailability(read: await reader.channel.request(.read, device: identifier)) {
                    throw RemoteToolRefusal(sentence)
                }
            }
            return RemoteToolOutput(text: Self.appAnswer(offline: false, scope: nil, app: nil, confirmation: confirmation))
        }
        let notice = Notice(app: app, notice: simulation, access: access, tools: tools, session: session)
        _ = removeNotice(identifier)
        do {
            try await simulation.launchAppWithOfflineNotice(bundleID: app)
        } catch {
            throw RemoteToolRefusal("The app could not be restarted to tell it that it is offline. Check that it is installed. Nothing was taken offline.")
        }
        guard notice.access.isValid, notice.tools.isValid, !session.remoteAccessEnded, !Task.isCancelled else {
            throw RemoteToolRefusal("The session ended before the network change started.")
        }
        notices[identifier] = notice
        let scope: String
        do {
            let device = try await filterIfAvailable(identifier: identifier, session: session, access: access, tools: tools)
            scope = device ? "device" : "app"
        } catch {
            // The app was restarted but stays online: the notice goes with this hold's attempt.
            if notices[identifier] === notice { _ = removeNotice(identifier) }
            throw error
        }
        let confirmation = await simulation.setOfflineNotice(offline: true, timeout: acknowledgement)
        guard notice.access.isValid, notice.tools.isValid, notices[identifier] === notice, !Task.isCancelled else {
            _ = removeNotice(identifier)
            throw RemoteToolRefusal("The session ended before the network change was confirmed.")
        }
        if confirmation?.told != true && scope == "app" {
            _ = removeNotice(identifier)
            _ = await simulation.setOfflineNotice(offline: false, timeout: acknowledgement)
            throw RemoteToolRefusal("The app was not told, and this Mac has no network filter for the simulator. Nothing was taken offline.")
        }
        return RemoteToolOutput(text: Self.appAnswer(offline: true, scope: scope, app: app, confirmation: confirmation))
    }

    /// The filter taking the simulator offline: true when it did, false when this Mac has no
    /// filter. The state is read first: a read with no answer means there is no filter. Once the
    /// read worked, a change with no answer is refused and its channel closed, since the
    /// simulator may or may not be offline. Refuses what it refuses for the simulator alone,
    /// such as another session.
    private func filterIfAvailable(identifier: UUID, session: any DeviceSession, access: SessionAccessGrant,
                                   tools: SessionAccessGrant) async throws -> Bool {
        if let existing = leases[identifier], existing.valid, existing.session === session,
           existing.access === access, existing.tools === tools {
            let output = try await filter(.takeOffline, identifier: identifier, session: session, access: access, tools: tools)
            return output.text == #"{"offline":true}"#
        }
        guard let channel = connect() else { return false }
        let lease = Lease(channel: channel, access: access, tools: tools, session: session)
        let read = await lease.channel.request(.read, device: identifier)
        guard lease.valid, !Task.isCancelled else {
            throw RemoteToolRefusal("The session ended before the network change was confirmed.")
        }
        switch Self.filterAvailability(read: read) {
        case .none:
            return false
        case .refused(let sentence):
            throw RemoteToolRefusal(sentence)
        case .usable:
            break
        }
        let report = await lease.channel.request(.takeOffline, device: identifier)
        guard lease.valid, !Task.isCancelled else {
            throw RemoteToolRefusal("The session ended before the network change was confirmed.")
        }
        guard report == .offline else {
            // Closing the channel lifts whatever the filter may have applied.
            lease.channel.close()
            throw RemoteToolRefusal(report == .occupied
                ? "Another session controls this simulator’s network. Check again when it ends."
                : "The Mac could not confirm that the simulator went offline. Nothing was taken offline.")
        }
        leases[identifier] = lease
        monitor(identifier, leaseID: lease.id)
        return true
    }

    enum FilterAvailability: Equatable {
        /// No filter answered, or one that cannot be used: the app alone goes offline.
        case none
        /// The filter answered that the simulator is online and can be taken offline.
        case usable
        case refused(String)
    }

    /// What a first read of the filter says about using it, by the typed answer, never its text.
    static func filterAvailability(read: FilterReport) -> FilterAvailability {
        switch read {
        case .online: .usable
        case .unavailable, .ready, .incompatible: .none
        case .offline, .occupied: .refused("Another session controls this simulator’s network. Check again when it ends.")
        case .unidentified: .refused("The Mac could not identify this simulator’s processes. Restart the simulator and try again.")
        }
    }

    private func filter(_ operation: FilterOperation, identifier: UUID, session: any DeviceSession,
                        access: SessionAccessGrant, tools: SessionAccessGrant) async throws -> RemoteToolOutput {
        if let existing = leases[identifier], !existing.valid || existing.session !== session || existing.access !== access || existing.tools !== tools {
            existing.channel.close()
            leases[identifier] = nil
        }
        let lease: Lease
        if let existing = leases[identifier] {
            lease = existing
        } else {
            guard let channel = connect() else {
                throw RemoteToolRefusal("Simulator network control needs a signed Tether host and the approved Tether Network filter.")
            }
            lease = Lease(channel: channel, access: access, tools: tools, session: session)
        }
        let report = await lease.channel.request(operation, device: identifier)
        guard lease.valid, !Task.isCancelled else {
            leases[identifier] = nil
            throw RemoteToolRefusal("The session ended before the network change was confirmed.")
        }
        if report != .offline { leases[identifier] = nil }
        switch report {
        case .offline:
            if leases[identifier] == nil {
                leases[identifier] = lease
                monitor(identifier, leaseID: lease.id)
            }
            return RemoteToolOutput(text: #"{"offline":true}"#)
        case .online:
            return RemoteToolOutput(text: #"{"offline":false}"#)
        case .occupied:
            throw RemoteToolRefusal("Another session controls this simulator’s network. Check again when it ends.")
        case .unidentified:
            throw RemoteToolRefusal("The Mac could not identify this simulator’s processes. Restart the simulator and try again.")
        case .incompatible:
            throw RemoteToolRefusal("Update Tether Network and the Tether host to matching versions.")
        case .ready, .unavailable:
            throw RemoteToolRefusal("The Mac could not confirm the network state. Check that Tether Network is approved and enabled.")
        }
    }

    private func monitor(_ device: UUID, leaseID: UUID) {
        Task { [weak self, renewal] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: renewal) } catch { return }
                guard await self?.renew(device, leaseID: leaseID) == true else { return }
            }
        }
    }

    private func renew(_ device: UUID, leaseID: UUID) async -> Bool {
        guard let lease = leases[device], lease.id == leaseID else { return false }
        if pending.contains(device) { return true }
        guard lease.valid else {
            leases[device] = nil
            return false
        }
        let check = Task {
            let report = await lease.channel.request(.renew, device: device)
            if report != .offline || !lease.valid {
                lease.channel.close()
                leases[device] = nil
            }
        }
        renewals[device] = check
        await check.value
        renewals[device] = nil
        return leases[device] === lease
    }
}
#endif
