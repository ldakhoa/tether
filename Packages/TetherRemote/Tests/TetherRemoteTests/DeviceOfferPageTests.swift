import Foundation
import TetherCore
import TetherCoreTesting
import Testing
@testable import TetherRemoteClient
@testable import TetherRemoteHost

private func failure(_ body: () async throws -> Void) async -> RemoteError? {
    do {
        try await body()
    } catch RemoteSessionError.failed(let error) {
        return error
    } catch {
        Issue.record("unexpected error \(error)")
    }
    return nil
}

/// The page and the iPhone app see what the Mac offers and nothing else, and no live view when the
/// Mac turned them off.
@Suite(.serialized, .timeLimit(.minutes(1)))
struct DeviceOfferPageTests {
    @Test func aHiddenDeviceIsAnsweredLikeAnUnknownOne() async throws {
        let loop = try await Loopback(offer: DeviceOffer(devices: ["Fake iPhone"]))
        defer { loop.server.stop() }
        let session = try await loop.pair()
        defer { session.close() }
        var updates = session.deviceUpdates().makeAsyncIterator()
        var devices = await updates.next() ?? []
        while devices.isEmpty { devices = await updates.next() ?? [] }
        #expect(devices.map(\.id) == ["FAKE-IPHONE"])

        let requests: [(String, (String) async throws -> Void)] = [
            ("watch", { _ = try await session.startStream(deviceID: $0) }),
            ("screenshot", { _ = try await session.screenshot(of: $0) }),
            ("boot", { try await session.boot($0) }),
            ("shutdown", { try await session.shutdown($0) }),
        ]
        for (name, send) in requests {
            let unknown = try #require(await failure { try await send("no-such-device") }, "\(name)")
            for asked in ["FAKE-IPAD", "Fake iPad", "FAKE-PHONE", "Fake Phone"] {
                let answer = try #require(await failure { try await send(asked) }, "\(name): \(asked)")
                #expect(answer.code == unknown.code, "\(name): \(asked)")
                #expect(answer.message.replacingOccurrences(of: asked, with: "no-such-device") == unknown.message, "\(name): \(asked)")
            }
        }
        #expect(loop.backend.bootOptions.isEmpty)
        #expect(loop.backend.fakeSession(for: "FAKE-IPAD") == nil)
    }

    @Test func aMacWithoutLiveViewsStillTakesScreenshots() async throws {
        let loop = try await Loopback(allowsLiveView: false)
        defer { loop.server.stop() }
        let session = try await loop.pair()
        defer { session.close() }
        let refusal = try #require(await failure { _ = try await session.startStream(deviceID: "FAKE-IPHONE") })
        #expect(refusal.message.contains("Live views are turned off on this Mac."))
        #expect(loop.server.liveCounts.value(.pipelines) == 0)
        _ = try await session.screenshot(of: "FAKE-IPHONE")
    }
}
