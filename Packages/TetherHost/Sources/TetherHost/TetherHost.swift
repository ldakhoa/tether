import Foundation
import TetherAgent
import TetherCore
import TetherLookin
import TetherPrompts
import TetherRecording
import TetherRemoteHost
import TetherWebInspector

/// The services a Mac shares between device windows, MCP and paired browsers. The caller
/// chooses the registry first so device holds and handoffs can use the same sessions.
/// Building the host starts no listeners. The app can switch MCP on and off, and a Fleet
/// worker can serve the hub without ever opening a local socket.
public struct TetherHost: Sendable {
    public let registry: DeviceRegistry
    public let agentServer: TetherAgentServer
    public let activity: AgentActivityFeed
    public let recording: IndexedRecordingService
    public let network: ProxyNetworkCaptureService?
    public let lookin: LookinClient
    public let webInspector: WebInspectorClient
    private let recorder: SurfaceRecorder
    private let rollingBuffer: RollingBufferStore
    private let capturing: @Sendable (DeviceID) async -> Bool

    /// `configure` supplies the host's controls, permissions and storage paths before the
    /// server is made. Disabling a tool there leaves the window's own service available.
    public init(
        registry: DeviceRegistry, approvals: any ApprovalProvider, handoff: any HandoffProvider,
        recordingOptions: @escaping @Sendable () -> RecordingOptions,
        deviceFrame: SurfaceRecorder.DeviceFrameSource? = nil,
        networkDirectory: URL = ProxyNetworkCaptureService.defaultDataDirectory,
        onNetworkError: (any Error) -> Void = { _ in },
        socketURL: URL = Tether.mcpSocketURL, serverVersion: String,
        helper: URL, helperEnvironment: [String: String] = [:],
        configure: (inout TetherAgentServer.Options) -> Void
    ) {
        self.registry = registry
        let recorder = SurfaceRecorder(options: recordingOptions, deviceFrame: deviceFrame)
        self.recorder = recorder
        recording = IndexedRecordingService(recorder)
        let rollingBuffer = RollingBufferStore(registry: registry)
        self.rollingBuffer = rollingBuffer

        do {
            network = try ProxyNetworkCaptureService(dataDirectory: networkDirectory)
        } catch {
            network = nil
            onNetworkError(error)
        }
        // A Lookin server and a web page each accept a single inspector connection.
        lookin = LookinClient()
        webInspector = WebInspectorClient()
        var options = TetherAgentServer.Options(
            lookin: lookin, network: network, prompts: PromptRecognizer(), webInspector: webInspector
        )
        configure(&options)
        let capturing: @Sendable (DeviceID) async -> Bool = { [recording, network] id in
            if await recording.activeRecordings().contains(where: { $0.deviceID == id }) { return true }
            if let status = await network?.status(for: id), status.isCapturing || status.routeResetPending { return true }
            return await rollingBuffer.isActive(id)
        }
        self.capturing = capturing
        options.deviceInUse = { [inUse = options.deviceInUse] id in
            if await capturing(id) { return true }
            return await inUse(id)
        }
        agentServer = TetherAgentServer(
            registry: registry, approvals: approvals, handoff: handoff, recording: recording,
            rollingBuffer: rollingBuffer,
            inputObserver: { deviceID, input in
                let event = RecordingInputEvent(
                    timestamp: input.timestamp, kind: .init(rawValue: input.kind.rawValue) ?? .other,
                    action: input.action, summary: input.action,
                    x: input.point.map { Double($0.x) }, y: input.point.map { Double($0.y) },
                    endTimestamp: input.endTimestamp,
                    endX: input.endPoint.map { Double($0.x) }, endY: input.endPoint.map { Double($0.y) }
                )
                await recorder.recordEvent(event, deviceID: deviceID)
                await rollingBuffer.recordEvent(event, deviceID: deviceID)
            },
            socketURL: socketURL, serverVersion: serverVersion, options: options
        )
        // Subscribe before the first call so browsers that pair later see earlier activity.
        activity = AgentActivityFeed(server: agentServer, address: socketURL, helper: helper, environment: helperEnvironment)
    }

    /// Whether the host records the device, captures its traffic or keeps its last frames, or
    /// still has to undo a capture's settings on it.
    public func isCapturing(_ id: DeviceID) async -> Bool {
        await capturing(id)
    }

    /// Restore proxy routes first, even if finishing movies takes longer than the app can
    /// wait at quit. The daemon reports any devices whose routes could not be restored.
    @discardableResult
    public func stopCaptures() async -> [DeviceID: any Error] {
        let failures = await network?.stopAllCaptures() ?? [:]
        await rollingBuffer.stopAll()
        await recorder.stopAll()
        await lookin.disconnectAll()
        return failures
    }
}
