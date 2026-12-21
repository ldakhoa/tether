import Foundation
import TetherAgent
import TetherRemoteHost

/// The `run_goal` switch on the browser page of `tether serve`, as two tools only the paired
/// browser's list has: `get_run_goal_settings` and `set_run_goal_settings`.
///
/// Agents cannot change the setting: the core refuses `run_goal` to `set_tether_setting`, and these
/// two tools are not MCP tools. They exist only in the list the host gives a browser that paired
/// with it, and pairing is the browser's authorization, as for its other settings. Like Jev's
/// switch (`BrowserJevSettings`), a change names the value the page showed, so a tab that still
/// shows an older value cannot undo a newer change.
///
/// What a call answers, as JSON: `enabled`; `changeable`, false with `reason` under `--demo`;
/// the core's `title` and `description`; and `sources`, one per agent: `key`, `title`, `ready`,
/// and `problem` when its program is missing or the overrides file cannot be read.
struct BrowserRunGoalSettings: RemoteAppLogRunner, RemoteFlowRunner, RemoteAppInstaller, RemoteRecordingLookup {
    typealias Runner = RemoteAppLogRunner & RemoteFlowRunner & RemoteAppInstaller
    static let get = "get_run_goal_settings"
    static let set = "set_run_goal_settings"
    /// What the page says under the disabled switch with `--demo`.
    static let demoReason = "Off in the demo: its devices are pictures."

    private let base: any Runner
    private let refusal: String?
    private let read: @Sendable () -> Bool
    private let write: @Sendable (Bool) throws -> Void
    private let sources: @Sendable () -> [RunGoalSource]

    /// - Parameters:
    ///   - refusal: why the switch cannot change (`--demo`), or nil.
    ///   - read: whether the running server offers `run_goal` now.
    ///   - write: turns it on or off in the running server and keeps the choice.
    ///   - sources: how each agent's goals would run now; it looks for the programs.
    init(
        _ base: any Runner, refusal: String?,
        read: @escaping @Sendable () -> Bool,
        write: @escaping @Sendable (Bool) throws -> Void,
        sources: @escaping @Sendable () -> [RunGoalSource]
    ) {
        self.base = base
        self.refusal = refusal
        self.read = read
        self.write = write
        self.sources = sources
    }

    func tools() async -> [RemoteTool] {
        await base.tools() + [
            RemoteTool(name: Self.get, title: "Read the goals setting"),
            RemoteTool(name: Self.set, title: "Turn goals on or off"),
        ]
    }

    func hostTools() async -> Set<String> { await base.hostTools().union([Self.get, Self.set]) }

    func askingTools() async -> Set<String> { await base.askingTools() }

    func validateLogDevice(_ deviceID: String) async throws { try await base.validateLogDevice(deviceID) }

    func replay(_ call: RemoteToolCall, permitted: @escaping @Sendable () -> Bool) async throws -> String {
        try await base.replay(call, permitted: permitted)
    }

    func installUploadedApp(clientID: String, clientName: String, deviceID: String, file: URL) async throws {
        try await base.installUploadedApp(clientID: clientID, clientName: clientName, deviceID: deviceID, file: file)
    }

    func runningRecording(on deviceID: String) async throws -> URL? {
        guard let lookup = base as? any RemoteRecordingLookup else {
            throw RemoteToolRefusal("This runner cannot tell which recording runs.")
        }
        return try await lookup.runningRecording(on: deviceID)
    }

    func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        guard call.tool == Self.get || call.tool == Self.set else { return try await base.call(call) }
        try Task.checkCancellation()
        guard call.deviceID.isEmpty, let data = call.argumentsJSON.data(using: .utf8),
              let arguments = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { throw RemoteToolRefusal("Invalid goals settings request.") }
        if call.tool == Self.set {
            guard arguments.count == 2, let next = arguments["enabled"] as? Bool,
                  let expected = arguments["expected"] as? Bool else {
                throw RemoteToolRefusal("Choose whether to offer run_goal to agents.")
            }
            if let refusal { throw RemoteToolRefusal(refusal) }
            guard expected == read() else {
                throw RemoteToolRefusal("The goals setting changed on the host. Review it and try again.")
            }
            if next != expected { try write(next) }
        } else if !arguments.isEmpty {
            throw RemoteToolRefusal("Reading the goals setting takes no arguments.")
        }
        return RemoteToolOutput(text: try status())
    }

    private struct Source: Encodable {
        let key: String
        let title: String
        let ready: Bool
        let problem: String?
    }

    private struct Status: Encodable {
        let enabled: Bool
        let changeable: Bool
        let reason: String?
        let title: String
        let description: String
        let sources: [Source]
    }

    private func status() throws -> String {
        let status = Status(
            enabled: refusal == nil && read(), changeable: refusal == nil, reason: refusal,
            title: RunGoalSetting.title, description: RunGoalSetting.description,
            // The demo starts nothing and looks for nothing.
            sources: refusal != nil ? [] : sources().map {
                Source(key: $0.id, title: $0.title, ready: $0.problem == nil, problem: $0.problem)
            }
        )
        return String(decoding: try JSONEncoder().encode(status), as: UTF8.self)
    }
}
