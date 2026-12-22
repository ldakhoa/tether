import Foundation
import Testing
import TetherCore
import TetherCoreTesting

/// Polls `condition` on the main actor until it holds or `timeout` passes. The limit counts
/// polls, so the time other tests keep the actor busy does not use it up.
@MainActor
func waitUntil(
    timeout: Duration = .seconds(5),
    sourceLocation: SourceLocation = #_sourceLocation,
    _ condition: () -> Bool
) async {
    let pause = Duration.milliseconds(5)
    for _ in 0..<Int(timeout / pause) {
        if condition() { return }
        try? await Task.sleep(for: pause)
    }
    if !condition() { Issue.record("Timed out waiting for a condition", sourceLocation: sourceLocation) }
}

func makeFakeSession() -> FakeSession {
    FakeSession(device: FakeBackend.sampleDevices()[0])
}

/// A fresh empty folder under the temporary directory.
func makeTemporaryFolder() throws -> URL {
    let url = FileManager.default.temporaryDirectory
        .appending(path: "TetherInspectorTests-\(UUID().uuidString)", directoryHint: .isDirectory)
    try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
    return url
}
