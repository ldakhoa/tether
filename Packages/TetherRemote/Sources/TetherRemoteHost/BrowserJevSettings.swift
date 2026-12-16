#if os(macOS)
import Foundation

/// Adds host operations only to the paired browser's tool list. An MCP caller
/// cannot authorize its own requests through the general settings tools.
public struct BrowserJevSettings: RemoteAppLogRunner, RemoteFlowRunner, RemoteAppInstaller {
    public typealias Runner = RemoteAppLogRunner & RemoteFlowRunner & RemoteAppInstaller
    private let base: any Runner
    private let keys: JevAPIKeyStore
    private let read: @MainActor @Sendable () -> String?
    private let write: @MainActor @Sendable (String) throws -> Void
    private static let get = "get_jev_settings"
    private static let set = "set_jev_settings"
    private static let key = "set_jev_api_key"

    public init(
        _ base: any Runner,
        keys: JevAPIKeyStore,
        read: @escaping @MainActor @Sendable () -> String?,
        write: @escaping @MainActor @Sendable (String) throws -> Void
    ) {
        self.base = base
        self.keys = keys
        self.read = read
        self.write = write
    }

    public static func validBundleID(_ value: String?) -> String? {
        guard let id = value?.trimmingCharacters(in: .whitespacesAndNewlines),
              !id.lowercased().hasPrefix("com.apple."),
              id.wholeMatch(of: /[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*/) != nil else { return nil }
        return id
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

    private struct Status: Encodable {
        let bundleId: String
        let hasKey: Bool?
        let keychain: Bool
    }

    /// Serialize changes with the Mac switch. Require the old ID so a stale tab
    /// cannot silently switch to a different app or undo another browser's choice.
    @MainActor
    private func settings(_ call: RemoteToolCall) async throws -> RemoteToolOutput {
        try Task.checkCancellation()
        guard call.deviceID.isEmpty,
              let arguments = try? JSONDecoder().decode([String: String].self, from: Data(call.argumentsJSON.utf8))
        else { throw RemoteToolRefusal("Invalid Jev settings request.") }
        let current = read() ?? ""
        if call.tool == Self.set {
            guard arguments.count == 2, let id = arguments["bundleId"], let expected = arguments["expected"],
                  id.isEmpty || Self.validBundleID(id) == id else {
                throw RemoteToolRefusal("Enter a single non-system app bundle ID.")
            }
            guard expected == current else {
                throw RemoteToolRefusal("Jev settings changed on the host. Review the current app and try again.")
            }
            guard current.isEmpty || id.isEmpty || current == id else {
                throw RemoteToolRefusal("Turn off Jev before changing apps.")
            }
            if current != id { try write(id) }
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
        let data = try JSONEncoder().encode(Status(bundleId: read() ?? "", hasKey: hasKey, keychain: keys.persistent))
        return RemoteToolOutput(text: String(decoding: data, as: UTF8.self))
    }
}
#endif
