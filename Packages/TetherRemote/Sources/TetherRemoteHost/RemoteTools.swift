#if os(macOS)
import Foundation
import TetherRemoteKit

/// A tool call a paired client made, as the host passes it to a `RemoteToolRunner`.
public struct RemoteToolCall: Sendable, Hashable {
    /// The paired client's identifier and the name it paired under, for the activity list.
    public var clientID: String
    public var clientName: String
    /// Empty for a tool in `RemoteToolRunner.hostTools()`, which acts on the Mac.
    public var deviceID: String
    /// One of the names `RemoteToolRunner.tools()` listed.
    public var tool: String
    /// A JSON object, at most `RemoteToolLimits.maxArgumentsBytes` long.
    public var argumentsJSON: String
    /// Whether the person allows network capture in the browser now. The host refuses the
    /// `network_*` tools itself while it is off; a runner refuses them too unless this is set.
    public var allowsNetworkCapture: Bool
    /// On a Mac that keeps device sessions, when the caller's session on the device began: the
    /// `network_*` tools then show and count only the requests that started after it, so a
    /// person never reads what the session before theirs recorded. Nil shows everything.
    public var networkSince: Date?

    public init(
        clientID: String, clientName: String, deviceID: String, tool: String, argumentsJSON: String,
        allowsNetworkCapture: Bool = false, networkSince: Date? = nil
    ) {
        self.clientID = clientID
        self.clientName = clientName
        self.deviceID = deviceID
        self.tool = tool
        self.argumentsJSON = argumentsJSON
        self.allowsNetworkCapture = allowsNetworkCapture
        self.networkSince = networkSince
    }
}

/// What a `RemoteToolRunner` produced. `isError`: the tool ran and reports a failure in `text`.
public struct RemoteToolOutput: Sendable, Hashable {
    public var text: String
    public var images: [RemoteToolImage]
    public var isError: Bool

    public init(text: String, images: [RemoteToolImage] = [], isError: Bool = false) {
        self.text = text
        self.images = images
        self.isError = isError
    }
}

/// Why a `RemoteToolRunner` did not run a call; the client is told `message`.
public struct RemoteToolRefusal: Error, LocalizedError, Sendable, Hashable {
    public var code: RemoteErrorCode
    public var message: String

    public init(_ message: String, code: RemoteErrorCode = .failed) {
        self.code = code
        self.message = message
    }

    public var errorDescription: String? { message }
}

/// Runs the debugging tools a paired browser may call: the Mac app's is backed by the same core
/// agents use, and the demo host's answers from canned data.
///
/// The host checks each call against `tools()` and its own limits before passing it on, and caps
/// what comes back; a runner keeps its own list as well, so a call that gets past the host
/// still meets one. Pairing is the authorization and the list is the limit: a call asks the person
/// nothing, unless it is one of `askingTools()`. Installing an uploaded app is not a call: see
/// `RemoteAppInstaller`.
public protocol RemoteToolRunner: Sendable {
    /// The tools a paired client may call, the `network_*` tools included when the runner has
    /// them: the host leaves those out while network capture in the browser is off.
    func tools() async -> [RemoteTool]
    /// The names of the tools in `tools()` that act on the Mac rather than on one device (making a
    /// simulator). A call to one names no device, and the host refuses one that does; a call to any
    /// other tool must name a device.
    func hostTools() async -> Set<String>
    /// The names of the tools in `tools()` whose calls are put to the person at the host, so may
    /// run for `RemoteToolLimits.askingTimeout`.
    func askingTools() async -> Set<String>
    /// Runs one call. Throws `RemoteToolRefusal` (or any error, reported as a failure) when the
    /// call did not run. Cancelled when the call is withdrawn (its device session ended, or the
    /// client lost its access) or takes too long; a client that only goes away stops waiting.
    func call(_ call: RemoteToolCall) async throws -> RemoteToolOutput
}

extension RemoteToolRunner {
    func allowsReplaySettings() async -> Bool {
        let required: Set<String> = ["get_device_settings", "set_device_setting"]
        guard required.isSubset(of: await tools().map(\.name)),
              required.isDisjoint(with: await askingTools()),
              required.isDisjoint(with: await hostTools()) else { return false }
        return true
    }

    /// No tool acts on the Mac unless a runner says so.
    public func hostTools() async -> Set<String> { [] }
    /// No call asks the person unless a runner says so.
    public func askingTools() async -> Set<String> { [] }
}

/// A `RemoteToolRunner` that can also install an app file a paired browser uploaded. Unlike a
/// tool call, this asks the person at the host first, as an agent's `install_app` does: pairing a
/// browser is not consent to install.
public protocol RemoteAppInstaller: Sendable {
    /// Asks, then installs `file` on the device. `file` stays until this returns. Throws when the
    /// app was not installed. Cancelling the task withdraws the question; an install that has
    /// started finishes.
    func installUploadedApp(clientID: String, clientName: String, deviceID: String, file: URL) async throws
}

