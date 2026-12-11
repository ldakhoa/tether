import Foundation
import Synchronization
import Testing
import TetherCore
@testable import TetherRemoteClient
@testable import TetherRemoteHost

/// A browser switches devices, replaces its stream to change the picture's size, opens a second
/// page and closes it. Every stream it stops must stop encoding and go away: one left running
/// keeps the host encoding a picture nobody sees, and the next ones get slower.
@Suite(.serialized, .timeLimit(.minutes(1)))
struct HostLiveCountsTests {
    @Test func countsAreReadAndDescribedByName() {
        let counts = HostLiveCounts()
        counts.add(.pipelines)
        counts.add(.pipelines)
        counts.add(.encoders)
        counts.remove(.pipelines)
        #expect(counts.value(.pipelines) == 1)
        #expect(counts.describe() == "live sessions 0 pipelines 1 running 0 encoders 1 animators 0 animating 0 renderers 0 renders 0 loops 0")
    }

    @Test func switchingDevicesAndPagesManyTimesLeavesOneStreamRunning() async throws {
        let loop = try await Loopback()
        defer { loop.server.stop() }
        let counts = loop.server.liveCounts
        func settled(_ what: String, sessions: Int, running: Int) async throws {
            try await eventually("\(what): \(counts.describe())") {
                counts.value(.sessions) == sessions && counts.value(.runningPipelines) == running
                    && counts.value(.pipelines) == running && counts.value(.encoders) == running
            }
        }

        try await loop.backend.boot(DeviceID("FAKE-IPAD"))
        await loop.registry.refresh()
        let session = try await loop.pair()
        defer { session.close() }
        var stream = try await session.startStream(deviceID: "FAKE-IPHONE", maxFPS: 30)
        try await settled("the first stream", sessions: 1, running: 1)

        for round in 0..<12 {
            // As the page switches: the next device's stream starts, then the old one stops.
            let next = try await session.startStream(deviceID: round.isMultiple(of: 2) ? "FAKE-IPAD" : "FAKE-IPHONE", maxFPS: 30)
            session.stopStream(stream)
            stream = next
            if round.isMultiple(of: 3) {
                // A second page on the same host streams the same device, then closes.
                let second = try await loop.pair()
                _ = try await second.startStream(deviceID: "FAKE-IPHONE", maxFPS: 30)
                try await settled("a second page", sessions: 2, running: 2)
                second.close()
            }
            try await settled("round \(round)", sessions: 1, running: 1)
        }

        session.stopStream(stream)
        try await settled("every stream stopped", sessions: 1, running: 0)
        session.close()
        try await settled("the page closed", sessions: 0, running: 0)
    }
}
