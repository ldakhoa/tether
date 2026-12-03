import Foundation
import TetherAgent
import TetherCore
import TetherInspector
import TetherPhysical
import TetherRecording
import TetherSimulator

/// Builds the environment the shipping app runs against.
@MainActor
func makeLiveEnvironment() -> AppEnvironment {
    let approvals = ApprovalCenter()
    let registry = DeviceRegistry(backends: liveBackends())
    let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String
    // One recorder for the mirror's record button and the agent's start_recording, so either
    // side sees and can stop what the other started.
    let recording = SurfaceRecorder(options: { LiveServices.recordingOptions() })
    // One capture service for the Network tab and the agent's network tools, so either side
    // sees what the other captured. Nil when the proxy engine cannot start.
    let network = try? ProxyNetworkCaptureService()
    var prepareToQuit: (@Sendable () async -> Void)?
    if let network {
        // Takes simulators off the proxy, so none is left pointing at a port that is gone.
        prepareToQuit = { _ = await network.stopAllCaptures() }
    }
    let server = TetherAgentServer(
        registry: registry,
        approvals: approvals,
        // The app has no UI for an agent's "please take over" request yet; the server then
        // tells the agent nobody can answer.
        handoff: nil,
        recording: recording,
        serverVersion: version ?? "0",
        options: TetherAgentServer.Options(network: network)
    )
    return AppEnvironment(
        registry: registry,
        agentServer: server,
        serverAddress: server.socketURL,
        approvals: approvals,
        recording: recording,
        buildService: XcodeBuildService(),
        buildSettings: UserDefaultsBuildSettingsStore(),
        reportSummarizer: CrashReportSummarizer(),
        networkCapture: network,
        prepareToQuit: prepareToQuit,
        allowsAutomaticClipboard: true
    )
}

private func liveBackends() -> [any DeviceBackend] {
    [SimulatorBackend(), PhysicalDeviceBackend(options: LiveServices.physicalOptions)]
}

enum LiveServices {
    /// Real iPhones and iPads. Input needs an XCUITest runner installed on the device, and
    /// Tether never installs one on its own, so the driver stays off; the mirror is the
    /// screenshot loop, which needs no camera permission.
    static let physicalOptions = PhysicalBackendOptions(
        includeSimulators: false,
        driverPolicy: .never,
        mirror: .screenshots
    )

    /// The recorder's options from the Capture settings, read when each recording starts.
    @Sendable static func recordingOptions(defaults: UserDefaults = .standard) -> RecordingOptions {
        RecordingOptions(
            container: Preferences.recordingFormat(in: defaults) == .mov ? .mov : .mp4,
            directory: Preferences.recordingFolder(in: defaults)
        )
    }
}

/// The Rust core's crash summary, for the Reports tab.
struct CrashReportSummarizer: ReportSummarizer {
    func summary(of report: Data) -> String? {
        CrashSummary.summarize(report)?.text
    }
}
