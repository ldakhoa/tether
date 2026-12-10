import Testing
import TetherCore
import TetherCoreTesting
import TetherInspector

@Suite @MainActor struct EmulatorEventsModelTests {
    private func emulator() -> FakeSession {
        FakeSession(device: DeviceDescriptor(
            id: "Test_Pixel", name: "Test Pixel", kind: .emulator, platform: .android, osVersion: "16",
            modelName: "Pixel 9", state: .booted, backendID: "android"))
    }

    @Test func onlyADeviceThatTakesCallsHasTheCard() {
        let model = DeviceSettingsModel(session: emulator())
        #expect(model.emulatorEvents != nil)
        let simulator = FakeSession(device: DeviceDescriptor(
            id: "FAKE", name: "Test iPhone", kind: .simulator, platform: .iOS, osVersion: "26.0",
            modelName: "iPhone 17", state: .booted, backendID: "fake"))
        #expect(DeviceSettingsModel(session: simulator).emulatorEvents == nil)
    }

    @Test func ringingEndingAndSendingReachTheDevice() async {
        let session = emulator()
        let model = EmulatorEventsModel(session: session)
        #expect(!model.canCall)
        #expect(model.validationMessage == nil)
        model.number = " 5550100 "
        #expect(model.canCall)
        #expect(!model.canSendMessage)
        await model.ring()
        #expect(model.status == "Ringing from 5550100.")
        await model.endCall()
        #expect(model.status == "Ended the call.")
        model.message = "Code 123456\r\nBye"
        #expect(model.canSendMessage)
        await model.sendMessage()
        #expect(model.status == "Delivered from 5550100.")
        #expect(session.events == [
            .emulatorEvent(.incomingCall(number: "5550100")),
            .emulatorEvent(.endCall(number: "5550100")),
            .emulatorEvent(.incomingSMS(number: "5550100", text: "Code 123456\nBye")),
        ])
    }

    @Test func whatCannotBeSentIsExplainedAndNotSent() async {
        let session = emulator()
        let model = EmulatorEventsModel(session: session)
        model.number = "555-0100"
        #expect(model.validationMessage == "A number is up to 15 digits, with an optional + first.")
        await model.ring()
        model.number = "5550100"
        model.message = String(repeating: "a", count: 501)
        #expect(model.validationMessage == "A message holds up to 500 characters.")
        await model.sendMessage()
        model.message = "a\tb"
        #expect(model.validationMessage == "Remove tabs and other control characters from the message.")
        await model.sendMessage()
        #expect(session.events.isEmpty)
    }
}
