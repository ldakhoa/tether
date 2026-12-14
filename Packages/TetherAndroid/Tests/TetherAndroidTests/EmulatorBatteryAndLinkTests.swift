import Foundation
import Testing
import TetherCore

@testable import TetherAndroid

/// The emulator's battery over gRPC and its network link and battery over the console, from
/// what an API 35 emulator printed.
struct EmulatorBatteryAndLinkTests {
    @Test func batteryRequestsCarryEveryField() {
        let battery = EmulatorController.Battery(level: 37, charger: .ac, status: .discharging, health: .overheat)
        let fields = ProtoReader.fields(battery.request)
        #expect(ProtoReader.varint(battery.request, field: 1) == 1)  // hasBattery
        #expect(ProtoReader.varint(battery.request, field: 2) == 1)  // isPresent
        #expect(ProtoReader.varint(battery.request, field: 3) == 1)  // AC
        #expect(ProtoReader.varint(battery.request, field: 4) == 37)
        #expect(ProtoReader.varint(battery.request, field: 5) == 4)  // OVERHEATED
        #expect(ProtoReader.varint(battery.request, field: 6) == 2)  // DISCHARGING
        #expect(fields.count == 6)
        // The level is kept within 0...100 before it is sent.
        let over = EmulatorController.Battery(level: 250, charger: .none, status: .full, health: .good)
        #expect(ProtoReader.varint(over.request, field: 4) == 100)
    }

    @Test func batteryRepliesFillInTheValuesLeftOffTheWire() {
        var writer = ProtoWriter()
        writer.bool(1, true)
        writer.bool(2, true)
        writer.varint(3, 1)
        writer.int(4, 100)
        writer.varint(6, 1)
        let battery = EmulatorController.Battery(reply: writer.data)
        #expect(battery == EmulatorController.Battery(level: 100, charger: .ac, status: .charging, health: .good))
        // An empty reply is every field at its default.
        #expect(EmulatorController.Battery(reply: Data()) == EmulatorController.Battery(level: 0, charger: .none, status: .unknown, health: .good))
    }

    @Test func everyBatteryValueRoundTripsThroughItsWireNumber() {
        for charger in Charger.allCases {
            #expect(EmulatorController.Battery.charger(EmulatorController.Battery.chargerValue(charger)) == charger)
        }
        // The emulator reports a USB or wireless charger as AC.
        #expect(EmulatorController.Battery.charger(2) == .ac)
        #expect(EmulatorController.Battery.charger(3) == .ac)
        for status in BatteryStatus.allCases {
            #expect(EmulatorController.Battery.status(EmulatorController.Battery.statusValue(status)) == status)
        }
        for health in BatteryHealth.allCases {
            #expect(EmulatorController.Battery.health(EmulatorController.Battery.healthValue(health)) == health)
        }
    }

    @Test func clipboardRequestsAreClipData() {
        let request = EmulatorController.clipboardRequest("héllo 👋")
        #expect(ProtoReader.string(request, field: 1) == "héllo 👋")
    }

    @Test func clipboardRepliesAreClipData() {
        #expect(EmulatorController.clipboardText(reply: EmulatorController.clipboardRequest("日本 ✓")) == "日本 ✓")
        #expect(EmulatorController.clipboardText(reply: Data()) == "")
    }

    @Test func agentClipboardAnswersAreParsed() throws {
        let encoded = Data("héllo\n👋".utf8).base64EncodedString()
        #expect(try AndroidAgentClient.parseClipboard("text:\(encoded)\n") == "héllo\n👋")
        #expect(try AndroidAgentClient.parseClipboard("text:\n") == "")
        #expect(try AndroidAgentClient.parseClipboard("empty\n") == nil)
        #expect(throws: DeviceError.self) { try AndroidAgentClient.parseClipboard("Exception in thread main") }
    }

    @Test func networkCommandsUsePresetsOrNumbers() {
        #expect(EmulatorConsoleCommands.speed(NetworkSpeed(uploadKbps: 58000, downloadKbps: 173000)) == "network speed lte")
        #expect(EmulatorConsoleCommands.speed(.unlimited) == "network speed full")
        #expect(EmulatorConsoleCommands.speed(NetworkSpeed(uploadKbps: 1000, downloadKbps: 12.5)) == "network speed 1000:12.5")
        #expect(EmulatorConsoleCommands.delay(NetworkLatency(minimumMilliseconds: 150, maximumMilliseconds: 550)) == "network delay gsm")
        #expect(EmulatorConsoleCommands.delay(.none) == "network delay none")
        #expect(EmulatorConsoleCommands.delay(NetworkLatency(minimumMilliseconds: 100, maximumMilliseconds: 300)) == "network delay 100:300")
    }

    @Test func networkStatusIsReadInKbpsAndMilliseconds() {
        let status = EmulatorConsoleCommands.networkStatus("""
            Current network status:
              download speed:     500000 bits/s (61.0 KB/s)
              upload speed:      1000000 bits/s (122.1 KB/s)
              minimum latency:  150 ms
              maximum latency:  550 ms
            """)
        #expect(status?.speed == NetworkSpeed(uploadKbps: 1000, downloadKbps: 500))
        #expect(status?.latency == NetworkLatency(minimumMilliseconds: 150, maximumMilliseconds: 550))
        let gsm = EmulatorConsoleCommands.networkStatus("""
              download speed:      14400 bits/s (1.8 KB/s)
              upload speed:        14400 bits/s (1.8 KB/s)
              minimum latency:  0 ms
              maximum latency:  0 ms
            """)
        #expect(gsm?.speed.presetName == "gsm")
        #expect(gsm?.latency.presetName == "none")
        #expect(EmulatorConsoleCommands.networkStatus("download speed: 0 bits/s") == nil)
    }

    @Test func powerDisplayIsReadAndBatterySettingsBecomeCommands() {
        let battery = EmulatorConsoleCommands.battery("""
            AC: offline
            status: Not charging
            health: Overheat
            present: true
            capacity: 42
            """)
        #expect(battery == EmulatorController.Battery(level: 42, charger: .none, status: .notCharging, health: .overheat))
        #expect(EmulatorConsoleCommands.battery("AC: online") == nil)

        #expect(EmulatorConsoleCommands.power(.batteryLevel(120)) == "power capacity 100")
        #expect(EmulatorConsoleCommands.power(.charger(.ac)) == "power ac on")
        #expect(EmulatorConsoleCommands.power(.charger(.none)) == "power ac off")
        #expect(EmulatorConsoleCommands.power(.batteryStatus(.notCharging)) == "power status not-charging")
        #expect(EmulatorConsoleCommands.power(.batteryHealth(.failure)) == "power health failure")
        #expect(EmulatorConsoleCommands.power(.volume(1)) == nil)
    }
}
