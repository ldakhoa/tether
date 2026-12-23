import Foundation
import Synchronization
import TetherCore
import TetherCoreTesting
import TetherSimulator

/// `-DemoLongContent YES`: the demo's running devices get what a real, well-used iPhone has:
/// many crash and spin reports with long process and file names from the last few days, and
/// about 80 apps, some with long names and bundle IDs. The names are invented (example.com-style
/// bundle IDs) or Apple's own apps. For checking that the inspector fits its column.
///
/// `-DemoDuo YES`: the demo also lists a booted iPhone Duo with the simulator's two screens, which
/// folds as one does (`FakeBackend.sampleFoldable`), drawn with Xcode's model of it when this Mac
/// has an Xcode that ships the model. For recording the fold (`-DemoFoldClip`).
///
/// Outside the unit-test host every device is one of Lakeside's (`Lakeside`): its mirror shows
/// Lakeside, and its apps, reports and log lines are Lakeside's. The names below are the test
/// host's; the demo's are Lakeside's ("iPhone Duo", "Pixel 9", "Apple Watch Series 11 (46mm)").
///
/// `-DemoAndroid YES`: the demo also lists a stopped Android emulator, "Test Pixel", for its
/// Edit… and Duplicate… sheets (`-DemoEmulatorSheet`). `-DemoAndroid running` lists it running,
/// with two snapshots for the Settings tab's Snapshots card.
///
/// `-DemoCanvas YES`: the main window opens on the device canvas with four running devices of
/// different kinds: the iPhone, the iPad (started), a watch and an Android emulator.
///
/// `-DemoFramesPerSecond <rate>`: the screens of the demo's running devices move, at that many
/// frames a second, each frame with the time it was drawn at, as a real device's video has: a bar
/// crosses the screen in equal steps (`FakeDisplay.startAnimating`). `-DemoFrameJitter
/// <milliseconds>` delivers each of those frames up to that much late, as a cable or a network
/// does. For looking at how smoothly the mirrors move, and for measuring it.
enum DemoContent {
    static let longContentKey = "DemoLongContent"
    static let duoKey = "DemoDuo"
    static let androidKey = "DemoAndroid"
    static let canvasKey = "DemoCanvas"
    static let framesPerSecondKey = "DemoFramesPerSecond"
    static let frameJitterKey = "DemoFrameJitter"

    /// Whether `-DemoCanvas` asks for the device canvas and its devices.
    static func wantsCanvas(options: LaunchOptions = .current, defaults: UserDefaults = .standard) -> Bool {
        !options.isTestHost && (options.layout.opensDeviceCanvas || defaults.bool(forKey: canvasKey))
    }

    /// The running watch `-DemoCanvas` lists.
    static func watch(backendID: String = "fake") -> DeviceDescriptor {
        DeviceDescriptor(
            id: "FAKE-WATCH", name: "Fake Apple Watch", kind: .simulator, platform: .watchOS, osVersion: "27.0",
            modelName: "Apple Watch Ultra 3 (49mm)", modelIdentifier: "Watch7,12", state: .booted, backendID: backendID
        )
    }

    /// Whether `-DemoAndroid` asks for the Android emulator.
    static func wantsAndroid(options: LaunchOptions = .current, defaults: UserDefaults = .standard) -> Bool {
        !options.isTestHost && (defaults.bool(forKey: androidKey) || wantsRunningAndroid(options: options, defaults: defaults))
    }

    /// Whether `-DemoAndroid running` asks for the emulator running.
    static func wantsRunningAndroid(options: LaunchOptions = .current, defaults: UserDefaults = .standard) -> Bool {
        !options.isTestHost && defaults.string(forKey: androidKey)?.lowercased() == "running"
    }

    /// The made-up snapshots of the running demo emulator.
    static let androidSnapshots = [
        EmulatorSnapshot(
            id: "Signed_in", name: "Signed in", createdAt: Date(timeIntervalSince1970: 1_765_000_000),
            sizeBytes: 2_098_367_553, status: .loaded),
        EmulatorSnapshot(
            id: "Fresh_install", name: "Fresh install", createdAt: Date(timeIntervalSince1970: 1_764_000_000),
            sizeBytes: 1_874_219_008),
    ]

