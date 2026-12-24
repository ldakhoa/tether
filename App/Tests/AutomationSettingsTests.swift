import Foundation
import Testing
import TetherCore
import TetherCoreTesting
import TetherHost
@testable import Tether

/// Settings ▸ Automation and the passcode in the banner, on a fake lock. Never the Keychain:
/// the store is in memory, and the mode goes to a defaults suite of the test's own.
@MainActor
struct AutomationSettingsTests {
    static let secret = "1357"
    nonisolated static let pixel = DeviceDescriptor(
        id: "PIXEL", name: "Test Pixel", kind: .emulator, platform: .android, osVersion: "10",
        modelName: "Pixel 5", modelIdentifier: nil, state: .booted, backendID: "android"
    )
    static let simulator = DeviceDescriptor(
        id: "SIM", name: "Test Simulator", kind: .simulator, platform: .iOS, osVersion: "26.3",
        modelName: "iPhone 17", modelIdentifier: nil, state: .booted, backendID: "simulator"
    )

    /// A suite that is removed when the test ends.
    final class ScratchDefaults {
        let name = "AutomationSettingsTests-\(UUID().uuidString)"
        let defaults: UserDefaults

        init() {
            defaults = UserDefaults(suiteName: name)!
            defaults.removePersistentDomain(forName: name)
        }

        deinit {
            defaults.removePersistentDomain(forName: name)
            // The empty domain still leaves its file behind.
            try? FileManager.default.removeItem(at: URL.libraryDirectory.appending(path: "Preferences/\(name).plist"))
        }
    }

    struct Setup {
        let center: HandoffCenter
        let store: InMemoryPasscodeStore
        let unlocker: FakeUnlocker
        let settings: AutomationSettings
    }

    private func setup(
        saved: String? = secret, defaults: UserDefaults? = nil, unlocker: FakeUnlocker = FakeUnlocker(correct: secret),
        keypad: (any RequestPasscodes)? = nil
    ) -> Setup {
        let center = HandoffCenter()
        let store = InMemoryPasscodeStore()
        if let saved, let passcode = Passcode(saved) { store.save(passcode, for: Self.pixel.id, deviceName: Self.pixel.name) }
        let automation = DeviceAutomation(
            store: store, person: center, unlockers: { [id = Self.pixel.id] in $0 == id ? unlocker : nil },
            entry: { PasscodeEntry(unlocker: $0, settleTimeout: .milliseconds(300), checkInterval: .milliseconds(10)) }
        )
        let settings = AutomationSettings(automation: automation, handoffs: center, store: defaults, keypad: keypad)
        return Setup(center: center, store: store, unlocker: unlocker, settings: settings)
    }

    private func lockedRequest(on device: DeviceDescriptor = pixel) -> HandoffRequest {
        HandoffRequest(deviceID: device.id, reason: .deviceLocked, message: "\(device.name) is locked.")
    }

