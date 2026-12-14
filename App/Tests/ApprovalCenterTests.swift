import Testing
import TetherCore
@testable import Tether

@MainActor
struct ApprovalCenterTests {
    private func request(_ title: String) -> ApprovalRequest {
        ApprovalRequest(client: AgentClient(name: "Agent"), tool: "uninstall_app", title: title)
    }

    private func waitForPending(_ center: ApprovalCenter, count: Int) async {
        while center.pendingCount < count { await Task.yield() }
    }

    @Test func pasteboardToolsHaveHumanReadableActionNames() {
        #expect(ApprovalPolicy.actionName(for: "paste_text") == "Write to the device's pasteboard")
        #expect(ApprovalPolicy.actionName(for: "get_pasteboard") == "Read the device's pasteboard")
    }

    @Test func eachCallerGetsItsOwnDecision() async {
        let center = ApprovalCenter()
        let first = request("first")
        let second = request("second")
        let firstTask = Task { await center.decide(first) }
        await waitForPending(center, count: 1)
        let secondTask = Task { await center.decide(second) }
        await waitForPending(center, count: 2)

        #expect(center.current?.id == first.id)
        center.resolveCurrent(with: .deny)
        #expect(center.current?.id == second.id)
        center.resolveCurrent(with: .allowForSession)

        #expect(await firstTask.value == .deny)
        #expect(await secondTask.value == .allowForSession)
        #expect(center.pendingCount == 0)
    }

    @Test func resolvingOutOfOrderAnswersTheRightCaller() async {
        let center = ApprovalCenter()
        let requests = (0..<3).map { request("r\($0)") }
        var tasks: [Task<ApprovalDecision, Never>] = []
        for (index, item) in requests.enumerated() {
            tasks.append(Task { await center.decide(item) })
            await waitForPending(center, count: index + 1)
        }
        center.resolve(requests[2].id, with: .allowOnce)
        center.resolve(requests[0].id, with: .deny)
        #expect(center.current?.id == requests[1].id)
        center.resolve(requests[1].id, with: .allowForSession)

        #expect(await tasks[0].value == .deny)
        #expect(await tasks[1].value == .allowForSession)
        #expect(await tasks[2].value == .allowOnce)
    }

    @Test func presenterSeesTheFrontOfTheQueue() async {
        let center = ApprovalCenter()
        var shown: [String?] = []
        center.onCurrentChange = { shown.append($0?.title) }
        let a = Task { await center.decide(request("a")) }
        await waitForPending(center, count: 1)
        let b = Task { await center.decide(request("b")) }
        await waitForPending(center, count: 2)
        center.resolveCurrent(with: .allowOnce)
        center.resolveCurrent(with: .allowOnce)
        _ = await (a.value, b.value)
        #expect(shown == ["a", "b", nil])
    }

    @Test func cancelledCallerIsDenied() async {
        let center = ApprovalCenter()
        let task = Task { await center.decide(request("gone")) }
        await waitForPending(center, count: 1)
        task.cancel()
        #expect(await task.value == .deny)
        #expect(center.pendingCount == 0)
    }
}
