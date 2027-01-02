import Synchronization
import Testing
import TetherCore
import TetherCoreFFI
import TetherCoreTesting
@testable import TetherAgent

struct ReplacementAdapterTests {
    private final class Field: DeviceSession {
        let device = FakeBackend.sampleDevices()[0]
        let capabilities: DeviceCapabilities = [.keyboard]
        let focus = Mutex("first")
        let attempts = Mutex(0)
        let edits = Mutex<[ReplacementTarget]>([])

        func autoReplacementTarget(_ text: String) async throws -> ReplacementTarget? {
            guard text == "東京" else { return nil }
            return ReplacementTarget(processID: 42, focus: focus.withLock { $0 })
        }

        func replaceTextInApp(_ text: String, target: ReplacementTarget) async throws {
            #expect(text == "東京")
            attempts.withLock { $0 += 1 }
            guard target.processID == 42, target.focus == focus.withLock({ $0 }) else {
                throw DeviceError.operationFailed("Field focus changed.")
            }
            edits.withLock { $0.append(target) }
        }
    }

    private struct ClosedGate: ScreenGate {
        func prepare(_ session: any DeviceSession) async throws {
            throw DeviceError.operationFailed("Screen locked")
        }
    }

    private struct MovingGate: ScreenGate {
        let field: Field

        func prepare(_ session: any DeviceSession) async throws {
            field.focus.withLock { $0 = "second" }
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
        let ordinary = try await blocked.checkAutoReplacement(text: "abc")
        #expect(ordinary == nil)
        let checked = try await blocked.checkAutoReplacement(text: "東京")
        let target = try #require(checked)
        #expect(target.processId == 42)
        #expect(target.focus == "first")
        await #expect(throws: (any Error).self) {
            try await blocked.replaceTextInApp(text: "東京", target: target)
        }
        #expect(field.attempts.withLock { $0 } == 0)
        #expect(field.edits.withLock { $0 } == [])
        #expect(events.withLock { $0 } == [])

        let ready = SessionAdapter(field, inputObserver: observe)
        try await ready.replaceTextInApp(text: "東京", target: target)
        #expect(field.attempts.withLock { $0 } == 1)
        #expect(field.edits.withLock { $0 } == [ReplacementTarget(processID: 42, focus: "first")])
        #expect(events.withLock { $0 } == ["Replace text"])
    }

    @Test func aFocusChangeWhilePreparingTheScreenDoesNotRetargetTheEdit() async throws {
        let field = Field()
        let events = Mutex(0)
        let observe: AgentInputObserver = { _, _ in events.withLock { $0 += 1 } }
        let adapter = SessionAdapter(field, gate: MovingGate(field: field), inputObserver: observe)
        let checked = try await adapter.checkAutoReplacement(text: "東京")
        let target = try #require(checked)
        await #expect(throws: FfiDeviceError.self) {
            try await adapter.replaceTextInApp(text: "東京", target: target)
        }
        #expect(field.attempts.withLock { $0 } == 1)
        #expect(field.edits.withLock { $0.isEmpty })
        #expect(events.withLock { $0 } == 0)
    }
}
