import Foundation
import Testing
import TetherAndroid
import TetherCore
import TetherSimulator
@testable import TetherDaemonCore

/// The daemon checks what `tether serve` passes it again: which devices the Mac offers, what it
/// says about them and how it starts them.
@Suite struct MacOfferOptionsTests {
    private func parse(_ arguments: [String]) throws -> DaemonOptions {
        try DaemonOptions.parse(arguments, environment: [:])
    }

    @Test func withoutOptionsTheMacOffersEverything() throws {
        let options = try parse([])
        #expect(options.offer == .everything)
        #expect(options.servicePolicy == .standard)
        #expect(options.statement == .init())
        #expect(!options.iosOnly && !options.androidOnly)
        // The words for the defaults say the same.
        let named = try parse([
            "--platforms", "all", "--offer", "all", "--virtual-devices", "all", "--tags", "none", "--ios-tags", "none",
            "--android-tags", "none", "--service-tiers", "all", "--slim-keep", "none", "--slim-disable", "none", "--watching", "on",
        ])
        let limits = try parse([
            "--ios-devices", "off", "--android-devices", "off", "--running-devices", "off",
            "--device-weight", "ios=1,slim=1,android=2", "--device-memory", "ios=1.5G,slim=1G,android=4G", "--reserve-memory", "off",
            "--existing-simulators", "off", "--existing-emulators", "off", "--starts-at-once", "1",
            "--ios-start-timeout", "auto", "--slim-start-timeout", "auto", "--android-start-timeout", "auto", "--create-timeout", "2m",
        ])
        for options in [options, limits] {
            #expect(options.limits == .standard)
            #expect(options.timeouts == .standard)
            #expect(options.createTimeout == 120)
        }
        #expect(named.offer == .everything)
        #expect(named.servicePolicy == .standard)
        #expect(named.statement == .init())
    }