/// A `RemoteToolRunner` that can tell which recording runs on a device. When a device session
/// ends, the host stops the recording the session started only while that same recording runs:
/// nothing when it already stopped another way, and never one somebody else started since.
public protocol RemoteRecordingLookup: Sendable {
    /// The movie the recording running on `deviceID` writes, or nil when the device is not being
    /// recorded. Throws when the runner cannot tell.
    func runningRecording(on deviceID: String) async throws -> URL?
}

public protocol RemoteFlowRunner: RemoteToolRunner {
    func replay(_ call: RemoteToolCall, permitted: @escaping @Sendable () -> Bool) async throws -> String
}

/// What the host accepts in a tool call and sends back.
public enum RemoteToolLimits {
    /// The longest tool name a client may send.
    public static let maxToolName = 64
    /// The longest device identifier a client may send.
    public static let maxDeviceID = 256
    /// The longest argument object a client may send, in bytes of JSON.
    public static let maxArgumentsBytes = 64 * 1024
    /// The most text a reply carries, in bytes of UTF-8; longer text is cut and says so.
    public static let maxTextBytes = 1024 * 1024
    /// The most image data a reply carries; images past it are left out and the text says so.
    public static let maxImageBytes = 4 * 1024 * 1024
    /// Calls one session may have running at once; more are refused as busy.
    public static let maxConcurrentCalls = 4
    /// How long a call may run before the host stops it.
    public static let timeout: Duration = .seconds(60)
    /// The same for a call that is put to the person at the host: the two minutes the question
    /// stays up, and the time to run it.
    public static let askingTimeout: Duration = .seconds(3 * 60)
    /// The same for a call that starts a device: an emulator that starts cold takes minutes on a
    /// busy Mac.
    public static let bootTimeout: Duration = .seconds(6 * 60)
    /// How long installing an app a person uploaded may take, with the question to the person at
    /// the host: a large app takes minutes to copy to a device.
    public static let installTimeout: Duration = .seconds(15 * 60)
    /// The tools that start a device and answer once it is ready.
    public static let bootingTools: Set<String> = ["boot_device", "restart_device", "erase_device"]
    /// How long building a simulator runtime's shared cache may take: minutes on a busy Mac. It
    /// covers the question to the person and the simulator backend's own limits (20 minutes for
    /// `simctl`, 5 for the files to appear). The build goes on when the call is stopped, and the
    /// page reads whether it still runs from `describe_simulator`.
    public static let sharedCacheTimeout: Duration = .seconds(30 * 60)

    /// How long the call to `tool` may run, `asks` being whether the person is asked about it.
    public static func limit(for tool: String, asks: Bool) -> Duration {
        if bootingTools.contains(tool) { return bootTimeout }
        if tool == "build_shared_cache" { return sharedCacheTimeout }
        return asks ? askingTimeout : timeout
    }

    /// The reply for `output`, within the limits: text cut on a character boundary and images
    /// past the budget left out, with `truncated` set and a line saying what was cut.
    static func reply(_ output: RemoteToolOutput) -> RemoteToolResult {
        var text = output.text
        var notes: [String] = []
        if text.utf8.count > maxTextBytes {
            let bytes = Array(text.utf8)
            // Back to the first byte of a character, so the cut text is valid UTF-8.
            var end = maxTextBytes
            while end > 0 && bytes[end] & 0xC0 == 0x80 { end -= 1 }
            text = String(decoding: bytes[..<end], as: UTF8.self)
            notes.append("The output was cut at \(maxTextBytes / 1024) KB.")
        }
        var images: [RemoteToolImage] = []
        var budget = maxImageBytes
        for image in output.images {
            guard image.data.count <= budget else {
                notes.append("An image of \(image.data.count / 1024) KB was left out.")
                continue
            }
            budget -= image.data.count
            images.append(image)
        }
        if !notes.isEmpty { text += "\n" + notes.joined(separator: " ") }
        return RemoteToolResult(text: text, images: images, isError: output.isError, truncated: !notes.isEmpty)
    }
}

/// Runs `body`, or throws `RemoteToolRefusal` once `timeout` passes, cancelling it.
func withTimeout<T: Sendable>(
    _ timeout: Duration, what: String, _ body: @escaping @Sendable () async throws -> T
) async throws -> T {
    try await withThrowingTaskGroup(of: T.self) { group in
        group.addTask { try await body() }
        group.addTask {
            try await Task.sleep(for: timeout)
            throw RemoteToolRefusal("\(what) took longer than \(timeout.components.seconds) seconds and was stopped.")
        }
        defer { group.cancelAll() }
        guard let first = try await group.next() else { throw CancellationError() }
        return first
    }
}
#endif
