import Foundation
import Testing

@MainActor
@Suite struct SupportTests {
    /// On a slow Mac other suites can hold the main actor for seconds.
    @Test func waitingOutlastsATimeWhenTheActorWasBusy() async {
        var isDone = false
        Task {
            usleep(200_000)
            Task { isDone = true }
        }
        await waitUntil(timeout: .milliseconds(50)) { isDone }
        #expect(isDone)
    }
}
