#if os(macOS)
import Foundation
import Synchronization

/// Network capture for paired browsers: the person's second consent, and the captures browsers
/// started.
///
/// The `network_*` tools are offered to a browser only while the person allows network capture
/// in the browser, apart from the debugging tools as a whole, because what they record shows
/// credentials as the device's apps sent them. The core makes the same check
/// (`tether_core::tools::remote`), from `RemoteToolCall.allowsNetworkCapture`.
///
/// A capture a browser starts belongs to that paired browser until it is stopped. When the
/// browser's last connection closes and it does not come back within `grace` (a reload or a
/// short drop comes back), the capture is stopped, so a closed tab does not leave a device's
/// traffic recorded. A capture that was already running when the browser asked, such as one
/// started on the Mac, is never the browser's and is never stopped this way.
///
/// On a Mac that keeps device sessions, a capture belongs to the session that started it as well.
/// When that session ends, before anyone else gets the device, the capture is stopped if it still
/// runs, which puts the device's network settings back (`endCapture`). What it recorded stays, for
/// the person at the Mac; a person in a browser sees only the requests recorded since their own
/// session had the device to itself (`RemoteToolCall.networkSince`), whoever started the capture, so the next holder
/// cannot read them. A capture is known to have stopped when the browser stops it or a reply shows
/// it off; one stopped at the Mac and started again before either is taken for the session's.
final class BrowserNetworkCapture: Sendable {
    /// Network tools have this prefix in the core's catalog.
    static func isNetworkTool(_ name: String) -> Bool { name.hasPrefix("network_") }

    static let turnedOff =
        "Network capture in the browser is turned off on the Mac (Settings > Remote > Allow Network Capture in the Browser)."

    private struct State {
        var allowed = false
        var refusal = BrowserNetworkCapture.turnedOff
        var grace: Duration = .seconds(60)
        /// Device id to the paired browser that started its capture.
        var owners: [String: Owner] = [:]
        /// Waits that end in stopping a gone browser's captures, by client id.
        var releases: [String: Task<Void, Never>] = [:]
    }

    private struct Owner {
        let id = UUID()
        let clientID: String
        /// The device session the capture was started in, on a Mac that keeps sessions.
        let session: UUID?
    }

    private let state = Mutex(State())

    var allowed: Bool {
        get { state.withLock { $0.allowed } }
        set { state.withLock { $0.allowed = newValue } }
    }

    /// What a browser is told while capture is not allowed.
    var refusal: String {
        get { state.withLock { $0.refusal } }
        set { state.withLock { $0.refusal = newValue } }
    }

    var grace: Duration {
        get { state.withLock { $0.grace } }
        set { state.withLock { $0.grace = newValue } }
    }

    /// The devices whose capture `clientID` started and has not stopped. For tests.
    func devices(startedBy clientID: String) -> [String] {
        state.withLock { $0.owners.filter { $0.value.clientID == clientID }.map(\.key).sorted() }
    }

    /// Runs one browser call: refuses a network tool while capture is not allowed, and notes
    /// which browser, and which device session, started or stopped a capture.
    func run(_ call: RemoteToolCall, deviceSession: UUID? = nil, on runner: any RemoteToolRunner) async throws -> RemoteToolOutput {
        guard Self.isNetworkTool(call.tool) else { return try await runner.call(call) }
        guard allowed else { throw RemoteToolRefusal(refusal, code: .unsupported) }
        var call = call
        call.allowsNetworkCapture = true
        // A reply says nothing about a capture that another call started while this one ran.
        let ownerBefore = state.withLock { $0.owners[call.deviceID]?.id }
        var wasCapturing: Bool?
        if call.tool == "network_start" {
            // Only a capture this call turns on is the browser's to have stopped later.
            var status = call
            status.tool = "network_status"
            status.argumentsJSON = #"{"format":"json"}"#
            wasCapturing = (try? await runner.call(status)).flatMap(Self.isCapturing)
        }
        let output: RemoteToolOutput
        do {
            output = try await runner.call(call)
        } catch {
            // A start withdrawn with its session, or given up on, can still have turned capture
            // on as it went: if it is on now, it is the session's to stop.
            if call.tool == "network_start", wasCapturing == false, deviceSession != nil {
                var status = call
                status.tool = "network_status"
                status.argumentsJSON = #"{"format":"json"}"#
                if (try? await runner.call(status)).flatMap(Self.isCapturing) == true {
                    state.withLock { $0.owners[call.deviceID] = Owner(clientID: call.clientID, session: deviceSession) }
                }
            }
            throw error
        }
        guard !output.isError else { return output }
        state.withLock { state in
            switch call.tool {
            case "network_start" where wasCapturing == false:
                state.owners[call.deviceID] = Owner(clientID: call.clientID, session: deviceSession)
            case _ where state.owners[call.deviceID]?.id != ownerBefore:
                break
            case "network_stop":
                state.owners[call.deviceID] = nil
            case "network_status" where Self.isCapturing(output) == false,
                 "network_requests" where Self.isCapturing(output) == false:
                // It stopped some other way: a capture started later is not the browser's.
                state.owners[call.deviceID] = nil
            default:
                break
            }
        }
        return output
    }

