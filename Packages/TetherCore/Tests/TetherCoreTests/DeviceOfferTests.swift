import Foundation
import Testing
@testable import TetherCore
import TetherCoreTesting

/// What a Mac does not offer does not exist: a request for it is answered as one for a device
/// nobody has, whatever it asks for and whether it uses the ID or the name.
@Suite struct DeviceOfferTests {
    private static let phone = DeviceID("FAKE-IPHONE")
    private static let tablet = DeviceID("FAKE-IPAD")
    private static let pixel = DeviceDescriptor(
        id: "Test_Pixel", name: "Test Pixel", kind: .emulator, platform: .android, osVersion: "16",
        modelName: "Pixel 9", state: .shutdown, backendID: "fake"
    )

    private static func registry(
        _ backend: FakeBackend, offer devices: [String]?, virtual: DeviceOffer.VirtualDevices = .all,
        policy: SimulatorServicePolicy = .standard
    ) async -> DeviceRegistry {
        let registry = DeviceRegistry(backends: [backend], offer: DeviceOffer(devices: devices, virtualDevices: virtual), policy: policy)
        await registry.refresh()
        return registry
    }

    private static func failure(_ body: () async throws -> Void) async -> DeviceError? {
        do {
            try await body()
            return nil
        } catch {
            return error as? DeviceError
        }
    }

    /// Every request the registry takes for one device.
    private static let requests: [(name: String, send: @Sendable (DeviceRegistry, DeviceID) async throws -> Void)] = [
        ("session", { _ = try await $0.session(for: $1) }),
        ("review session", { _ = try await $0.session(for: $1, expectedEmulatorGeneration: nil, reviewRegistration: "any") }),
        ("boot", { try await $0.boot($1) }),
        ("boot with a tier", { try await $0.boot($1, options: BootOptions(serviceTier: .init(.slim))) }),
        ("check start", { try await $0.checkStart($1, options: BootOptions(serviceTier: .init(.slim))) }),
        ("service tier", { _ = try await $0.serviceTierMatches(.init(.slim), on: $1, running: true) }),
        ("shutdown", { try await $0.shutdown($1) }),
        ("shutdown with a token", { try await $0.shutdown($1, requiring: UUID()) }),
        ("rename", { try await $0.renameDevice($1, to: "Fake iPhone") }),
        ("clone", { _ = try await $0.cloneSimulator($1, name: "Fake iPhone") }),
        ("erase", { try await $0.eraseSimulator($1) }),
        ("wipe", { try await $0.wipeDeviceData($1) }),
        ("delete", { try await $0.deleteDevice($1) }),
        ("read settings", { _ = try await $0.emulatorConfiguration($1) }),
        ("configure", {
            try await $0.configureEmulator(
                $1, EmulatorConfiguration(name: "Fake iPhone", memoryMB: 4096, cores: 4, storageMB: 6144, bootOption: .coldBoot))
        }),
        ("duplicate", { _ = try await $0.duplicateDevice($1, name: "Fake iPhone") }),
        ("unpair", { try await $0.unpairDevice($1) }),
    ]