    /// The stopped Android emulator `-DemoAndroid` lists. Its id is an AVD ID, as a real one's is.
    static func androidEmulator(backendID: String = "fake") -> DeviceDescriptor {
        DeviceDescriptor(
            id: "Test_Pixel", name: "Test Pixel", kind: .emulator, platform: .android, osVersion: "16",
            modelName: "Pixel 9", modelIdentifier: "pixel_9", state: .shutdown, backendID: backendID
        )
    }

    /// The frame rate `-DemoFramesPerSecond` asks for; nil keeps the demo's screens still.
    static func framesPerSecond(options: LaunchOptions = .current, defaults: UserDefaults = .standard) -> Double? {
        let rate = defaults.double(forKey: framesPerSecondKey)
        return !options.isTestHost && rate > 0 ? rate : nil
    }

    /// Whether `-DemoLongContent` asks for the long content.
    static func wantsLongContent(options: LaunchOptions = .current, defaults: UserDefaults = .standard) -> Bool {
        !options.isTestHost && defaults.bool(forKey: longContentKey)
    }

    /// What the demo's simulators offer in the App Actions tab: what a real simulator does, apart
    /// from editing an app's preferences, which the fake devices don't keep. The fake session
    /// records each action and performs nothing.
    static let appActions: AppActionKinds = [.pushNotifications, .permissions, .statusBar, .keychainReset]

    /// Whether `-DemoDuo` asks for the iPhone Duo.
    static func wantsDuo(options: LaunchOptions = .current, defaults: UserDefaults = .standard) -> Bool {
        !options.isTestHost && defaults.bool(forKey: duoKey)
    }

    /// Whether the demo shows Lakeside (`Lakeside`): always, except in the unit-test host, which
    /// keeps `FakeBackend`'s own devices and content.
    static func showsLakeside(options: LaunchOptions = .current) -> Bool {
        !options.isTestHost
    }

    /// The appearance the demo's devices start in: `-DemoAppearance`'s, or the Mac's.
    static func deviceAppearance(defaults: UserDefaults = .standard) -> Appearance {
        switch defaults.string(forKey: "DemoAppearance")?.lowercased() {
        case "dark": return .dark
        case "light": return .light
        default: return defaults.string(forKey: "AppleInterfaceStyle") == "Dark" ? .dark : .light
        }
    }

    /// The demo backend, with the long content and the iPhone Duo when the launch arguments ask
    /// for them. Outside the test host its devices are Lakeside's, each showing Lakeside.
    static func backend(options: LaunchOptions = .current, defaults: UserDefaults = .standard) -> any DeviceBackend {
        let lakeside = showsLakeside(options: options)
        var devices = lakeside ? Lakeside.devices() : FakeBackend.sampleDevices()
        if wantsDuo(options: options, defaults: defaults) {
            devices.append(lakeside ? Lakeside.duo() : FakeBackend.sampleFoldable())
        }
        let canvas = wantsCanvas(options: options, defaults: defaults)
        let running = canvas || wantsRunningAndroid(options: options, defaults: defaults)
        if canvas {
            if let iPad = devices.firstIndex(where: { $0.platform == .iPadOS }) { devices[iPad].state = .booted }
            devices.insert(lakeside ? Lakeside.watch() : watch(), at: min(2, devices.count))
        }
        if canvas || wantsAndroid(options: options, defaults: defaults) {
            var emulator = lakeside ? Lakeside.emulator() : androidEmulator()
            if running { emulator.state = .booted }
            devices.append(emulator)
        }
        let appearance = deviceAppearance(defaults: defaults)
        let fake = FakeBackend(devices: devices, simulatorAppActions: appActions) { device in
            if lakeside {
                let session = Lakeside.session(for: device, appearance: appearance)
                if device.platform == .android, running { session.setSnapshots(androidSnapshots) }
                return session
            }
            if device.platform == .watchOS {
                return FakeSession(device: device, pixelSize: CGSize(width: 410, height: 502), scale: 2)
            }
            guard running, device.id.rawValue == "Test_Pixel" else { return nil }
            // On the canvas the emulator has a Pixel's tall screen, to stand apart from the iPhone.
            let session = canvas
                ? FakeSession(device: device, pixelSize: CGSize(width: 1080, height: 2424), scale: 2.625)
                : FakeSession(device: device)
            session.setSnapshots(androidSnapshots)
            return session
        }
        if let rate = framesPerSecond(options: options, defaults: defaults) {
            fake.setAnimation(
                framesPerSecond: rate, jitterMilliseconds: defaults.double(forKey: frameJitterKey), stampsFrames: true
            )
        }
        guard wantsLongContent(options: options, defaults: defaults) else { return fake }
        return LongContentBackend(base: fake)
    }

