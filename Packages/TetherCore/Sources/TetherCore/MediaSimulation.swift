/// Supplies media files to an app's simulated cameras and microphone.
public protocol MediaSimulation: Sendable {
    /// Paths are absolute on the host. A bundle ID launches the app with the feeds attached.
    /// Without one, apps already launched with the feeds see the change. Stop clears all inputs.
    func simulateMedia(back: String?, front: String?, audio: String?, bundleID: String?, stop: Bool) async throws -> String
}