    /// The ID of an emulator is often its plain name, which a simulator may have as well, and
    /// which another emulator can get once the first is deleted.
    @Test func aTickedDeviceIsNotMistakenForAnother() throws {
        func device(_ id: DeviceID, _ kind: DeviceKind, identity: String? = nil) -> DeviceDescriptor {
            var device = DeviceDescriptor(
                id: id, name: "Checkout", kind: kind, platform: kind == .emulator ? .android : .iOS, osVersion: "18.0",
                modelName: "Test Model", state: .shutdown, backendID: "fake")
            device.emulatorIdentity = identity
            return device
        }
        let emulator = device("Checkout", .emulator, identity: "first")
        let simulator = device("00000000-0000-0000-0000-00000000A001", .simulator)
        let offer = DeviceOffer(chosen: [try #require(DeviceOffer.Chosen(emulator))])
        #expect(offer.includes(emulator))
        #expect(!offer.includes(device("Checkout", .emulator, identity: "second")))
        #expect(!offer.includes(device("Checkout", .emulator)))
        #expect(!offer.includes(simulator))
        #expect(DeviceOffer(chosen: [try #require(DeviceOffer.Chosen(simulator))]).includes(simulator))
        #expect(DeviceOffer.Chosen(device("Checkout", .emulator)) == nil)

        #expect(offer.includes(device("REAL", .physical)), "Real devices are chosen elsewhere")
        #expect(!offer.includes(newDevice: "Checkout", kind: .simulator))
        #expect(!offer.includes(newDevicesFor: .android) && !offer.includes(newDevicesFor: .iOS))
        #expect(!DeviceOffer(chosen: []).includes(emulator))
    }

    @Test func aHiddenDeviceIsAnsweredLikeOneThatDoesNotExist() async throws {
        let backend = FakeBackend(devices: FakeBackend.sampleDevices() + [Self.pixel])
        let before = try await backend.devices()
        let registry = await Self.registry(backend, offer: ["Fake iPhone"], policy: SimulatorServicePolicy(accepted: [.stock]))
        #expect(await registry.devices().map(\.id) == [Self.phone])
        backend.setFolder(URL(filePath: "/Users/someone"), for: Self.tablet)

        for hidden in before where hidden.id != Self.phone {
            for asked in [hidden.id.rawValue, hidden.name, hidden.id.rawValue.lowercased()] {
                #expect(await Self.failure { _ = try await registry.resolve(asked) } == .deviceNotFound(asked), "\(asked)")
                for request in Self.requests {
                    let answer = await Self.failure { try await request.send(registry, DeviceID(asked)) }
                    let unknown = await Self.failure { try await request.send(registry, "no-such-device") }
                    #expect(answer == .deviceNotFound(asked), "\(request.name): \(asked)")
                    #expect(unknown == .deviceNotFound("no-such-device"), "\(request.name)")
                }
                #expect(await registry.openedSession(for: DeviceID(asked)) == nil)
                #expect(await registry.deviceFolder(DeviceID(asked)) == nil)
                #expect(await registry.virtualDeviceCheck(asked, state: hidden.state) == nil)
            }
            #expect(backend.fakeSession(for: hidden.id) == nil)
        }
        #expect(await registry.registeredDevices().map(\.device.id) == [Self.phone])
        #expect(await registry.reviewDevices().map(\.device.id) == [Self.phone])
        // Nothing reached the devices themselves.
        #expect(backend.bootOptions.isEmpty)
        #expect(backend.wiped.isEmpty)
        #expect(backend.unpairings.isEmpty)
        #expect(try await backend.devices() == before)
    }

    @Test func listenersNeverHearOfAHiddenDevice() async throws {
        let backend = FakeBackend()
        let registry = await Self.registry(backend, offer: ["fake-iphone"])
        var updates = registry.deviceUpdates().makeAsyncIterator()
        #expect(await updates.next()?.map(\.id) == [Self.phone])
        try await backend.boot(Self.tablet)
        await registry.refresh()
        #expect(await registry.devices().map(\.id) == [Self.phone])
        // The only booted device it may speak of is still the one.
        #expect(try await registry.resolve(nil).id == Self.phone)
    }

    @Test func aNameSeveralDevicesShareOffersAllOfThem() async {
        var devices = FakeBackend.sampleDevices()
        devices[1].name = "fake iphone"
        let registry = await Self.registry(FakeBackend(devices: devices), offer: ["Fake iPhone"])
        #expect(Set(await registry.devices().map(\.id)) == [Self.phone, Self.tablet])
        #expect(await registry.missingOffers().isEmpty)
    }

    @Test func aMissingDeviceIsNamedAndOfferedWhenItAppears() async throws {
        let backend = FakeBackend(devices: [])
        let registry = await Self.registry(backend, offer: ["Test Pixel", "FAKE-IPAD"])
        #expect(await registry.devices().isEmpty)
        #expect(await registry.missingOffers() == ["Test Pixel", "FAKE-IPAD"])
        backend.setDevices([Self.pixel] + FakeBackend.sampleDevices())
        await registry.refresh()
        #expect(Set(await registry.devices().map(\.id)) == [Self.pixel.id, Self.tablet])
        #expect(await registry.missingOffers().isEmpty)
    }

    /// A device that is still on the Mac is not taken for a deleted one, so what is recorded about
    /// it stays until it is offered again.
    @Test func hidingADeviceIsNotDeletingIt() async throws {
        let backend = FakeBackend()
        let tablet = FakeBackend.sampleDevices()[1]
        let registry = await Self.registry(backend, offer: ["Fake iPhone"])
        #expect(await registry.confirmedMissing([tablet]).isEmpty)
        backend.setDevices([])
        await registry.refresh()
        #expect(await registry.confirmedMissing([tablet]) == [tablet.id])
    }

    @Test func aHiddenDeviceCannotMakeAnOfferedOneConflict() async {
        var twin = FakeBackend.sampleDevices(backendID: "other")[0]
        twin.name = "Another device"
        twin.kind = .emulator
        let registry = DeviceRegistry(
            backends: [FakeBackend(), FakeBackend(id: "other", devices: [twin])], offer: DeviceOffer(virtualDevices: .ios))
        await registry.refresh()
        #expect(await registry.devices().contains { $0.id == Self.phone && $0.kind == .simulator })
    }

    @Test(arguments: [
        (DeviceOffer.VirtualDevices.all, ["FAKE-IPAD", "FAKE-IPHONE", "FAKE-PHONE", "Test_Pixel"]),
        (.ios, ["FAKE-IPAD", "FAKE-IPHONE", "FAKE-PHONE"]),
        (.android, ["FAKE-PHONE", "Test_Pixel"]),
        (.none, ["FAKE-PHONE"]),
    ])
    func virtualDevicesNeverDecideAboutRealOnes(virtual: DeviceOffer.VirtualDevices, expected: [String]) async {
        let backend = FakeBackend(devices: FakeBackend.sampleDevices() + [Self.pixel])
        let registry = await Self.registry(backend, offer: nil, virtual: virtual)
        #expect(await registry.devices().map(\.id.rawValue).sorted() == expected)
    }

    // MARK: Creating

    @Test func onlyDevicesThatWouldBeOfferedCanBeCreated() async throws {
        let backend = FakeBackend(devices: FakeBackend.sampleDevices() + [Self.pixel], catalog: FakeBackend.sampleCatalogWithAndroid)
        let count = try await backend.devices().count
        let registry = await Self.registry(backend, offer: ["Fake iPad", "New iPhone"], virtual: .ios)
        #expect(await registry.catalogs().first?.catalog.templates.contains { $0.platform == .android } == false)

        func create(_ name: String, _ template: String, _ runtime: String) async throws -> DeviceDescriptor {
            try await registry.createDevice(backendID: "fake", name: name, templateID: template, runtimeID: runtime)
        }
        await #expect(throws: DeviceError.self) { _ = try await create("Other", "fake.iphone-17", "fake.ios-27-0") }
        await #expect(throws: DeviceError.self) {
            _ = try await create("New iPhone", "pixel-9", "system-images/android-36/google_apis/arm64-v8a/")
        }
        await #expect(throws: DeviceError.self) { _ = try await registry.cloneSimulator(Self.tablet, name: "Other") }
        await #expect(throws: DeviceError.self) { try await registry.renameDevice(Self.tablet, to: "Other") }
        #expect(try await backend.devices().count == count)
        #expect(await registry.devices().map(\.name) == ["Fake iPad"])

        let made = try await create("New iPhone", "fake.iphone-17", "fake.ios-27-0")
        #expect(await registry.devices().contains { $0.id == made.id })
    }

    @Test func aRenameKeepsADeviceOfferedByItsID() async throws {
        let backend = FakeBackend(devices: FakeBackend.sampleDevices() + [Self.pixel])
        let registry = await Self.registry(backend, offer: ["FAKE-IPAD", "Test Pixel"])
        try await registry.renameDevice(Self.tablet, to: "Other")
        #expect(await registry.devices().contains { $0.name == "Other" })
        // Editing an emulator can rename it too.
        var settings = try await registry.emulatorConfiguration(Self.pixel.id)
        settings.name = "Elsewhere"
        await #expect(throws: DeviceError.self) { try await registry.configureEmulator(Self.pixel.id, settings) }
        #expect(await registry.devices().contains { $0.name == "Test Pixel" })
    }

    @Test func aMacWithoutSimulatorsShowsNoneOfTheirRuntimes() async {
        let registry = await Self.registry(FakeBackend(), offer: nil, virtual: .none)
        #expect(await registry.catalogs().isEmpty)
        #expect(await Self.failure { _ = try await registry.simulatorRuntimes() } == .unsupported("simulator runtimes"))
    }

    // MARK: Service tiers

    @Test func aRefusedTierStartsNothing() async throws {
        let backend = FakeBackend()
        let registry = await Self.registry(backend, offer: nil, policy: SimulatorServicePolicy(accepted: [.stock, .lean]))
        for options in [
            BootOptions(serviceTier: .init(.slim)), BootOptions(slimChoice: true), BootOptions(slim: true),
        ] {
            #expect(await Self.failure { try await registry.boot(Self.tablet, options: options) } == .operationFailed(SimulatorServicePolicy.refusal))
            #expect(await Self.failure { try await registry.checkStart(Self.tablet, options: options) } == .operationFailed(SimulatorServicePolicy.refusal))
        }
        #expect(backend.bootOptions.isEmpty)
        try await registry.boot(Self.tablet, options: BootOptions(serviceTier: .init(.lean)))
        #expect(backend.bootOptions[Self.tablet]?.policy?.accepted == [.stock, .lean])
    }

    /// A person's emulator keeps its apps until its owner chose a tier for emulators.
    @Test func anEmulatorTakesATierOnlyWhereTheMacsOwnerChoseOne() async throws {
        let backend = FakeBackend(devices: [Self.pixel])
        let lean = SimulatorServiceTier(.lean, keep: [.maps])
        let ask = BootOptions(serviceTier: lean)
        for policy in [SimulatorServicePolicy.standard, SimulatorServicePolicy(accepted: [.stock, .lean], defaultTier: .lean)] {
            let registry = await Self.registry(backend, offer: nil, policy: policy)
            #expect(await Self.failure { try await registry.checkStart(Self.pixel.id, options: ask) } == .operationFailed(SimulatorServicePolicy.refusal))
            #expect(await Self.failure { _ = try await registry.serviceTierMatches(lean, on: Self.pixel.id, running: false) }
                == .operationFailed(SimulatorServicePolicy.refusal))
            // Without a tier it starts as ever, whatever the simulators of the Mac get.
            #expect(policy.emulatorStart(BootOptions()) == nil)
            try await registry.checkStart(Self.pixel.id, options: BootOptions())
        }

        let policy = SimulatorServicePolicy(accepted: [.stock, .lean], emulatorTier: .stock, keep: [.photos, .push])
        let registry = await Self.registry(backend, offer: nil, policy: policy)
        #expect(await Self.failure { try await registry.boot(Self.pixel.id, options: BootOptions(serviceTier: .init(.slim))) }
            == .operationFailed(SimulatorServicePolicy.refusal))
        // A feature that no emulator has.
        await #expect(throws: DeviceError.self) {
            _ = try await registry.serviceTierMatches(.init(.lean, keep: [.push]), on: Self.pixel.id, running: false)
        }
        #expect(backend.bootOptions.isEmpty)
        #expect(try await !registry.serviceTierMatches(lean, on: Self.pixel.id, running: false))
        try await registry.boot(Self.pixel.id, options: ask)
        let given = try #require(backend.bootOptions[Self.pixel.id])
        // What this Mac always keeps goes with it, of what an emulator has.
        #expect(given.policy?.emulatorStart(given)
            == .init(tier: .init(.lean, keep: [.maps, .photos]), slim: false, isExplicit: true))
        #expect(policy.emulatorStart(BootOptions()) == .init(tier: .init(.stock), slim: false, isExplicit: false))
    }

    @Test func aCallerCannotBringItsOwnPolicy() async throws {
        let backend = FakeBackend()
        var options = BootOptions()
        options.policy = SimulatorServicePolicy(disable: ["apsd"])
        try await Self.registry(backend, offer: nil).boot(Self.tablet, options: options)
        #expect(backend.bootOptions[Self.tablet] == BootOptions())
    }

    @Test func aStartTakesTheFirstChoiceThatWasMade() {
        let policy = SimulatorServicePolicy(accepted: [.stock, .lean], defaultTier: .lean, keep: [.push])
        func start(_ options: BootOptions, saved: Bool? = nil, slim: Bool = false, _ policy: SimulatorServicePolicy = policy) -> SimulatorServicePolicy.Start {
            policy.start(options, savedChoice: saved, slimByDefault: slim)
        }
        #expect(start(BootOptions(serviceTier: .init(.lean, keep: [.siri])), saved: false)
            == .init(tier: .init(.lean, keep: [.push, .siri]), slim: false, isExplicit: true))
        #expect(start(BootOptions(slimChoice: false), saved: true) == .init(tier: nil, slim: false, isExplicit: false))
        #expect(start(BootOptions(), saved: false) == .init(tier: nil, slim: false, isExplicit: false))
        // Slim was saved for the simulator before this Mac stopped accepting it.
        #expect(start(BootOptions(), saved: true) == .init(tier: .init(.lean, keep: [.push]), slim: false, isExplicit: false))
        #expect(start(BootOptions(), slim: true) == .init(tier: .init(.lean, keep: [.push]), slim: false, isExplicit: false))
        // Without any setting a start is what it was before there were settings.
        #expect(start(BootOptions(), slim: true, .standard) == .init(tier: nil, slim: true, isExplicit: false))
        #expect(start(BootOptions(slim: true), saved: false, .standard) == .init(tier: nil, slim: false, isExplicit: false))
        #expect(start(BootOptions(), .standard) == .init(tier: nil, slim: false, isExplicit: false))
        #expect(start(BootOptions(), slim: true, SimulatorServicePolicy(accepted: [.stock])) == .init(tier: nil, slim: false, isExplicit: false))
    }

    @Test func stockKeepsNothingExtra() {
        let policy = SimulatorServicePolicy(keep: [.push])
        #expect(policy.applied(to: .init(.stock)) == .init(.stock))
        #expect(policy.applied(to: .init(.slim, keep: [.siri])) == .init(.slim, keep: [.push, .siri]))
        // What this Mac always keeps wins over what a caller turns off.
        #expect(policy.applied(to: .init(.lean, except: [.push, .photos]))
            == .init(.lean, keep: [.push], except: [.photos]))
    }
}