    /// An agent's request the centre shows, and the task waiting for its answer.
    private func ask(_ request: HandoffRequest, on center: HandoffCenter) async throws -> (HandoffCenter.Item, Task<HandoffOutcome, Never>) {
        let waiting = Task { await center.requestUser(request) }
        for _ in 0..<200 where center.items.isEmpty { try await Task.sleep(for: .milliseconds(5)) }
        return (try #require(center.items.first), waiting)
    }

    // MARK: Mode

    @Test func startsByAsking() {
        let scratch = ScratchDefaults()
        #expect(setup(defaults: scratch.defaults).settings.mode == .ask)
        #expect(setup().settings.mode == .ask)
    }

    @Test func untilQuitDoesNotSurviveANewModel() {
        let scratch = ScratchDefaults()
        let first = setup(defaults: scratch.defaults).settings
        first.setMode(.untilQuit)
        #expect(first.mode == .untilQuit)
        #expect(first.automation.mode == .untilQuit)
        #expect(scratch.defaults.object(forKey: Preferences.automationMode) == nil)
        #expect(setup(defaults: scratch.defaults).settings.mode == .ask)

        first.setMode(.always)
        let second = setup(defaults: scratch.defaults).settings
        #expect(second.mode == .always)
        #expect(second.automation.mode == .always)

        second.setMode(.ask)
        #expect(scratch.defaults.object(forKey: Preferences.automationMode) == nil)
        #expect(setup(defaults: scratch.defaults).settings.mode == .ask)
    }

    // MARK: The banner

    @Test func offeredOnlyForWhatTetherCanDo() {
        let setup = setup()
        let locked = HandoffCenter.Item(request: lockedRequest(), title: "Unlock needed", origin: .agent)
        #expect(setup.settings.offer(for: locked, device: Self.pixel) == HandoffAutomationOffer(hasSavedPasscode: true))
        let faceID = HandoffCenter.Item(
            request: HandoffRequest(deviceID: Self.pixel.id, reason: .authentication, message: "The device shows “Face ID”."),
            title: "Face ID needed", origin: .prompt
        )
        #expect(setup.settings.offer(for: faceID, device: Self.pixel) == nil)
        let onSimulator = HandoffCenter.Item(request: lockedRequest(on: Self.simulator), title: "Unlock needed", origin: .agent)
        #expect(setup.settings.offer(for: onSimulator, device: Self.simulator) == nil)
        let yourTurn = HandoffCenter.Item(
            request: HandoffRequest(deviceID: Self.pixel.id, reason: .agentRequest, message: "Sign in."), title: "Your turn", origin: .agent
        )
        #expect(setup.settings.offer(for: yourTurn, device: Self.pixel) == nil)
        setup.settings.remove(Self.pixel.id)
        #expect(setup.settings.offer(for: locked, device: Self.pixel)?.hasSavedPasscode == false)
    }

    /// The mirror's Unlock keypad, with a passcode saved.
    private struct Keypad: RequestPasscodes {
        let saved: PersonRequest.PasscodeOffer.Saved
        let unlocker: FakeUnlocker
        func offer(for device: DeviceDescriptor) async -> PersonRequest.PasscodeOffer { .init(canRemember: false, saved: saved) }
        func enter(
            _ passcode: Passcode, for action: DeviceAutomation.Action, on device: DeviceDescriptor, remembering: Bool
        ) async -> DeviceAutomation.Outcome { .unsupported }
        func useSaved(
            for action: DeviceAutomation.Action, on device: DeviceDescriptor, by client: String?,
            allowingWithoutTouchID: @escaping @Sendable () -> Bool
        ) async -> DeviceAutomation.Outcome {
            guard client == nil, allowingWithoutTouchID() else { return .failed("not the person at this Mac") }
            try? await unlocker.type(Passcode(AutomationSettingsTests.secret)!) {}
            return .done
        }
    }

    @Test func thePasscodeOfTheUnlockKeypadIsUsedWhereAutomationHasNone() async throws {
        let unlocker = FakeUnlocker(correct: Self.secret)
        let setup = setup(saved: nil, unlocker: unlocker, keypad: Keypad(saved: .touchID, unlocker: unlocker))
        let (item, waiting) = try await ask(lockedRequest(), on: setup.center)
        #expect(setup.settings.offer(for: item, device: Self.pixel)?.hasSavedPasscode == false)
        await setup.settings.refreshKeypad(for: Self.pixel)
        #expect(setup.settings.offer(for: item, device: Self.pixel)
            == HandoffAutomationOffer(hasSavedPasscode: true, isKeypads: true, asksForTouchID: true))
        await setup.settings.enterPasscode(.init(), for: item, device: Self.pixel)
        #expect(unlocker.typed == [Self.secret])
        #expect(await waiting.value == .done)
        // Automation did not get a copy, which would open without Touch ID.
        #expect(setup.store.saved().isEmpty)
    }

    @Test(arguments: [AutomationMode.always, .untilQuit])
    func letTetherDoItSetsTheModeAndUnlocks(_ mode: AutomationMode) async throws {
        let scratch = ScratchDefaults()
        let setup = setup(defaults: scratch.defaults)
        let (item, waiting) = try await ask(lockedRequest(), on: setup.center)
        await setup.settings.letTetherDoIt(item, device: Self.pixel, mode: mode)
        #expect(setup.settings.mode == mode)
        #expect(setup.settings.automation.mode == mode)
        #expect(setup.unlocker.locked == false)
        #expect(await waiting.value == .done)
        #expect(setup.center.items.isEmpty)
        #expect((scratch.defaults.string(forKey: Preferences.automationMode) == "always") == (mode == .always))
    }

    @Test(arguments: [true, false])
    func aTypedPasscodeIsKeptOnlyWhenAskedTo(_ remembers: Bool) async throws {
        let setup = setup(saved: nil)
        let (item, waiting) = try await ask(lockedRequest(), on: setup.center)
        await setup.settings.enterPasscode(.init(typed: Self.secret, remembers: remembers), for: item, device: Self.pixel)
        #expect(setup.settings.mode == .ask)
        #expect(setup.settings.saved.map(\.deviceID) == (remembers ? [Self.pixel.id] : []))
        #expect(setup.unlocker.typed == [Self.secret])
        #expect(await waiting.value == .done)
    }