    @Test func readsEveryOption() throws {
        let options = try parse([
            "--platforms", "ios", "--offer", "Test iPhone, 00000000-0000-0000-0000-00000000A001", "--virtual-devices", "ios",
            "--tags", "ci,shelf-1", "--ios-tags", "ios-26.3", "--android-tags", "droid", "--service-tiers", "lean,slim",
            "--service-tier", "lean", "--slim-keep", "push,app-store", "--slim-disable", "com.apple.swcd,navd", "--watching", "off",
        ])
        #expect(options.iosOnly && !options.androidOnly)
        #expect(options.offer == DeviceOffer(
            devices: ["Test iPhone", "00000000-0000-0000-0000-00000000A001"], virtualDevices: .ios))
        #expect(options.servicePolicy == SimulatorServicePolicy(
            accepted: [.lean, .slim], defaultTier: .lean, keep: [.push, .appStore], disable: ["swcd", "navd"]))
        #expect(options.statement.tags == ["ci", "shelf-1"])
        #expect(options.statement.simulatorTags == ["ios-26.3"])
        #expect(options.statement.emulatorTags == ["droid"])
        #expect(options.statement.acceptedTiers == [.lean, .slim])
        #expect(!options.statement.allowsWatching)
        #expect(try parse(["--platforms", "android"]).androidOnly)
    }

    @Test func readsHowMuchRuns() throws {
        let options = try parse([
            "--ios-devices", "3", "--android-devices", "2", "--running-devices", "4", "--device-weight", "slim=0.25, android=3",
            "--device-memory", "ios=2G,android=3.5G", "--reserve-memory", "1.5G", "--existing-simulators", "20",
            "--existing-emulators", "10", "--starts-at-once", "2", "--ios-start-timeout", "10m", "--slim-start-timeout", "90s",
            "--android-start-timeout", "300", "--create-timeout", "5m",
        ])
        var limits = CapacitySettings()
        limits.simulators = 3
        limits.emulators = 2
        limits.running = 4
        limits.weights = PerDeviceSize(ios: 4, slim: 1, android: 12)
        limits.memory = PerDeviceSize(ios: 2 << 30, slim: 1 << 30, android: 7 << 29)
        limits.reservedMemory = 3 << 29
        limits.existingSimulators = 20
        limits.existingEmulators = 10
        limits.startsAtOnce = 2
        #expect(options.limits == limits)
        #expect(options.timeouts == StartTimeouts(ios: 600, slim: 90, android: 300))
        #expect(options.timeouts.longest == 600)
        #expect(options.createTimeout == 300)
        #expect(try parse(["--reserve-memory", "0"]).limits.reservedMemory == 0)
    }

    @Test(arguments: [
        ["--platforms", "windows"], ["--platforms", ""], ["--virtual-devices", "some"], ["--watching", "yes"],
        ["--offer", ""], ["--offer", "a,,b"], ["--offer", "a,a"], ["--offer", "a,all"], ["--offer", "a\nb"],
        ["--offer", String(repeating: "a", count: 129)], ["--offer", (0...64).map(String.init).joined(separator: ",")],
        ["--tags", "CI"], ["--tags", "a b"], ["--tags", "ci,none"], ["--tags", String(repeating: "a", count: 33)],
        ["--ios-tags", (0...16).map { "t\($0)" }.joined(separator: ",")], ["--android-tags", "-a"],
        ["--service-tiers", "full"], ["--service-tiers", "stock,stock"], ["--service-tier", "all"],
        ["--slim-keep", "bluetooth"], ["--slim-disable", "SpringBoard"], ["--slim-disable", "com.apple.sharingd"],
        // Without a default a start gets stock, which this Mac would refuse.
        ["--service-tiers", "lean"], ["--service-tiers", "stock", "--service-tier", "slim"],
        ["--ios-devices", "0"], ["--ios-devices", "65"], ["--android-devices", "two"], ["--running-devices", "+1"],
        ["--device-weight", "2"], ["--device-weight", "ios=0.3"], ["--device-weight", "ios=16.25"], ["--device-weight", "ios=1,ios=1"],
        ["--device-weight", "watch=1"], ["--device-memory", "ios=1"], ["--device-memory", "ios=0.1G"], ["--device-memory", "ios=1G,"],
        ["--reserve-memory", "8"], ["--reserve-memory", "1000000G"], ["--existing-simulators", "257"], ["--existing-emulators", "0"],
        ["--starts-at-once", "5"], ["--starts-at-once", "off"], ["--ios-start-timeout", "29s"], ["--slim-start-timeout", "16m"],
        ["--android-start-timeout", "off"], ["--create-timeout", "auto"],
        ["--platforms", "ios", "--android-only"], ["--platforms", "ios", "--boot-avd", "pixel"], ["--tags"],
    ])
    func refusesWhatItCannotDo(arguments: [String]) {
        #expect(throws: DaemonOptionError.self, "\(arguments)") { try parse(arguments) }
    }

    /// What a Mac says of its own devices never reaches a worker made for one lease.
    @Test func aDisposableWorkerTakesNoneOfThem() throws {
        let worker = ["--hub", "https://fleet.example.com", "--fleet-agent-access", "--fleet-agents-only", "--fleet-simulator", "phone@runtime"]
        let environment = ["TETHER_HUB_TOKEN": "thub_host_test"]
        let values = [
            "--platforms": "ios", "--virtual-devices": "ios", "--service-tiers": "all", "--service-tier": "slim",
            "--slim-keep": "push", "--slim-disable": "apsd", "--watching": "off",
            "--ios-devices": "1", "--android-devices": "1", "--running-devices": "1", "--device-weight": "ios=2",
            "--device-memory": "ios=2G", "--reserve-memory": "0", "--existing-simulators": "1", "--existing-emulators": "1",
            "--starts-at-once": "2", "--ios-start-timeout": "60s", "--slim-start-timeout": "60s",
            "--android-start-timeout": "60s", "--create-timeout": "60s",
        ]
        for option in DaemonOptions.offerOptions {
            do {
                _ = try DaemonOptions.parse(worker + [option, values[option] ?? "ci"], environment: environment)
                Issue.record("\(option) was accepted")
            } catch let error as DaemonOptionError {
                #expect(error.message.hasPrefix("\(option) is for a Mac"), "\(error.message)")
            }
        }
    }

    @Test func theOtherPlatformsToolsAreNotStarted() throws {
        let state = URL(filePath: NSTemporaryDirectory()).appending(path: "tether-offer-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: state) }
        let settings = DaemonAppControl(file: state.appending(path: "Settings.json"))
        func backends(_ arguments: [String]) throws -> [any DeviceBackend] {
            Daemon.backends(for: try parse(arguments), state: state, settings: settings, physical: nil)
        }
        func isAndroid(_ backend: any DeviceBackend) -> Bool { backend is AndroidBackend || backend is AndroidPhysicalBackend }
        #expect(try !backends(["--platforms", "ios"]).contains(where: isAndroid))
        #expect(try backends(["--platforms", "ios"]).contains { $0 is SimulatorBackend })
        #expect(try backends(["--platforms", "android"]).allSatisfy(isAndroid))
        #expect(try backends([]).contains(where: isAndroid))
    }

    @Test func saysWhatIsMissingAndWhenNothingIsLeft() throws {
        let devices = FakeDevices.two
        #expect(Daemon.offerNotice(try parse([]), offered: [], missing: []) == nil)
        let offer = try parse(["--offer", "Test iPhone,Test iPad"])
        #expect(Daemon.offerNotice(offer, offered: devices, missing: []) == nil)
        let missing = try #require(Daemon.offerNotice(offer, offered: devices, missing: ["Test iPad"]))
        #expect(missing.event == "offer_missing")
        #expect(missing.sentence.contains("\u{201C}Test iPad\u{201D}") && missing.sentence.contains("offered when it appears"))
        #expect(Daemon.offerNotice(offer, offered: [], missing: ["Test iPhone", "Test iPad"])?.event == "nothing_offered")
        #expect(Daemon.offerNotice(try parse(["--virtual-devices", "none"]), offered: [], missing: [])?.event == "nothing_offered")
        #expect(Daemon.offerNotice(try parse(["--platforms", "ios"]), offered: [], missing: [])?.event == "nothing_offered")
    }

    /// A whole demo daemon: an agent on its socket finds only the device that is offered.
    @Test func aDaemonServesOnlyWhatItOffers() async throws {
        let daemon = try TestDaemon(arguments: ["--offer", "Fake iPhone,Test iPad", "--web-port", "0"], environment: [:])
        _ = try await daemon.event("offer_missing")
        _ = try await daemon.event("started")
        let client = try TestMCP(socket: daemon.socket)
        _ = try client.initialize()
        let devices = String(decoding: try JSONSerialization.data(withJSONObject: try client.call("list_devices")), as: UTF8.self)
        #expect(devices.contains("Fake iPhone"))
        #expect(!devices.contains("Fake iPad") && !devices.contains("Fake Phone"))
        try await daemon.stop()
    }
}

private enum FakeDevices {
    static let two = ["A001", "A002"].map {
        DeviceDescriptor(
            id: DeviceID("00000000-0000-0000-0000-00000000\($0)"), name: "Test iPhone", kind: .simulator, platform: .iOS,
            osVersion: "26.3", modelName: "iPhone 17", state: .shutdown, backendID: "fake")
    }
}
