import CoreGraphics
import Foundation
import TetherCore
import TetherCoreTesting

/// Plays the part of an agent when the app runs on the fake server, so the activity UI and
/// approval prompt can be exercised by hand.
@MainActor
final class DemoAgent {
    private let server: FakeAgentServer
    private let registry: DeviceRegistry
    private let approvals: ApprovalCenter
    private let recorder: (any RecordingService)?
    private let reviews: ReviewCenter?
    private let client = AgentClient(name: "Demo Agent", version: "1.0")

    init(
        server: FakeAgentServer,
        registry: DeviceRegistry,
        approvals: ApprovalCenter,
        recorder: (any RecordingService)? = nil,
        reviews: ReviewCenter? = nil
    ) {
        self.server = server
        self.registry = registry
        self.approvals = approvals
        self.recorder = recorder
        self.reviews = reviews
    }

    /// Starts or stops a recording through the shared service, as an agent's tool call would.
    func simulateRecording(on device: DeviceDescriptor) async {
        guard let recorder else { return }
        let isRecording = await recorder.activeRecordings().contains { $0.deviceID == device.id }
        var activity = AgentActivity(
            client: client, tool: isRecording ? "stop_recording" : "start_recording",
            summary: isRecording ? "Stop recording" : "Record the screen", deviceID: device.id)
        server.emit(activity)
        do {
            if isRecording {
                try await recorder.stopRecording(deviceID: device.id)
            } else {
                try await recorder.startRecording(of: try await registry.session(for: device.id), to: nil)
            }
            activity.outcome = .succeeded
        } catch {
            activity.outcome = .failed(error.localizedDescription)
        }
        activity.finishedAt = .now
        server.emit(activity)
    }

    func simulateTap(on device: DeviceDescriptor) async {
        var activity = AgentActivity(client: client, tool: "swipe", summary: "Swipe down from (201, 262) to (201, 524)", deviceID: device.id)
        server.emit(activity)
        do {
            let session = try await registry.session(for: device.id)
            let size = session.display?.info.pointSize ?? CGSize(width: 402, height: 874)
            try await session.swipe(
                from: CGPoint(x: size.width / 2, y: size.height * 0.3),
                to: CGPoint(x: size.width / 2, y: size.height * 0.6),
                duration: .milliseconds(1200)
            )
            activity.outcome = .succeeded
        } catch {
            activity.outcome = .failed(error.localizedDescription)
        }
        activity.finishedAt = .now
        server.emit(activity)
    }

    func simulateApproval(on device: DeviceDescriptor) async {
        let app = LaunchOptions.current.isTestHost ? "Notes Demo" : Lakeside.name
        var activity = AgentActivity(
            client: client, tool: "uninstall_app", summary: "Remove \(app)", deviceID: device.id)
        server.emit(activity)
        let decision = await approvals.decide(
            ApprovalRequest(
                client: client,
                tool: "uninstall_app",
                title: "Remove \(app) from \(device.name)?",
                detail: "The app and its data will be deleted from the device.",
                deviceID: device.id
            )
        )
        activity.outcome = decision == .deny ? .denied : .succeeded
        activity.finishedAt = .now
        server.emit(activity)
    }

    func simulateReview(on device: DeviceDescriptor) async {
        guard let reviews else { return }
        let app = LaunchOptions.current.isTestHost ? "Notes Demo" : Lakeside.name
        var activity = AgentActivity(
            client: client,
            tool: "request_review",
            summary: "Ask for review on \(app)",
            deviceID: device.id
        )
        server.emit(activity)
        let outcome = await reviews.requestReview(
            ReviewRequest(
                client: client,
                deviceID: device.id,
                deviceName: device.name,
                message: "Updated the \(app) layout. Please mark anything that looks off."
            )
        )
        switch outcome {
        case .approved, .submitted:
            activity.outcome = .succeeded
        case .declined, .cancelled, .nobodyThere:
            activity.outcome = .denied
        }
        activity.finishedAt = .now
        server.emit(activity)
    }
}
