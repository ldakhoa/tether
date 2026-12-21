import Foundation
import Synchronization
import Testing
import TetherAgent
import TetherCore
import TetherRemoteHost

private struct SessionHolds: AgentDeviceHolds {
    let sessions: DeviceSessions
    var afterClaim: @Sendable () async -> Void = {}

    func agentCall(deviceID: String) async -> String? { await sessions.agentRefusal(deviceID) }
    func release(deviceID: String) async -> Bool { await sessions.agentDone(deviceID) }
    func claimWork(deviceID: String) async -> AgentWorkAdmission {
        let admission = await sessions.claimAgentWork(deviceID)
        await afterClaim()
        return admission
    }
}

/// A buffer that has reached the device but has yet to return to the caller.
private final class StartingBuffer: RollingBufferService {
    let started = Mutex(false)
    let stops = Mutex(0)
    let gate = AsyncStream<Void>.makeStream()

    func buffer(
        _ action: RollingBufferRequest.Action, request: RollingBufferRequest, deviceID: DeviceID
    ) async throws -> RollingBufferResult {
        #expect(deviceID.rawValue == "FAKE-IPHONE")
        if action == .start {
            started.withLock { $0 = true }
            for await _ in gate.stream {}
        } else if action == .stop {
            stops.withLock { $0 += 1 }
        }
        return RollingBufferResult(json: #"{"running":\#(action == .start)}"#)
    }
}

struct AgentHandoverTests {
    @Test(.timeLimit(.minutes(1)), arguments: [false, true])
    func aPressCannotFollowTheAgentsIntoANewSession(reclaimed: Bool) async throws {
        let device = "FAKE-IPHONE"
        let sessions = DeviceSessions { _ in }
        await sessions.update(devices: [SessionDevice(id: device, name: "Fake iPhone", isRunning: true, isReal: false)])
        let person = UUID()
        await sessions.connect(person, person: .member(id: "test", name: "Member"), listener: SessionListener())
        // Hold the first answer until the person has taken the phone and given it back.
        let gate = AsyncStream<Void>.makeStream()
        let holds = SessionHolds(sessions: sessions, afterClaim: { for await _ in gate.stream {} })
        let fixture = Fixture(options: { $0.deviceHolds = holds })
        let client = try await fixture.started()
        defer {
            gate.continuation.finish()
            client.close()
        }
        let phone = try await fixture.phone()
        let pending = Task { try await client.call("press_button", ["button": "home"]) }
        try #require(await eventually { await sessions.state(of: device)?.holder == .anAgent })
        try #require(await sessions.takeOver(person, device) == nil)
        try #require(await sessions.endSession(person, device) == nil)
        if reclaimed { try #require(await sessions.agentCall(device) == nil) }
        gate.continuation.finish()
        let stopped = try await pending.value
        #expect(stopped.isError, "\(stopped.text)")
        #expect(!phone.events.contains(.button(.home)))
        #expect((await sessions.state(of: device) != nil) == reclaimed)

        let fresh = try await client.call("press_button", ["button": "home"])
        #expect(!fresh.isError, "\(fresh.text)")
        #expect(phone.events.filter { $0 == .button(.home) }.count == 1)
        #expect(await holds.release(deviceID: device))
    }

    @Test(.timeLimit(.minutes(1)), arguments: [false, true])
    func theNextBatchStepNeedsTheSessionThatStartedTheBuffer(release: Bool) async throws {
        let device = "FAKE-IPHONE"
        let sessions = DeviceSessions { _ in }
        await sessions.update(devices: [SessionDevice(id: device, name: "Fake iPhone", isRunning: true, isReal: false)])
        let holds = SessionHolds(sessions: sessions)
        let buffers = StartingBuffer()
        let fixture = Fixture(options: { $0.deviceHolds = holds }, rollingBuffer: buffers)
        let client = try await fixture.started()
        defer {
            buffers.gate.continuation.finish()
            client.close()
        }
        let phone = try await fixture.phone()
        let batch = Task {
            try await client.call("batch", [
                "device": "FAKE-IPHONE",
                "steps": [
                    ["tool": "buffer_start", "seconds": 5],
                    ["tool": "press_button", "button": "home"],
                ],
            ])
        }
        try #require(await eventually { buffers.started.withLock { $0 } })
        if release { try #require(await holds.release(deviceID: device)) }
        buffers.gate.continuation.finish()
        let result = try await batch.value
        #expect(result.isError == release, "\(result.text)")
        #expect(phone.events.contains(.button(.home)) == !release)
        if release {
            #expect(result.text.contains("did not run"), "\(result.text)")
        } else {
            try #require(await holds.release(deviceID: device))
        }
        try #require(await eventually { buffers.stops.withLock { $0 } == 1 })
        #expect(await sessions.state(of: device) == nil)
    }

    @Test(.timeLimit(.minutes(1)), arguments: [false, true])
    func releaseDuringStartKeepsTheDeviceUntilTheBufferStops(disconnect: Bool) async throws {
        let device = "FAKE-IPHONE"
        let sessions = DeviceSessions { _ in }
        await sessions.update(devices: [SessionDevice(id: device, name: "Fake iPhone", isRunning: true, isReal: false)])
        let holds = SessionHolds(sessions: sessions)
        let buffers = StartingBuffer()
        let fixture = Fixture(options: { $0.deviceHolds = holds }, rollingBuffer: buffers)
        let client = try await fixture.started()
        defer {
            buffers.gate.continuation.finish()
            client.close()
        }
        let start = Task { try await client.call("buffer_start", ["seconds": 5]) }
        for _ in 0..<500 {
            if buffers.started.withLock({ $0 }) { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        try #require(buffers.started.withLock { $0 })
        if disconnect { client.close() }
        try #require(await holds.release(deviceID: device))
        // Even another call from the same local agent must wait for this session's work.
        #expect(await sessions.agentCall(device) == .cleaningUp)
        #expect(buffers.stops.withLock { $0 } == 0)
        buffers.gate.continuation.finish()
        if disconnect {
            _ = await start.result
        } else {
            let result = try await start.value
            #expect(result.text.contains("session on the device had ended"))
        }
        for _ in 0..<500 {
            if buffers.stops.withLock({ $0 }) == 1, await sessions.state(of: device) == nil { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(buffers.stops.withLock { $0 } == 1)
        #expect(await sessions.state(of: device) == nil)
        for _ in 0..<500 {
            if await sessions.agentCall(device) == nil { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(await sessions.state(of: device)?.holder == .anAgent)
        #expect(await holds.release(deviceID: device))
    }
}