    /// Lets the mirror draw the demo's iPhone Duo with Xcode's model of it, read from the Xcode
    /// the simulators would run from, as a live Tether does once its simulators are up. Without
    /// that Xcode, or a model in it, the Duo is drawn in 2D.
    static func useXcodesFoldableModel() {
        Task.detached(priority: .utility) {
            guard let developer = await SimulatorBackend.installedDeveloperDirectory(),
                  FileManager.default.fileExists(atPath: FoldableModelLocator.modelURL(developerDirectory: developer).path)
            else { return }
            await MainActor.run { FoldableModelLocator.developerDirectory = developer }
        }
    }

    /// Crash and spin reports from widget extensions and other long-named processes, newest
    /// first: seconds, hours and days old.
    static func reports(now: Date = Date()) -> [DiagnosticReport] {
        let processes: [(name: String, bundleID: String, age: TimeInterval)] = [
            ("ExampleDesktopWidgetExtension", "com.example.desktop.widgets", 30),
            ("ExampleCompanionNotificationSvc", "com.example.companion.notifications", 21 * 3600),
            ("ExampleTravelPlannerWidgetsExt", "com.example.travel.planner.widgets", 27 * 3600),
            ("ExampleDesktopWidget", "com.example.desktop", 2 * 86_400),
            ("LakesideDemo", Lakeside.bundleID, 2 * 86_400 + 3600),
            ("ExampleFieldServiceCompanion", "com.example.enterprise.fieldservice", 3 * 86_400),
            ("ExampleDesktopWidgetExtension", "com.example.desktop.widgets", 4 * 86_400),
            ("Recipes", "com.example.Recipes", 5 * 86_400),
        ]
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd-HHmmss"
        var reports: [DiagnosticReport] = []
        // Five rounds a week apart, as a phone that has been in use for a month has.
        let rounds = (0..<5).flatMap { round in
            processes.map { ($0.name, $0.bundleID, $0.age + Double(round) * 7 * 86_400) }
        }
        for (index, process) in rounds.enumerated() {
            let (name, bundleID, age) = process
            let date = now.addingTimeInterval(-age)
            let stem = "\(name)-\(formatter.string(from: date)).000"
            reports.append(DiagnosticReport(
                id: "\(stem).ips", kind: .crash, name: "\(stem).ips", processName: name,
                bundleID: bundleID, date: date
            ))
            if index.isMultiple(of: 2) {
                let spinDate = date.addingTimeInterval(-600)
                let spinStem = "\(name)-\(formatter.string(from: spinDate)).000"
                reports.append(DiagnosticReport(
                    id: "\(spinStem).spin", kind: .hang, name: "\(spinStem).spin", processName: name,
                    bundleID: bundleID, date: spinDate
                ))
            }
        }
        reports.append(DiagnosticReport(
            id: "JetsamEvent-diagnostic.ips", kind: .diagnostic, name: "JetsamEvent-2026-12-01-090000.ips",
            processName: "JetsamEvent", date: now.addingTimeInterval(-3 * 86_400)
        ))
        return reports
    }

