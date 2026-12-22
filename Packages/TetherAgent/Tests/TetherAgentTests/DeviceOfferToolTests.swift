import Foundation
import Testing
import TetherAgent
import TetherCore
import TetherCoreTesting

/// An agent on the Mac's own socket finds no trace of a device this Mac does not offer.
@Suite struct DeviceOfferToolTests {
    @Test func toolsAnswerForAHiddenDeviceAsForAnUnknownOne() async throws {
        let fixture = Fixture(offer: DeviceOffer(devices: ["Fake iPhone"]))
        let client = try await fixture.started()
        let listed = try await client.call("list_devices").text
        #expect(listed.contains("Fake iPhone"))
        for word in ["Fake iPad", "FAKE-IPAD", "Fake Phone", "FAKE-PHONE"] { #expect(!listed.contains(word), "\(word)") }

        for tool in ["screenshot", "describe_ui", "boot_device", "shutdown_device", "restart_device", "delete_simulator", "erase_device"] {
            let unknown = try await client.call(tool, ["device": "no-such-device"])
            #expect(unknown.isError, "\(tool)")
            for asked in ["FAKE-IPAD", "Fake iPad", "FAKE-PHONE", "Fake Phone"] {
                let answer = try await client.call(tool, ["device": .string(asked)])
                #expect(answer.isError, "\(tool): \(asked)")
                #expect(answer.text.replacingOccurrences(of: asked, with: "no-such-device") == unknown.text, "\(tool): \(asked)")
            }
        }
        #expect(fixture.backend.bootOptions.isEmpty)
        #expect(fixture.backend.wiped.isEmpty)
        #expect(try await fixture.backend.devices().count == 3)
        client.close()
        await fixture.server.stop()
    }
}
