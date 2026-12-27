#if os(macOS)
import Foundation
import TetherCore

/// Adds host operations only to the paired browser's tool list. An MCP caller
/// cannot authorize its own requests through the general settings tools.
public struct BrowserJevSettings: RemoteAppLogRunner, RemoteFlowRunner, RemoteAppInstaller, RemoteRecordingLookup {
    public typealias Runner = RemoteAppLogRunner & RemoteFlowRunner & RemoteAppInstaller
    private let base: any Runner
    private let keys: JevAPIKeyStore
    private let read: @MainActor @Sendable () -> JevScope
    private let write: @MainActor @Sendable (Bool) throws -> Void
    private static let get = "get_jev_settings"
    private static let set = "set_jev_settings"
    private static let key = "set_jev_api_key"

    public init(
        _ base: any Runner,
        keys: JevAPIKeyStore,
        read: @escaping @MainActor @Sendable () -> JevScope,
        write: @escaping @MainActor @Sendable (Bool) throws -> Void
    ) {
        self.base = base
        self.keys = keys
        self.read = read
        self.write = write
    }

    // The browser can enable all apps or turn Jev off. A legacy grant is
    // read-only and remains scoped until the user makes an explicit choice.
    @MainActor private var scope: String {
        switch read() {
        case .off: "off"
        case .allApps: "all"
        case .app(let id): "app:" + id
        }
    }

    public func tools() async -> [RemoteTool] {
        await base.tools() + [
            RemoteTool(name: Self.get, title: "Read Jev settings"),
            RemoteTool(name: Self.set, title: "Change Jev settings"),
            RemoteTool(name: Self.key, title: "Save or remove the Jev API key"),
        ]
    }

    public func hostTools() async -> Set<String> {
        await base.hostTools().union([Self.get, Self.set, Self.key])
    }

    public func askingTools() async -> Set<String> { await base.askingTools() }
    public var managesDevices: Bool { base.managesDevices }

    public func validateLogDevice(_ deviceID: String) async throws {
        try await base.validateLogDevice(deviceID)
    }

    public func replay(_ call: RemoteToolCall, permitted: @escaping @Sendable () -> Bool) async throws -> String {
        try await base.replay(call, permitted: permitted)
    }

    public func installUploadedApp(clientID: String, clientName: String, deviceID: String, file: URL) async throws {
        try await base.installUploadedApp(clientID: clientID, clientName: clientName, deviceID: deviceID, file: file)
    }

    public func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        guard [Self.get, Self.set, Self.key].contains(call.tool) else { return try await base.call(call) }
        return try await settings(call)
    }

    public func runningRecording(on deviceID: String) async throws -> URL? {
        guard let lookup = base as? any RemoteRecordingLookup else {
            throw RemoteToolRefusal("This runner cannot tell which recording runs.")
        }
        return try await lookup.runningRecording(on: deviceID)
    }

    private struct Status: Encodable {
        let scope: String
        let hasKey: Bool?
        let keychain: Bool
    }

    /// Reject writes from a tab that still shows the previous setting.
    @MainActor
    private func settings(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        try Task.checkCancellation()
        guard call.deviceID.isEmpty,
              let arguments = try? JSONDecoder().decode([String: String].self, from: Data(call.argumentsJSON.utf8))
        else { throw RemoteToolRefusal("Invalid Jev settings request.") }
        if call.tool == Self.set {
            guard arguments.count == 2, let next = arguments["scope"], next == "all" || next == "off",
                  let expected = arguments["expected"] else {
                throw RemoteToolRefusal("Choose whether to use Jev in all apps.")
            }
            guard expected == scope else {
                throw RemoteToolRefusal("Jev settings changed on the host. Review the new setting and try again.")
            }
            if next != expected { try write(next == "all") }
        } else if call.tool == Self.key {
            if arguments == ["action": "remove"] {
                try await keys.remove()
            } else if arguments.count == 2, arguments["action"] == "save", let key = arguments["apiKey"] {
                try await keys.save(key)
            } else {
                throw RemoteToolRefusal("Choose save or remove for the OpenCode API key.")
            }
        } else if !arguments.isEmpty {
            throw RemoteToolRefusal("Reading Jev settings takes no arguments.")
        }
        // A locked Keychain must not prevent the browser from revoking permission.
        let hasKey = try? await keys.hasKey()
        let data = try JSONEncoder().encode(Status(scope: scope, hasKey: hasKey, keychain: keys.persistent))
        return RemoteToolOutput(text: String(decoding: data, as: UTF8.self))
    }
}
#endif