    /// Four developer apps and about 76 others: Apple's apps and invented ones.
    static func apps() -> [AppInfo] {
        let developer = [
            AppInfo(bundleID: Lakeside.bundleID, name: Lakeside.name, version: Lakeside.version, isDeveloperApp: true),
            AppInfo(bundleID: "com.example.Recipes", name: "Recipes", version: "3.0", isDeveloperApp: true),
            AppInfo(
                bundleID: "com.example.travel.planner.companion.internal-beta", name: "Example Travel Planner Companion",
                version: "0.9", isDeveloperApp: true
            ),
            AppInfo(bundleID: "com.example.widgetlab", name: "Widget Lab", version: "1.0", isDeveloperApp: true),
        ]
        let apple: [(String, String)] = [
            ("App Store", "com.apple.AppStore"), ("Books", "com.apple.iBooks"), ("Calculator", "com.apple.calculator"),
            ("Calendar", "com.apple.mobilecal"), ("Camera", "com.apple.camera"), ("Clock", "com.apple.mobiletimer"),
            ("Compass", "com.apple.compass"), ("Contacts", "com.apple.MobileAddressBook"),
            ("FaceTime", "com.apple.facetime"), ("Files", "com.apple.DocumentsApp"), ("Find My", "com.apple.findmy"),
            ("Fitness", "com.apple.Fitness"), ("Freeform", "com.apple.freeform"), ("Health", "com.apple.Health"),
            ("Home", "com.apple.Home"), ("Journal", "com.apple.journal"), ("Magnifier", "com.apple.Magnifier"),
            ("Mail", "com.apple.mobilemail"), ("Maps", "com.apple.Maps"), ("Measure", "com.apple.measure"),
            ("Messages", "com.apple.MobileSMS"), ("Music", "com.apple.Music"), ("Notes", "com.apple.mobilenotes"),
            ("Passwords", "com.apple.Passwords"), ("Phone", "com.apple.mobilephone"), ("Photos", "com.apple.mobileslideshow"),
            ("Podcasts", "com.apple.podcasts"), ("Preview", "com.apple.Preview"), ("Reminders", "com.apple.reminders"),
            ("Safari", "com.apple.mobilesafari"), ("Settings", "com.apple.Preferences"), ("Shortcuts", "com.apple.shortcuts"),
            ("Stocks", "com.apple.stocks"), ("Tips", "com.apple.tips"), ("Translate", "com.apple.Translate"),
            ("TV", "com.apple.tv"), ("Voice Memos", "com.apple.VoiceMemos"), ("Wallet", "com.apple.Passbook"),
            ("Weather", "com.apple.weather"),
        ]
        let invented: [(String, String)] = [
            ("Example Bank", "com.example.bank"), ("Example Bank Business", "com.example.bank.business"),
            ("Café Finder", "com.example.cafe-finder"), ("Crème Brûlée Recipes", "com.example.creme-brulee"),
            ("Zürich Transit", "com.example.zurich-transit"), ("Example Pizza", "com.example.pizza"),
            ("Example Enterprise Field Service Companion", "com.example.enterprise.fieldservice.companion.production"),
            ("Sample Weather Pro", "com.example.sample.weather.pro"), ("Example Chat", "com.example.chat"),
            ("Example Photo Editor", "com.example.photo-editor"), ("Example Podcasts Plus", "com.example.podcasts.plus"),
            ("Example Fitness Coach", "com.example.fitness.coach"), ("Example Language Tutor", "com.example.language.tutor"),
            ("Example Grocery List", "com.example.groceries"), ("Example Ride", "com.example.ride"),
            ("Example Airline", "com.example.airline"), ("Example Hotel Stays", "com.example.hotel.stays"),
            ("Example Parking", "com.example.parking"), ("Example Scanner", "com.example.scanner"),
            ("Example Password Vault for Teams and Families", "com.example.password-vault.teams-and-families"),
            ("Example Meditation", "com.example.meditation"), ("Example Sleep Sounds", "com.example.sleep.sounds"),
            ("Example Budget", "com.example.budget"), ("Example Invoices", "com.example.invoices"),
            ("Example Smart Home Bridge Configuration Utility", "com.example.smarthome.bridge.configuration.utility"),
            ("Example Calendar Sync", "com.example.calendar.sync"), ("Example News", "com.example.news"),
            ("Example Radio", "com.example.radio"), ("Example Puzzles", "com.example.puzzles"),
            ("Example Chess", "com.example.chess"), ("Example Sketchbook", "com.example.sketchbook"),
            ("Example Recipes Plus", "com.example.recipes.plus"), ("Example Plant Care", "com.example.plantcare"),
            ("Example Pet Vet", "com.example.petvet"), ("Example Library", "com.example.library"),
            ("Example Museum Guide", "com.example.museum.guide"), ("Example Train Tickets", "com.example.train.tickets"),
        ]
        return developer
            + apple.map { AppInfo(bundleID: $0.1, name: $0.0, version: "26.3", isSystemApp: true) }
            + invented.map { AppInfo(bundleID: $0.1, name: $0.0, version: "2.4") }
    }
}