    @Test func aWrongPasscodeIsNotKeptAndTheRequestStays() async throws {
        let setup = setup(saved: nil)
        let (item, waiting) = try await ask(lockedRequest(), on: setup.center)
        await setup.settings.enterPasscode(
            .init(typed: "0000", remembers: true, mode: .always), for: item, device: Self.pixel
        )
        #expect(setup.unlocker.typed == ["0000"])
        #expect(setup.settings.mode == .ask)
        #expect(setup.center.entering.isEmpty)
        #expect(setup.settings.saved.isEmpty)
        #expect(setup.store.saved().isEmpty)
        let failure = try #require(setup.settings.failures[item.id])
        #expect(failure.contains("didn’t work"))
        #expect(!failure.contains("0000"))
        #expect(setup.center.items.map(\.id) == [item.id])
        setup.center.answer(item.id, with: .declined)
        #expect(await waiting.value == .declined)
    }

    @Test func aPasscodeEnteredFromAPageIsNotEnteredHereToo() async throws {
        let setup = setup()
        let (item, waiting) = try await ask(lockedRequest(), on: setup.center)
        #expect(setup.center.beginEntering(item.id) != nil)
        #expect(setup.settings.offer(for: item, device: Self.pixel)?.isWorking == true)
        await setup.settings.enterPasscode(.init(typed: "0000"), for: item, device: Self.pixel)
        #expect(setup.unlocker.typed.isEmpty)

        setup.center.endEntering(item.id)
        #expect(setup.settings.offer(for: item, device: Self.pixel)?.isWorking == false)
        await setup.settings.enterPasscode(.init(), for: item, device: Self.pixel)
        #expect(setup.unlocker.typed == [Self.secret])
        #expect(await waiting.value == .done)
    }

    @Test func nothingShownHoldsThePasscode() async throws {
        let setup = setup()
        let (item, waiting) = try await ask(lockedRequest(), on: setup.center)
        await setup.settings.letTetherDoIt(item, device: Self.pixel, mode: .untilQuit)
        _ = await waiting.value
        var shown = setup.settings.saved.map { "\($0) \($0.deviceName)" }
        shown += setup.settings.failures.values
        shown += [setup.settings.storeError ?? "", AutomationSettings.footer]
        shown += [.done, .doneNotSaved, .noPasscode, .unsupported, .rejected].compactMap { AutomationSettings.failure($0, deviceName: "Test Pixel") }
        var dumped = ""
        dump(setup.settings, to: &dumped)
        shown.append(dumped)
        for text in shown { #expect(!text.contains(Self.secret), "\(text)") }
    }

    // MARK: The notification

    @Test func theNotificationOffersItWithASavedPasscode() async throws {
        let setup = setup()
        let fake = FakeHandoffNotificationCenter(permission: .allowed)
        let notifier = HandoffNotifier(center: fake)
        notifier.offersAutomation = { item in
            setup.settings.offer(for: item, device: Self.pixel)?.hasSavedPasscode == true
        }
        var chosen: [AutomationMode] = []
        notifier.letTetherDoIt = { _, mode in chosen.append(mode) }
        let item = HandoffCenter.Item(request: lockedRequest(), title: "Unlock needed", origin: .agent)
        let content = notifier.content(for: item)
        #expect(content.offersAutomation)
        #expect(!content.body.contains(Self.secret))
        notifier.handle(item.id, item.deviceID, .allowThisSession)
        notifier.handle(item.id, item.deviceID, .allowAlways)
        #expect(chosen == [.untilQuit, .always])
        #expect(HandoffNotificationAction.automationActions.first?.title == "Let Tether Do It This Session")

        setup.settings.remove(Self.pixel.id)
        #expect(!notifier.content(for: item).offersAutomation)
    }

    // MARK: Settings search

    @Test func searchFindsThePane() {
        var navigation = SettingsNavigation()
        for query in ["automation", "passcode", "unlock", "keychain"] {
            navigation.search(query)
            #expect(navigation.visiblePanes.contains(.automation), "\(query)")
        }
        #expect(SettingsPane.allCases.firstIndex(of: .automation) == SettingsPane.allCases.firstIndex(of: .agents).map { $0 + 1 })
        #expect(SettingsPane(identifier: "automation") == .automation)
    }
}