    /// Whether the device session `session` started the capture running on `deviceID`.
    func isCapturing(_ deviceID: String, for session: UUID) -> Bool {
        state.withLock { $0.owners[deviceID]?.session == session }
    }

    /// Stops the capture the device session `session` started on `deviceID`, once the session
    /// has ended, if it still runs: that puts the device's network settings back. What it recorded
    /// stays. Does nothing when the capture already stopped another way. `clientID` and `name` are
    /// the browser's that started it, for the activity list. Throws when the capture still runs
    /// after the stop, or the device cannot say.
    func endCapture(
        on deviceID: String, of session: UUID, clientID: String, name: String, runner: any RemoteToolRunner
    ) async throws {
        let ours = state.withLock { state in
            guard state.owners[deviceID]?.session == session else { return false }
            state.owners[deviceID] = nil
            return true
        }
        guard ours else { return }
        func call(_ tool: String, _ argumentsJSON: String = "{}") async throws -> RemoteToolOutput {
            let output = try await runner.call(RemoteToolCall(
                clientID: clientID, clientName: name, deviceID: deviceID, tool: tool, argumentsJSON: argumentsJSON,
                allowsNetworkCapture: true
            ))
            if output.isError { throw RemoteToolRefusal(output.text) }
            return output
        }
        func capturing() async throws -> Bool {
            Self.isCapturing(try await call("network_status", #"{"format":"json"}"#)) != false
        }
        guard try await capturing() else { return }
        _ = try? await call("network_stop")
        if try await capturing() { throw RemoteToolRefusal("The network capture still runs.") }
    }

    /// `capturing` from `network_status` with `"format": "json"`, or nil if it is not there.
    static func isCapturing(_ output: RemoteToolOutput) -> Bool? {
        guard !output.isError,
              let object = try? JSONSerialization.jsonObject(with: Data(output.text.utf8)) as? [String: Any]
        else { return nil }
        return object["capturing"] as? Bool
    }

    /// The paired browser connected again: its captures carry on.
    func clientReturned(_ clientID: String) {
        state.withLock { $0.releases.removeValue(forKey: clientID) }?.cancel()
    }

    /// The paired browser's last connection closed: stops its captures after `grace` unless it
    /// comes back first.
    func clientLeft(
        _ clientID: String, name: String, runner: any RemoteToolRunner, log: @escaping @Sendable (String) -> Void
    ) {
        state.withLock { state in
            guard state.owners.values.contains(where: { $0.clientID == clientID }) else { return }
            let grace = state.grace
            state.releases[clientID]?.cancel()
            state.releases[clientID] = Task { [weak self] in
                try? await Task.sleep(for: grace)
                guard !Task.isCancelled, let self else { return }
                let devices = self.state.withLock { state -> [String] in
                    // A return just before the wait ended cancelled it under the same lock.
                    guard state.releases[clientID] != nil else { return [] }
                    state.releases[clientID] = nil
                    let devices = state.owners.filter { $0.value.clientID == clientID }.map(\.key)
                    for device in devices { state.owners[device] = nil }
                    return devices
                }
                for device in devices {
                    await Self.stop(device, clientID: clientID, name: name, runner: runner, log: log)
                }
            }
        }
    }

    /// Stops every capture a browser started, now: capture or the tools were turned off.
    func stopAll(
        runner: any RemoteToolRunner, clientName: @escaping @Sendable (String) -> String,
        log: @escaping @Sendable (String) -> Void
    ) {
        let owners = state.withLock { state -> [String: String] in
            for release in state.releases.values { release.cancel() }
            state.releases.removeAll()
            defer { state.owners.removeAll() }
            return state.owners.mapValues(\.clientID)
        }
        guard !owners.isEmpty else { return }
        Task {
            for (device, clientID) in owners {
                await Self.stop(device, clientID: clientID, name: clientName(clientID), runner: runner, log: log)
            }
        }
    }

    private static func stop(
        _ device: String, clientID: String, name: String, runner: any RemoteToolRunner,
        log: @Sendable (String) -> Void
    ) async {
        let call = RemoteToolCall(
            clientID: clientID, clientName: name, deviceID: device, tool: "network_stop", argumentsJSON: "{}",
            allowsNetworkCapture: true
        )
        do {
            let output = try await runner.call(call)
            log("network capture a browser started was stopped\(output.isError ? " with an error: \(output.text)" : "")")
        } catch {
            log("network capture a browser started could not be stopped: \(error.localizedDescription)")
        }
    }
}
#endif
