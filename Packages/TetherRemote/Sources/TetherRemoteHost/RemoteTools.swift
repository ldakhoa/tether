#if os(macOS)
import Foundation
import Synchronization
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
    /// Only the host sets this on an automatic stop. Check the capture under the same
    /// lock as the stop, so a capture started after the last status check goes on.
    public enum NetworkCleanup: Sendable, Hashable {
        /// Older runners and the demo cannot tell captures apart.
        case capture(UInt64?)
        case routeReset
    }
    public internal(set) var networkCleanup: NetworkCleanup?
    /// A failed Start or Stop is ambiguous unless the runner can rule out a
    /// proxy change. This receipt belongs only to the original request.
    public internal(set) var networkChange: RemoteNetworkChange?
    /// A host-only automatic stop. The browser cannot supply a filename.
    public internal(set) var recordingCleanup: URL?
    /// Filled by the host even when the browser gives up before the recorder or proxy answers.
    public internal(set) var startReceipt: RemoteStartReceipt?
    /// How long the host lets this call run; nil is the usual time for its tool.
    public internal(set) var limit: Duration?
    /// On a Mac that keeps device sessions, when the caller's session on the device began: the
    /// lower bound for network requests, log lines and crash reports. Nil shows all history.
    public var sessionSince: Date?

    public init(
        clientID: String, clientName: String, deviceID: String, tool: String, argumentsJSON: String,
        allowsNetworkCapture: Bool = false, sessionSince: Date? = nil
    ) {
        self.clientID = clientID
        self.clientName = clientName
        self.deviceID = deviceID
        self.tool = tool
        self.argumentsJSON = argumentsJSON
        self.allowsNetworkCapture = allowsNetworkCapture
        self.sessionSince = sessionSince
    }
}

public final class RemoteNetworkChange: Hashable, Sendable {
    private let skipped = Mutex(false)
    var wasSkipped: Bool { skipped.withLock { $0 } }

    public func confirmNotDispatched() { skipped.withLock { $0 = true } }

    public static func == (lhs: RemoteNetworkChange, rhs: RemoteNetworkChange) -> Bool { lhs === rhs }
    public func hash(into hasher: inout Hasher) { hasher.combine(ObjectIdentifier(self)) }
}

/// Identity of work started by one host operation. A later lookup could see a new
/// recording or capture at the Mac. This never goes into the browser's reply.
public final class RemoteStartReceipt: Hashable, Sendable {
    struct Result: Sendable {
        let movie: URL?
        let captureID: UInt64?
    }

    private let result = Mutex<Result?>(nil)
    var confirmed: Result? { result.withLock { $0 } }

    public func confirm(movie: URL?, captureID: UInt64?) {
        result.withLock { $0 = Result(movie: movie, captureID: captureID) }
    }

    public static func == (lhs: RemoteStartReceipt, rhs: RemoteStartReceipt) -> Bool { lhs === rhs }
    public func hash(into hasher: inout Hasher) { hasher.combine(ObjectIdentifier(self)) }
}

/// What a `RemoteToolRunner` produced. `isError`: the tool ran and reports a failure in `text`.
public struct RemoteToolOutput: Sendable, Hashable {
    public var text: String
    public var images: [RemoteToolImage]
    public var isError: Bool
    /// The capture created by network_start or seen by network_status. Only the host uses this
    /// for cleanup. It stays out of the reply sent to the browser.
    public var captureID: UInt64?

    public init(text: String, images: [RemoteToolImage] = [], isError: Bool = false, captureID: UInt64? = nil) {
        self.text = text
        self.images = images
        self.isError = isError
        self.captureID = captureID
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
    /// Whether simulators and emulators can be made and deleted through it, so a fleet's dashboard
    /// may offer that.
    var managesDevices: Bool { get }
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
    /// Devices can be managed unless a runner says otherwise.
    public var managesDevices: Bool { true }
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
    static let setUpControl = "set_up_device_control"
    static let cancelControlSetup = "cancel_device_control_setup"
    /// Without live input, setup also waits for the signed test runner. Match DriverManager's
    /// build and start limits in addition to the prompt and the final check of the screen.
    public static let deviceControlTimeout: Duration = askingTimeout + .seconds((15 + 4) * 60)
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

    /// The page's Unlock keypad. Using a passcode kept behind Touch ID waits for a finger at the
    /// Mac, as long as a question does; the page is not told that the person is being asked,
    /// because every other key it sends returns at once.
    public static let passcodeKeypad = "passcode_keypad"

    /// What the devices need their person for. The page keeps one long `wait` for a change of the
    /// list open, which counts toward no limit of calls and appears in no log.
    public static let personRequests = "device_requests"

    /// Whether a call to `personRequests` is that wait.
    static func isWait(_ argumentsJSON: String) -> Bool {
        struct Call: Decodable { let action: String }
        return (try? JSONDecoder().decode(Call.self, from: Data(argumentsJSON.utf8)))?.action == "wait"
    }

    /// How long the call to `tool` may run, `asks` being whether the person is asked about it and
    /// `start` how long a device may take to start on this Mac, when that is known.
    public static func limit(for tool: String, asks: Bool, start: TimeInterval? = nil) -> Duration {
        if bootingTools.contains(tool) { return max(bootTimeout, .seconds(start ?? 0)) }
        if tool == "build_shared_cache" { return sharedCacheTimeout }
        if tool == setUpControl { return deviceControlTimeout }
        // A saved passcode behind Touch ID waits for a finger at the Mac.
        return asks || [passcodeKeypad, personRequests].contains(tool) ? askingTimeout : timeout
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
