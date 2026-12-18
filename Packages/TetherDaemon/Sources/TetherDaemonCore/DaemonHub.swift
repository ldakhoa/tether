import Foundation
import TetherHubLink

/// Reports a fleet hub link at the terminal (or as JSON Lines): joining once, each loss of the
/// link once rather than every retry, each refusal once per reason, and who paired a browser
/// through the hub. Never a token or a pairing code.
enum DaemonHub {
    static let consent = "Every member of the hub can pair a browser with this Mac without anyone here approving."

    /// What the joining line says about the real devices connected to this Mac.
    static func realDevicesSentence(_ offered: Bool) -> String {
        offered
            ? "Real iPhones, iPads and Android devices connected to this Mac are offered to the hub's members."
            : "Real iPhones, iPads and Android devices connected to this Mac are left out; --real-devices offers them to the hub's members."
    }

    static func report(
        _ link: HubLink, awake: DaemonStayAwake.Kind, realDevices: Bool, output: DaemonOutput
    ) -> Task<Void, Never> {
        let statuses = link.statusUpdates()
        let events = link.events()
        let hub = link.hub
        return Task {
            await withTaskGroup(of: Void.self) { group in
                group.addTask {
                    var reporter = StatusReporter(hub: hub, awake: awake, realDevices: realDevices)
                    for await status in statuses {
                        guard let (event, message, fields) = reporter.next(status) else { continue }
                        output.emit(event, message, fields: fields)
                    }
                }
                group.addTask {
                    for await event in events {
                        switch event {
                        case .pairingStarted(let requester):
                            output.emit(
                                "hub_pairing", "\(requester) is pairing a browser with this Mac through the fleet hub.",
                                fields: ["hub": hub, "requester": requester]
                            )
                        case .pairingRefused(let requester, let reason):
                            output.emit(
                                "hub_pairing_refused", "\(requester) asked to pair a browser through the fleet hub and was told: \(reason)",
                                fields: ["hub": hub, "requester": requester, "reason": reason]
                            )
                        }
                    }
                }
            }
        }
    }

    /// Turns the link's states into the lines worth printing.
    struct StatusReporter {
        let hub: String
        let awake: DaemonStayAwake.Kind
        let realDevices: Bool
        private var joinedOnce = false
        private var reportedLoss = false
        private var reportedRefusal: String?
        private var reportedFailure: String?
        private var announcedJoining = false

        init(hub: String, awake: DaemonStayAwake.Kind = .macAndDisplay, realDevices: Bool = false) {
            self.hub = hub
            self.awake = awake
            self.realDevices = realDevices
        }

        mutating func next(_ status: HubLinkStatus) -> (String, String, [String: String])? {
            switch status {
            case .waitingForPage:
                return nil
            case .connecting:
                guard !announcedJoining else { return nil }
                announcedJoining = true
                return ("hub_connecting", "Joining the fleet hub at \(hub)… \(awake.sentence) \(DaemonHub.realDevicesSentence(realDevices))", [
                    "hub": hub, "display_sleeps": awake == .macOnly ? "true" : "false",
                    "real_devices": realDevices ? "offered" : "left_out",
                ])
            case .connected(let hostID, let hostName):
                reportedLoss = false
                reportedRefusal = nil
                reportedFailure = nil
                let again = joinedOnce
                joinedOnce = true
                let message = again
                    ? "Joined the fleet hub at \(hub) again, as \(hostName)."
                    : "Joined the fleet hub at \(hub) as \(hostName). \(DaemonHub.consent)"
                return ("hub_connected", message, ["hub": hub, "host_id": hostID, "host_name": hostName])
            case .disconnected(let reason, let retryIn):
                guard !reportedLoss else { return nil }
                reportedLoss = true
                let verb = joinedOnce ? "Lost" : "Cannot reach"
                return ("hub_reconnecting", "\(verb) the fleet hub at \(hub): \(reason) Trying again.", [
                    "hub": hub, "reason": reason, "retry_in_seconds": seconds(retryIn),
                ])
            case .refused(let reason, let retryIn):
                guard reportedRefusal != reason else { return nil }
                reportedRefusal = reason
                reportedLoss = true
                // The connector waits about five minutes, jittered, before it asks again.
                return ("hub_refused", "The fleet hub at \(hub) refused this Mac: \(reason) Tether asks the hub again every few minutes. Stop tether serve if this Mac should leave the fleet, or restart it once that is fixed.", [
                    "hub": hub, "reason": reason, "retry_in_seconds": seconds(retryIn),
                ])
            case .failed(let reason):
                guard reportedFailure != reason else { return nil }
                reportedFailure = reason
                return ("hub_failed", "Cannot join the fleet hub at \(hub): \(reason)", ["hub": hub, "reason": reason])
            case .stopped:
                return joinedOnce ? ("hub_stopped", "Left the fleet hub at \(hub).", ["hub": hub]) : nil
            }
        }

        private func seconds(_ duration: Duration) -> String {
            String(Int(Double(duration.components.seconds) + Double(duration.components.attoseconds) / 1e18 + 0.5))
        }
    }
}
