import Synchronization
import Testing
import TetherCore
import TetherCoreTesting
@testable import TetherAgent

struct ReplacementAdapterTests {
    private final class Field: DeviceSession {
        let device = FakeBackend.sampleDevices()[0]
        let capabilities: DeviceCapabilities = [.keyboard]
        let edits = Mutex<[Int32]>([])

        func autoReplacementTarget(_ text: String) async throws -> Int32? {
            text == "東京" ? 42 : nil
        }

        func replaceTextInApp(_ text: String, processID: Int32) async throws {
            #expect(text == "東京")
            edits.withLock { $0.append(processID) }
        }
    }

    private struct ClosedGate: ScreenGate {
        func prepare(_ session: any DeviceSession) async throws {
            throw DeviceError.operationFailed("Screen locked")
        }
    }

    @Test func onlyACompletedEditIsReportedAndTheScreenGateCanStopIt() async throws {
        let field = Field()
        let events = Mutex<[String]>([])
        let observe: AgentInputObserver = { id, input in
            #expect(id == field.device.id)
            #expect(input.kind == .key)
            events.withLock { $0.append(input.action) }
        }
        let blocked = SessionAdapter(field, gate: ClosedGate(), inputObserver: observe)
        let target = try await blocked.checkAutoReplacement(text: "東京")
        let pid = try #require(target)
        #expect(pid == 42)
        await #expect(throws: (any Error).self) {
            try await blocked.replaceTextInApp(text: "東京", processId: pid)
        }
        #expect(field.edits.withLock { $0 } == [])
        #expect(events.withLock { $0 } == [])

        let ready = SessionAdapter(field, inputObserver: observe)
        try await ready.replaceTextInApp(text: "東京", processId: pid)
        #expect(field.edits.withLock { $0 } == [42])
        #expect(events.withLock { $0 } == ["Replace text"])
    }
}