/// The fake backend, whose sessions get `DemoContent`'s reports and apps when they open.
final class LongContentBackend: DeviceBackend {
    private let base: FakeBackend
    private let seeded = Mutex<Set<DeviceID>>([])

    init(base: FakeBackend) { self.base = base }

    var id: String { base.id }
    var displayName: String { base.displayName }
    var supportsDeviceManagement: Bool { base.supportsDeviceManagement }

    func availability() async -> BackendAvailability { await base.availability() }
    func devices() async throws -> [DeviceDescriptor] { try await base.devices() }
    func deviceChanges() -> AsyncStream<[DeviceDescriptor]> { base.deviceChanges() }
    func boot(_ id: DeviceID) async throws { try await base.boot(id) }
    func boot(_ id: DeviceID, options: BootOptions) async throws { try await base.boot(id, options: options) }
    func shutdown(_ id: DeviceID) async throws { try await base.shutdown(id) }
    func catalog() async throws -> DeviceCatalog { try await base.catalog() }

    func createDevice(name: String, templateID: DeviceTemplate.ID, runtimeID: OSRuntime.ID) async throws -> DeviceDescriptor {
        try await base.createDevice(name: name, templateID: templateID, runtimeID: runtimeID)
    }

    func renameDevice(_ id: DeviceID, to name: String) async throws { try await base.renameDevice(id, to: name) }
    func deleteDevice(_ id: DeviceID) async throws { try await base.deleteDevice(id) }
    func deviceFolder(_ id: DeviceID) async -> URL? { await base.deviceFolder(id) }
    func wipeDeviceData(_ id: DeviceID) async throws { try await base.wipeDeviceData(id) }
    func eraseSimulator(_ id: DeviceID) async throws { try await base.eraseSimulator(id) }

    func cloneSimulator(_ id: DeviceID, name: String) async throws -> DeviceDescriptor {
        try await base.cloneSimulator(id, name: name)
    }

    func emulatorConfiguration(_ id: DeviceID) async throws -> EmulatorConfiguration {
        try await base.emulatorConfiguration(id)
    }

    func configureEmulator(_ id: DeviceID, _ configuration: EmulatorConfiguration) async throws {
        try await base.configureEmulator(id, configuration)
    }

    func duplicateDevice(
        _ id: DeviceID, name: String, progress: @escaping @Sendable (Double) -> Void
    ) async throws -> DeviceDescriptor {
        try await base.duplicateDevice(id, name: name, progress: progress)
    }

    func openSession(for id: DeviceID) async throws -> any DeviceSession {
        let session = try await base.openSession(for: id)
        if let fake = session as? FakeSession, seeded.withLock({ $0.insert(id).inserted }) {
            fake.setReports(DemoContent.reports())
            fake.setApps(DemoContent.apps())
        }
        return session
    }
}
