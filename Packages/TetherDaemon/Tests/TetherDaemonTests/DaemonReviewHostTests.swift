import Foundation
import Testing
@testable import TetherDaemonCore
import TetherCore

/// How `tether serve` answers an agent's `request_review`: a paired browser or the daemon's own
/// terminal, and nobody when it runs detached with no browser.

private func request(_ message: String) -> ReviewRequest {
    ReviewRequest(
        deviceID: DeviceID("00000000-0000-0000-0000-00000000A001"),
        deviceName: "Test iPhone",
        message: message
    )
}

private actor Flag {
    var value: Bool
    init(_ value: Bool) { self.value = value }
    func set(_ value: Bool) { self.value = value }
}

@Test func aDetachedDaemonWithNoBrowserHasNobodyToReview() async {
    let host = DaemonReviewHost(interactive: false, output: DaemonOutput(json: true)) { false }
    #expect(await host.requestReview(request("Check the booking screen")) == .nobodyThere)
}

@Test func aConnectedBrowserKeepsTheRequestOpenUntilItIsWithdrawn() async throws {
    let browser = Flag(true)
    let host = DaemonReviewHost(interactive: false, output: DaemonOutput(json: true)) {
        await browser.value
    }
    let waiting = Task { await host.requestReview(request("Check the booking screen")) }
    try await Task.sleep(for: .milliseconds(50))
    // The browser answers through save_review, which ends the core's wait and cancels this one.
    waiting.cancel()
    #expect(await waiting.value == .cancelled)
}

@Test func theDaemonsTerminalApprovesOrDeclinesAReview() async throws {
    let host = DaemonReviewHost(interactive: true, output: DaemonOutput(json: true)) { false }
    #expect(await host.answer("") == false)

    let approved = Task { await host.requestReview(request("Check the booking screen")) }
    while await host.answer("") == false { try await Task.sleep(for: .milliseconds(10)) }
    #expect(await approved.value == .approved)

    let declined = Task { await host.requestReview(request("Check the checkout screen")) }
    // y and n belong to the approvals.
    try await Task.sleep(for: .milliseconds(50))
    #expect(await host.answer("y") == false)
    while await host.answer("decline") == false { try await Task.sleep(for: .milliseconds(10)) }
    #expect(await declined.value == .declined)

    let open = Task { await host.requestReview(request("Check the profile screen")) }
    try await Task.sleep(for: .milliseconds(50))
    await host.close()
    #expect(await open.value == .cancelled)
}
