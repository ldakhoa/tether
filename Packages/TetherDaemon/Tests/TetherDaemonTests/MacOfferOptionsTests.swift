import Foundation
import Testing
import TetherAndroid
import TetherCore
import TetherHost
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
            "--android-service-tier", "off",
        ])
        let limits = try parse([
            "--ios-devices", "off", "--android-devices", "off", "--running-devices", "off",
            "--device-weight", "ios=1,slim=1,android=2", "--device-memory", "ios=1.5G,slim=1G,android=4G", "--reserve-memory", "off",
            "--existing-simulators", "off", "--existing-emulators", "off", "--starts-at-once", "1",
            "--ios-start-timeout", "auto", "--slim-start-timeout", "auto", "--android-start-timeout", "auto", "--create-timeout", "2m",
            "--command-timeout", "off", "--ios-fps", "auto", "--ios-max-size", "auto", "--android-fps", "auto", "--android-max-size", "auto",
            "--adb", "auto", "--android-dns", "auto", "--android-grpc-port", "auto",
            "--idle-shutdown", "off", "--idle-delete", "off", "--free-disk", "4G",
            "--pressure", "critical", "--warm-pressure", "critical", "--warm-free-memory", "off",
        ])
        for options in [options, limits] {
            #expect(options.limits == .standard)
            #expect(options.timeouts == .standard)
            #expect(options.createTimeout == 120)
            #expect(options.commandTimeout == nil)
            #expect(options.androidDNS.isEmpty)
            #expect(options.androidGRPCPort == nil)
            #expect(options.idle.isOff)
            #expect(options.protection == .standard)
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

    @Test func readsHowAnEmulatorStarts() throws {
        for tier in SimulatorServiceTier.Name.allCases {
            let options = try parse(["--android-service-tier", tier.rawValue])
            #expect(options.servicePolicy == SimulatorServicePolicy(emulatorTier: tier))
            #expect(options.statement.emulatorTiers)
        }
        // The owner's choice for simulators says nothing about emulators.
        #expect(try parse(["--service-tier", "lean"]).servicePolicy.emulatorTier == nil)
        // A disposable worker's emulator takes a request, unless the owner says it does not.
        let worker = ["--hub", "https://fleet.example.com", "--fleet-agent-access", "--fleet-agents-only",
                      "--fleet-emulator", "phone@system-images/android-35/google_apis/arm64-v8a/"]
        for (arguments, tier) in [([], SimulatorServiceTier.Name.stock), (["lean"], .lean), (["off"], nil)] as [([String], SimulatorServiceTier.Name?)] {
            let named = arguments.isEmpty ? [] : ["--android-service-tier"] + arguments
            let options = try DaemonOptions.parse(worker + named, environment: ["TETHER_HUB_TOKEN": "thub_host_test"])
            #expect(options.workerServicePolicy == SimulatorServicePolicy(emulatorTier: tier))
            #expect(options.statement.emulatorTiers == (tier != nil))
        }
    }

    @Test func readsHowMuchRuns() throws {
        let options = try parse([
            "--ios-devices", "3", "--android-devices", "2", "--running-devices", "4", "--device-weight", "slim=0.25, android=3",
            "--device-memory", "ios=2G,android=3.5G", "--reserve-memory", "1.5G", "--existing-simulators", "20",
            "--existing-emulators", "10", "--starts-at-once", "2", "--ios-start-timeout", "10m", "--slim-start-timeout", "90s",
            "--android-start-timeout", "300", "--create-timeout", "5m", "--command-timeout", "2m",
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
        #expect(options.commandTimeout == 120)
        #expect(try parse(["--command-timeout", "off"]).commandTimeout == nil)
        #expect(try parse(["--reserve-memory", "0"]).limits.reservedMemory == 0)
    }

    /// The variables of the same name say it to everything that makes a picture.
    @Test func readsHowLargeAndHowFastThePictureIs() throws {
        #expect(try parse([]).variables.isEmpty)
        let options = try parse(["--ios-fps", "24", "--ios-max-size", "1280", "--android-fps", "auto", "--android-max-size", "off"])
        #expect(options.variables == [
            "TETHER_IOS_FPS": "24", "TETHER_IOS_MAX_SIZE": "1280", "TETHER_ANDROID_FPS": "", "TETHER_ANDROID_MAX_SIZE": "0",
        ])
    }

    @Test func readsTheAndroidTools() throws {
        let options = try parse([
            "--adb", "/opt/tools/adb", "--android-dns", "192.0.2.53, 2001:db8::53", "--android-grpc-port", "9000",
        ])
        #expect(options.variables == ["TETHER_SERVE_ADB": "/opt/tools/adb"])
        #expect(options.androidDNS == ["192.0.2.53", "2001:db8::53"])
        #expect(options.androidGRPCPort == 9000)
        // It begins a range, so it says nothing about how many run.
        #expect(options.limits.emulators == nil)
        #expect(try parse(["--android-grpc-port", "9000", "--android-devices", "3"]).limits.emulators == 3)
        #expect(try parse(["--adb", "auto"]).variables == ["TETHER_SERVE_ADB": ""])
    }

    @Test func readsWhenAnUnusedDeviceIsStoppedAndDeleted() throws {
        let options = try parse(["--idle-shutdown", "90s", "--idle-delete", "30d"])
        #expect(options.idle == IdleLimits(shutdown: 90, delete: 30 * 86_400))
        #expect(try parse(["--idle-delete", "10m"]).idle == IdleLimits(delete: 600))
    }

    @Test func readsWhatTheMacKeepsFree() throws {
        #expect(DiskFloor.standard == 4 << 30)
        #expect(try parse(["--free-disk", "1G"]).protection.freeDisk == 1 << 30)
        #expect(try parse(["--free-disk", "20.5G"]).protection.freeDisk == 41 << 29)
        #expect(try parse(["--free-disk", "500G"]).protection.freeDisk == 500 << 30)
    }

    @Test func readsAtWhichMemoryPressureStartsWait() throws {
        for limit in MemoryPressureLimit.allCases {
            #expect(try parse(["--pressure", limit.rawValue]).protection.pressure == limit)
            #expect(try parse(["--warm-pressure", limit.rawValue]).protection.warmPressure == limit)
        }
        #expect(try parse(["--warm-free-memory", "1"]).protection.warmFreeMemory == 1)
        #expect(try parse(["--warm-free-memory", "90%"]).protection.warmFreeMemory == 90)
        #expect(try parse(["--warm-free-memory", "20", "--warm-free-memory", "off"]).protection.warmFreeMemory == nil)
    }

    // Give the compiler concrete types before the test macro expands the cases.
    private static let tooManyOffers = (0...64).map { String($0) }.joined(separator: ",")
    private static let tooManyTags = (0...16).map { "t\($0)" }.joined(separator: ",")
    private static let refusedOptions: [[String]] = [
        ["--platforms", "windows"], ["--platforms", ""], ["--virtual-devices", "some"], ["--watching", "yes"],
        ["--offer", ""], ["--offer", "a,,b"], ["--offer", "a,a"], ["--offer", "a,all"], ["--offer", "a\nb"],
        ["--offer", String(repeating: "a", count: 129)], ["--offer", tooManyOffers],
        ["--tags", "CI"], ["--tags", "a b"], ["--tags", "ci,none"], ["--tags", String(repeating: "a", count: 33)],
        ["--ios-tags", tooManyTags], ["--android-tags", "-a"],
        ["--service-tiers", "full"], ["--service-tiers", "stock,stock"], ["--service-tier", "all"],
        ["--android-service-tier", "all"], ["--android-service-tier"], ["--service-tiers", "stock", "--android-service-tier", "lean"],
        ["--slim-keep", "bluetooth"], ["--slim-disable", "SpringBoard"], ["--slim-disable", "com.apple.sharingd"],
        // Without a default a start gets stock, which this Mac would refuse.
        ["--service-tiers", "lean"], ["--service-tiers", "stock", "--service-tier", "slim"],
        ["--ios-devices", "0"], ["--ios-devices", "65"], ["--android-devices", "two"], ["--running-devices", "+1"],
        ["--device-weight", "2"], ["--device-weight", "ios=0.3"], ["--device-weight", "ios=16.25"], ["--device-weight", "ios=1,ios=1"],
        ["--device-weight", "watch=1"], ["--device-memory", "ios=1"], ["--device-memory", "ios=0.1G"], ["--device-memory", "ios=1G,"],
        ["--reserve-memory", "8"], ["--reserve-memory", "1000000G"], ["--existing-simulators", "257"], ["--existing-emulators", "0"],
        ["--starts-at-once", "5"], ["--starts-at-once", "off"], ["--ios-start-timeout", "29s"], ["--slim-start-timeout", "16m"],
        ["--android-start-timeout", "off"], ["--create-timeout", "auto"],
        ["--command-timeout", "9s"], ["--command-timeout", "31m"], ["--command-timeout", "auto"], ["--command-timeout"],
        ["--ios-fps", "0"], ["--ios-fps", "61"], ["--android-fps", "off"], ["--android-fps"],
        ["--ios-max-size", "159"], ["--android-max-size", "16385"], ["--android-max-size", "720p"], ["--ios-max-size"],
        ["--adb", "adb"], ["--adb", "/opt/"], ["--adb"], ["--android-dns", "dns.example.com"], ["--android-dns", "192.0.2.1,192.0.2.1"],
        ["--android-dns", "192.0.2.1,192.0.2.2,192.0.2.3,192.0.2.4,192.0.2.5"], ["--android-dns", "192.0.2.1:53"],
        ["--android-grpc-port", "1023"], ["--android-grpc-port", "65536"], ["--android-grpc-port", "off"],
        ["--idle-shutdown", "59s"], ["--idle-shutdown", "25h"], ["--idle-shutdown", "0"], ["--idle-delete", "9m"], ["--idle-delete", "31d"],
        ["--free-disk", "0.9G"], ["--free-disk", "501G"], ["--free-disk", "4"], ["--free-disk", "off"], ["--free-disk"],
        ["--pressure", "warning"], ["--pressure", ""], ["--warm-pressure", "2"], ["--warm-pressure"],
        ["--warm-free-memory", "0"], ["--warm-free-memory", "91"], ["--warm-free-memory", "off%"], ["--warm-free-memory", "%"],
        ["--platforms", "ios", "--android-only"], ["--platforms", "ios", "--boot-avd", "pixel"], ["--tags"],
    ]

    @Test(arguments: MacOfferOptionsTests.refusedOptions)
    func refusesWhatItCannotDo(arguments: [String]) {
        #expect(throws: DaemonOptionError.self, "\(arguments)") { try parse(arguments) }
    }

    /// What a Mac says of its own devices never reaches a worker made for one lease.
    @Test func aDisposableWorkerTakesNoneOfThem() throws {
        let worker = ["--hub", "https://fleet.example.com", "--fleet-agent-access", "--fleet-agents-only", "--fleet-simulator", "phone@runtime"]
        let environment = ["TETHER_HUB_TOKEN": "thub_host_test"]
        let values = [
            "--platforms": "ios", "--virtual-devices": "ios", "--service-tiers": "all", "--service-tier": "slim",
            "--slim-keep": "push", "--slim-disable": "apsd", "--watching": "off", "--simulator-window": "on",
            "--ios-devices": "1", "--android-devices": "1", "--running-devices": "1", "--device-weight": "ios=2",
            "--device-memory": "ios=2G", "--reserve-memory": "0", "--existing-simulators": "1", "--existing-emulators": "1",
            "--starts-at-once": "2", "--ios-start-timeout": "60s", "--slim-start-timeout": "60s",
            "--android-start-timeout": "60s", "--create-timeout": "60s", "--command-timeout": "60s",
            "--ios-fps": "24", "--ios-max-size": "720", "--android-fps": "24", "--android-max-size": "720",
            "--adb": "/opt/tools/adb", "--android-dns": "192.0.2.53", "--android-grpc-port": "9000",
            "--idle-shutdown": "5m", "--idle-delete": "1d",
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

    /// It fills the same disk and memory as any other device.
    @Test func aDisposableWorkerTakesWhatProtectsTheMac() throws {
        let worker = ["--hub", "https://fleet.example.com", "--fleet-agent-access", "--fleet-agents-only", "--fleet-simulator", "phone@runtime"]
        let environment = ["TETHER_HUB_TOKEN": "thub_host_test"]
        let values = [
            "--free-disk": "20G", "--pressure": "warn", "--warm-pressure": "off", "--warm-free-memory": "20",
        ]
        #expect(Set(values.keys).union(["--android-service-tier"]) == Set(DaemonOptions.protectOptions))
        for (option, value) in values {
            let options = try DaemonOptions.parse(worker + [option, value], environment: environment)
            #expect(options.protection != .standard, "\(option)")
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
