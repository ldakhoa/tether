import CoreGraphics
import CoreText
import Foundation
import ImageIO
import IOSurface
import Synchronization
import TetherCore

/// An in-memory backend for tests and SwiftUI previews. No Xcode or device needed.
public final class FakeBackend: DeviceBackend {
    public let id: String
    public let displayName: String

    private struct State {
        var folders: [DeviceID: URL] = [:]
        var createdFolders: URL?
        var bootOptions: [DeviceID: BootOptions] = [:]
        var wiped: [DeviceID] = []
        var configurations: [DeviceID: EmulatorConfiguration] = [:]
        var devices: [DeviceDescriptor]
        var listingFailed = false
        var sessions: [DeviceID: FakeSession] = [:]
        var createdCount = 0
        var unpairings: [Unpairing] = []
        var unpairFailure: DeviceError?
        var pairings: [DeviceID] = []
        var pairFailure: DeviceError?
        /// Frames a second the displays of new sessions animate at (see `animateDisplays`); nil for still ones.
        var animationFramesPerSecond: Double?
        /// How late, at most, those frames are delivered (see `FakeDisplay.startAnimating`).
        var animationJitterMilliseconds: Double = 0
        /// Whether those frames carry the time they were drawn at (see `FakeDisplay.startAnimating`).
        var animationStampsFrames = false
        /// Frames withheld together twice a second (see `FakeDisplay.startAnimating`).
        var animationBurstFrames = 0
        /// Whether they show noise instead of rows (see `FakeDisplay.startAnimating`).
        var animationGrain = false
        /// What `simulatorRuntimes` lists; nil answers that this backend has none.
        var runtimes: [SimulatorRuntimeCache]?
        /// The runtimes `buildSharedCache` built, in order.
        var builtRuntimes: [String] = []
        var buildFailure: DeviceError?

        func stoppedSimulator(_ id: DeviceID) throws -> DeviceDescriptor {
            guard let device = devices.first(where: { $0.id == id }) else { throw DeviceError.deviceNotFound(id.rawValue) }
            guard device.kind == .simulator, device.platform != .android, device.state == .shutdown else {
                throw DeviceError.unsupported("cloning or erasing this device")
            }
            return device
        }
    }

    /// One call to `unpairDevice`, with whether the device's session had been closed by then.
    public struct Unpairing: Hashable, Sendable {
        public var id: DeviceID
        /// Nil when the device had no session.
        public var sessionWasClosed: Bool?

        public init(id: DeviceID, sessionWasClosed: Bool? = nil) {
            self.id = id
            self.sessionWasClosed = sessionWasClosed
        }
    }

    private let state: Mutex<State>
    private let changes: Broadcaster<[DeviceDescriptor]>
    private let simulatorAppActions: AppActionKinds
    private let makeSession: (@Sendable (DeviceDescriptor) -> FakeSession?)?
    private let deviceCatalog: DeviceCatalog
    private let useSimulatorUUIDs: Bool
    private let foldDuration: Duration

    /// `simulatorAppActions` is what the sessions of its simulators offer as app actions (see
    /// `FakeSession.setAppActions`); phones and emulators offer none, as real ones do. `catalog` is
    /// what it can create (`sampleCatalogWithAndroid` adds Android profiles and system images).
    /// `foldDuration` is how long a fold of its iPhone Duo takes to return.
    public init(
        id: String = "fake", displayName: String = "Fake Devices", devices: [DeviceDescriptor]? = nil,
        simulatorAppActions: AppActionKinds = [], catalog: DeviceCatalog = FakeBackend.sampleCatalog,
        useSimulatorUUIDs: Bool = false, foldDuration: Duration = .milliseconds(600),
        makeSession: (@Sendable (DeviceDescriptor) -> FakeSession?)? = nil
    ) {
        let devices = devices ?? Self.sampleDevices(backendID: id)
        self.deviceCatalog = catalog
        self.useSimulatorUUIDs = useSimulatorUUIDs
        self.foldDuration = foldDuration
        self.id = id
        self.displayName = displayName
        self.simulatorAppActions = simulatorAppActions
        self.makeSession = makeSession
        self.state = Mutex(State(devices: devices))
        self.changes = Broadcaster(delivery: .latestOnly, replaysLatest: true, initial: devices)
    }

    /// One booted iPhone, one shut-down iPad and one unavailable physical phone.
    public static func sampleDevices(backendID: String = "fake") -> [DeviceDescriptor] {
        [
            DeviceDescriptor(
                id: "FAKE-IPHONE", name: "Fake iPhone", kind: .simulator, platform: .iOS, osVersion: "26.3",
                modelName: "iPhone 17", modelIdentifier: "iPhone18,3", state: .booted, backendID: backendID
            ),
            DeviceDescriptor(
                id: "FAKE-IPAD", name: "Fake iPad", kind: .simulator, platform: .iPadOS, osVersion: "26.3",
                modelName: "iPad (A16)", modelIdentifier: "iPad15,7", state: .shutdown, backendID: backendID
            ),
            DeviceDescriptor(
                id: "FAKE-PHONE", name: "Fake Phone", kind: .physical, platform: .iOS, osVersion: "27.1",
                modelName: "iPhone 18 Pro", modelIdentifier: "iPhone19,2", state: .unavailable, backendID: backendID,
                unavailabilityReason: "Locked", serialNumber: "FAKESERIAL0"
            ),
        ]
    }

    /// A booted iPhone Duo simulator. Its session has a cover and an inner screen and folds (see
    /// `FakeSession.iPhoneDuo`). Not among `sampleDevices`: pass it in `devices` to list it.
    public static func sampleFoldable(backendID: String = "fake") -> DeviceDescriptor {
        DeviceDescriptor(
            id: "FAKE-IPHONE-DUO", name: "Fake iPhone Duo", kind: .simulator, platform: .iOS, osVersion: "27.1",
            modelName: "iPhone Duo", modelIdentifier: Self.duoModelIdentifier, state: .booted, backendID: backendID
        )
    }

    /// The model identifier the fake iPhone Duo reports, as the simulator does.
    private static let duoModelIdentifier = "iPhone19,4"

    public func devices() async throws -> [DeviceDescriptor] {
        await listingGate.wait()
        return try state.withLock { state in
            if state.listingFailed { throw DeviceError.backendUnavailable("Device list unavailable.") }
            return state.devices
        }
    }

    public func failListings(_ fail: Bool) {
        state.withLock { $0.listingFailed = fail }
    }

    /// Makes `devices()` wait, as a backend that is slow to list does, until `releaseListings()`.
    public func holdListings() { listingGate.close() }

    /// Lets the listings that are waiting, and every later one, answer.
    public func releaseListings() { listingGate.open() }

    private let listingGate = ListingGate()

    /// A gate that is open until closed; whoever waits at a closed gate goes on when it opens.
    private final class ListingGate: Sendable {
        private struct Gate { var closed = false; var waiting: [CheckedContinuation<Void, Never>] = [] }
        private let gate = Mutex(Gate())

        func close() { gate.withLock { $0.closed = true } }

        func open() {
            let waiting = gate.withLock { gate -> [CheckedContinuation<Void, Never>] in
                gate.closed = false
                defer { gate.waiting = [] }
                return gate.waiting
            }
            for continuation in waiting { continuation.resume() }
        }

        func wait() async {
            await withCheckedContinuation { continuation in
                let proceed = gate.withLock { gate -> Bool in
                    guard gate.closed else { return true }
                    gate.waiting.append(continuation)
                    return false
                }
                if proceed { continuation.resume() }
            }
        }
    }

    public func deviceChanges() -> AsyncStream<[DeviceDescriptor]> {
        changes.stream()
    }

    public func boot(_ id: DeviceID) async throws {
        try await boot(id, options: BootOptions())
    }

    /// The options each device was last booted with.
    public var bootOptions: [DeviceID: BootOptions] { state.withLock { $0.bootOptions } }

    public func boot(_ id: DeviceID, options: BootOptions) async throws {
        state.withLock { $0.bootOptions[id] = options }
        try update(id) { device in
            device.state = .booted
            device.unavailabilityReason = nil
            device.serviceTier = options.serviceTier
            device.isSlim = options.serviceTier.map { $0.name != .stock } ?? options.slimChoice ?? options.slim
            // A cache built while the simulator was stopped, or before this boot, is in use now.
            if device.sharedCache == .restartNeeded { device.sharedCache = .present }
        }
    }

    public func shutdown(_ id: DeviceID) async throws {
        try update(id) { device in
            device.state = .shutdown
            device.unavailabilityReason = nil
            device.isSlim = false
            device.serviceTier = nil
        }
        state.withLock { _ = $0.sessions.removeValue(forKey: id) }
    }

    public var supportsDeviceManagement: Bool { true }

    public static let sampleCatalog = DeviceCatalog(
        templates: [
            DeviceTemplate(id: "fake.iphone-17", name: "iPhone 17", platform: .iOS, modelIdentifier: "iPhone18,3"),
            DeviceTemplate(id: "fake.iphone-18-pro", name: "iPhone 18 Pro", platform: .iOS, modelIdentifier: "iPhone19,2"),
            DeviceTemplate(id: "fake.ipad-a16", name: "iPad (A16)", platform: .iPadOS, modelIdentifier: "iPad15,7"),
        ],
        runtimes: [
            OSRuntime(id: "fake.ios-27-0", name: "iOS 27.0", platform: .iOS, version: "27.0"),
            OSRuntime(
                id: "fake.ios-26-3", name: "iOS 26.3", platform: .iOS, version: "26.3",
                supportedTemplateIDs: ["fake.iphone-17", "fake.ipad-a16"]
            ),
        ]
    )

    /// `sampleCatalog` with two made-up Android device profiles and a made-up system image, as an
    /// Android SDK's would be listed.
    public static let sampleCatalogWithAndroid = DeviceCatalog(
        templates: sampleCatalog.templates + [
            DeviceTemplate(id: "pixel-9", name: "Pixel 9 (1080 × 2424, 420 dpi)", platform: .android, modelIdentifier: "pixel_9"),
            DeviceTemplate(id: "tablet", name: "Tablet (1600 × 2560, 320 dpi)", platform: .android, modelIdentifier: "pixel_c"),
        ],
        runtimes: sampleCatalog.runtimes + [
            OSRuntime(
                id: "system-images/android-36/google_apis/arm64-v8a/", name: "Android 16 (API 36) · Google APIs",
                platform: .android, version: "16"),
        ]
    )

    public func catalog() async throws -> DeviceCatalog { deviceCatalog }

    public func createDevice(name: String, templateID: DeviceTemplate.ID, runtimeID: OSRuntime.ID) async throws -> DeviceDescriptor {
        let catalog = deviceCatalog
        guard let template = catalog.templates.first(where: { $0.id == templateID }) else {
            throw DeviceError.operationFailed("There is no device type \(templateID).")
        }
        guard let runtime = catalog.runtimes.first(where: { $0.id == runtimeID }) else {
            throw DeviceError.operationFailed("There is no OS \(runtimeID).")
        }
        let isAndroid = template.platform == .android
        // An emulator's id is its AVD ID, made from the name as Tether makes one.
        let avdID = name.split(whereSeparator: { !($0.isASCII && ($0.isLetter || $0.isNumber || "._-".contains($0))) })
            .joined(separator: "_")
        if isAndroid, !avdID.contains(where: { $0.isASCII && ($0.isLetter || $0.isNumber) }) {
            throw DeviceError.operationFailed("An Android emulator's name needs at least one letter or digit to make its AVD ID from.")
        }
        let (device, devices) = try state.withLock { state -> (DeviceDescriptor, [DeviceDescriptor]) in
            if isAndroid, state.devices.contains(where: { $0.id.rawValue.caseInsensitiveCompare(avdID) == .orderedSame }) {
                throw DeviceError.operationFailed("An Android emulator with the AVD ID \(avdID) already exists. Choose another name.")
            }
            state.createdCount += 1
            let simulatorID = useSimulatorUUIDs ? UUID().uuidString : "FAKE-NEW-\(state.createdCount)"
            let device = DeviceDescriptor(
                id: DeviceID(isAndroid ? avdID : simulatorID), name: name,
                kind: isAndroid ? .emulator : .simulator, platform: template.platform,
                osVersion: runtime.version, modelName: template.shortName, modelIdentifier: template.modelIdentifier,
                state: .shutdown, backendID: id
            )
            state.devices.append(device)
            return (device, state.devices)
        }
        try makeFolder(for: device.id)
        changes.send(devices)
        return device
    }

    public func renameDevice(_ id: DeviceID, to name: String) async throws {
        try update(id) { $0.name = name }
    }

    public func cloneSimulator(_ id: DeviceID, name: String) async throws -> DeviceDescriptor {
        let (copy, devices) = try state.withLock { state -> (DeviceDescriptor, [DeviceDescriptor]) in
            let source = try state.stoppedSimulator(id)
            state.createdCount += 1
            let copy = DeviceDescriptor(
                id: DeviceID("FAKE-NEW-\(state.createdCount)"), name: name, kind: .simulator, platform: source.platform,
                osVersion: source.osVersion, modelName: source.modelName, modelIdentifier: source.modelIdentifier,
                state: .shutdown, backendID: source.backendID)
            state.devices.append(copy)
            return (copy, state.devices)
        }
        try makeFolder(for: copy.id)
        changes.send(devices)
        return copy
    }

    public func eraseSimulator(_ id: DeviceID) async throws {
        try state.withLock { state in
            _ = try state.stoppedSimulator(id)
            state.sessions[id] = nil
            state.wiped.append(id)
        }
    }

    /// The devices whose data was wiped, in order.
    public var wiped: [DeviceID] { state.withLock { $0.wiped } }

    /// Records the wipe; a device that is not shut down is refused, as on an emulator.
    public func wipeDeviceData(_ id: DeviceID) async throws {
        try state.withLock { state in
            guard let device = state.devices.first(where: { $0.id == id }) else { throw DeviceError.deviceNotFound(id.rawValue) }
            guard device.state == .shutdown else { throw DeviceError.operationFailed("\(device.name) is running. Shut it down first.") }
            state.wiped.append(id)
        }
    }

    /// An emulator's settings as Edit… shows them: what `configureEmulator` last wrote, or 2 GB
    /// of memory, 4 cores, 6 GB of storage and quick boot. Anything but an emulator is
    /// refused, as by a real backend.
    public func emulatorConfiguration(_ id: DeviceID) async throws -> EmulatorConfiguration {
        try state.withLock { state in
            guard let device = state.devices.first(where: { $0.id == id }) else { throw DeviceError.deviceNotFound(id.rawValue) }
            guard device.kind == .emulator else { throw DeviceError.unsupported("editing devices") }
            return state.configurations[id]
                ?? EmulatorConfiguration(
                    name: device.name, memoryMB: 2048, cores: 4, storageMB: 6144, bootOption: .quickBoot)
        }
    }

    /// Keeps the settings and the name; a running emulator or another storage size is refused.
    public func configureEmulator(_ id: DeviceID, _ configuration: EmulatorConfiguration) async throws {
        let current = try await emulatorConfiguration(id)
        try state.withLock { state in
            guard let device = state.devices.first(where: { $0.id == id }) else { throw DeviceError.deviceNotFound(id.rawValue) }
            guard device.state == .shutdown else { throw DeviceError.operationFailed("\(device.name) is running. Shut it down first.") }
            guard configuration.storageMB == current.storageMB else {
                throw DeviceError.operationFailed("An emulator's internal storage can't be changed here.")
            }
            state.configurations[id] = configuration
        }
        try update(id) { $0.name = configuration.name }
    }

    /// Adds a stopped copy whose id is made from the name as an AVD ID is, after telling
    /// `progress` halfway and done. A running emulator and a taken AVD ID are refused.
    public func duplicateDevice(
        _ id: DeviceID, name: String, progress: @escaping @Sendable (Double) -> Void
    ) async throws -> DeviceDescriptor {
        let avdID = name.split(whereSeparator: { !($0.isASCII && ($0.isLetter || $0.isNumber || "._-".contains($0))) })
            .joined(separator: "_")
        let (copy, devices) = try state.withLock { state -> (DeviceDescriptor, [DeviceDescriptor]) in
            guard let device = state.devices.first(where: { $0.id == id }) else { throw DeviceError.deviceNotFound(id.rawValue) }
            guard device.kind == .emulator else { throw DeviceError.unsupported("duplicating devices") }
            guard device.state == .shutdown else { throw DeviceError.operationFailed("\(device.name) is running. Shut it down first.") }
            guard !avdID.isEmpty, !state.devices.contains(where: { $0.id.rawValue.caseInsensitiveCompare(avdID) == .orderedSame }) else {
                throw DeviceError.operationFailed("An Android emulator with the AVD ID \(avdID) already exists. Choose another name.")
            }
            let copy = DeviceDescriptor(
                id: DeviceID(avdID), name: name, kind: device.kind, platform: device.platform, osVersion: device.osVersion,
                modelName: device.modelName, modelIdentifier: device.modelIdentifier, state: .shutdown,
                backendID: device.backendID, formFactor: device.formFactor)
            state.devices.append(copy)
            if let configuration = state.configurations[id] {
                state.configurations[copy.id] = configuration
                state.configurations[copy.id]?.name = name
            }
            return (copy, state.devices)
        }
        progress(0.5)
        try Task.checkCancellation()
        progress(1)
        try makeFolder(for: copy.id)
        changes.send(devices)
        return copy
    }

    /// Gives a device a folder for `deviceFolder(_:)`, which is nil until then.
    public func setFolder(_ folder: URL?, for id: DeviceID) {
        state.withLock { $0.folders[id] = folder }
    }

    public func deviceFolder(_ id: DeviceID) async -> URL? {
        state.withLock { $0.folders[id] }
    }

    public func deviceFootprint(_ id: DeviceID) async -> DeviceFootprint? {
        let (folder, parent) = state.withLock { ($0.folders[id], $0.createdFolders) }
        return (folder ?? parent?.appending(path: id.rawValue)).flatMap(DeviceFootprint.init(folder:))
    }

    /// Gives every device made from now on a folder in `parent`.
    public func makeFolders(in parent: URL?) {
        state.withLock { $0.createdFolders = parent }
    }

    private func makeFolder(for id: DeviceID) throws {
        guard let parent = state.withLock({ $0.createdFolders }) else { return }
        try FileManager.default.createDirectory(at: parent.appending(path: id.rawValue), withIntermediateDirectories: true)
    }

    public func deleteDevice(_ id: DeviceID) async throws {
        let devices = try state.withLock { state -> [DeviceDescriptor] in
            guard state.devices.contains(where: { $0.id == id }) else {
                throw DeviceError.deviceNotFound(id.rawValue)
            }
            state.devices.removeAll { $0.id == id }
            state.sessions[id] = nil
            return state.devices
        }
        changes.send(devices)
    }

    public func unpairDevice(_ id: DeviceID) async throws {
        let failure = state.withLock { state -> DeviceError? in
            state.unpairings.append(Unpairing(id: id, sessionWasClosed: state.sessions[id]?.isInvalidated))
            return state.unpairFailure
        }
        if let failure { throw failure }
        guard let device = state.withLock({ $0.devices.first { $0.id == id } }) else {
            throw DeviceError.deviceNotFound(id.rawValue)
        }
        guard device.canBeUnpaired else {
            throw DeviceError.operationFailed("\(device.name) is not a paired iPhone or iPad.")
        }
        try update(id) { device in
            device.state = .unavailable
            device.unavailabilityReason = DeviceDescriptor.notPairedReason
        }
        state.withLock { _ = $0.sessions.removeValue(forKey: id) }
    }

    public func pairDevice(_ id: DeviceID) async throws {
        let failure = state.withLock { state -> DeviceError? in
            state.pairings.append(id)
            return state.pairFailure
        }
        if let failure { throw failure }
        try update(id) { device in
            device.state = .booted
            device.unavailabilityReason = nil
        }
    }

    /// Every `pairDevice` call, in order.
    public var pairings: [DeviceID] { state.withLock { $0.pairings } }

    /// Every later `pairDevice` call fails with `error` (nil: succeeds again).
    public func failPairing(with error: DeviceError?) {
        state.withLock { $0.pairFailure = error }
    }

    /// Every `unpairDevice` call, in order.
    public var unpairings: [Unpairing] { state.withLock { $0.unpairings } }

    /// Every later `unpairDevice` call fails with `error` (nil: succeeds again).
    public func failUnpairing(with error: DeviceError?) {
        state.withLock { $0.unpairFailure = error }
    }

    public func openSession(for id: DeviceID) async throws -> any DeviceSession {
        try open(id, expectedGeneration: nil)
    }

    public func openEmulatorSession(for id: DeviceID, generation: String) async throws -> any DeviceSession {
        try open(id, expectedGeneration: generation)
    }

    private func open(_ id: DeviceID, expectedGeneration: String?) throws -> any DeviceSession {
        try state.withLock { state in
            guard let device = state.devices.first(where: { $0.id == id }) else {
                throw DeviceError.deviceNotFound(id.rawValue)
            }
            if let expectedGeneration {
                guard device.kind == .emulator, device.emulatorGeneration == expectedGeneration else {
                    throw DeviceError.deviceNotFound(id.rawValue)
                }
            }
            guard device.isBooted else { throw DeviceError.notBooted(device.name) }
            // A closed session stays closed, as a real one does: whoever asks again gets a new one.
            if let existing = state.sessions[id], !existing.isInvalidated { return existing }
            // Tablets get a tablet-shaped screen, and an iPhone Duo its two screens.
            let session =
                if let custom = makeSession?(device) {
                    custom
                } else if device.platform == .iPadOS {
                    FakeSession(device: device, pixelSize: CGSize(width: 1640, height: 2360), scale: 2)
                } else if device.modelIdentifier == Self.duoModelIdentifier {
                    FakeSession.iPhoneDuo(device: device, foldDuration: foldDuration)
                } else {
                    FakeSession(device: device)
                }
            if device.kind == .simulator { session.setAppActions(simulatorAppActions) }
            if let fps = state.animationFramesPerSecond {
                session.animateDisplays(
                    framesPerSecond: fps, jitterMilliseconds: state.animationJitterMilliseconds,
                    stampsFrames: state.animationStampsFrames, burstFrames: state.animationBurstFrames,
                    grain: state.animationGrain
                )
            }
            state.sessions[id] = session
            return session
        }
    }

    /// Makes the displays of every session this backend opens from now on animate at
    /// `framesPerSecond`, each frame delivered up to `jitterMilliseconds` late, `burstFrames` of
    /// them withheld and delivered together twice a second, each stamped with the time it was drawn
    /// at with `stampsFrames`, showing noise with `grain` (see `FakeDisplay.startAnimating`); nil
    /// keeps them still, as they are by default. Sessions already open are not changed.
    public func setAnimation(
        framesPerSecond: Double?, jitterMilliseconds: Double = 0, stampsFrames: Bool = false, burstFrames: Int = 0,
        grain: Bool = false
    ) {
        state.withLock { state in
            state.animationFramesPerSecond = framesPerSecond
            state.animationJitterMilliseconds = jitterMilliseconds
            state.animationStampsFrames = stampsFrames
            state.animationBurstFrames = burstFrames
            state.animationGrain = grain
        }
    }

    /// The session handed out for `id`, for assertions on what it received.
    public func fakeSession(for id: DeviceID) -> FakeSession? {
        state.withLock { $0.sessions[id] }
    }

    /// Replaces the device list, as if devices were plugged in or removed.
    public func setDevices(_ devices: [DeviceDescriptor]) {
        state.withLock { $0.devices = devices }
        changes.send(devices)
    }

    // MARK: Shared caches

    /// Makes `simulatorRuntimes` list these from now on.
    public func setRuntimes(_ runtimes: [SimulatorRuntimeCache]) {
        state.withLock { $0.runtimes = runtimes }
    }

    /// Makes every `buildSharedCache` from now on fail with `failure`; nil lets them succeed.
    public func failBuilds(with failure: DeviceError?) {
        state.withLock { $0.buildFailure = failure }
    }

    /// The runtimes `buildSharedCache` built, in order.
    public var builtRuntimes: [String] { state.withLock { $0.builtRuntimes } }

    public func simulatorRuntimes() async throws -> [SimulatorRuntimeCache] {
        guard let runtimes = state.withLock({ $0.runtimes }) else { throw DeviceError.unsupported("simulator runtimes") }
        return runtimes
    }

    /// Marks the runtime's images present at once, and its running simulators restart-needed.
    public func buildSharedCache(runtimeID: String) async throws -> SimulatorRuntimeCache {
        let (built, devices) = try state.withLock { state -> (SimulatorRuntimeCache?, [DeviceDescriptor]) in
            if let failure = state.buildFailure { throw failure }
            state.builtRuntimes.append(runtimeID)
            var built: SimulatorRuntimeCache?
            for index in (state.runtimes ?? []).indices where state.runtimes?[index].runtimeID == runtimeID {
                state.runtimes?[index].status = .present
                built = state.runtimes?[index]
            }
            for index in state.devices.indices where state.devices[index].runtimeID == runtimeID {
                state.devices[index].sharedCache = state.devices[index].isBooted ? .restartNeeded : .present
            }
            return (built, state.devices)
        }
        changes.send(devices)
        guard let built else { throw DeviceError.operationFailed("No installed simulator runtime is called \(runtimeID).") }
        return built
    }

    private func update(_ id: DeviceID, _ change: (inout DeviceDescriptor) -> Void) throws {
        let devices = try state.withLock { state -> [DeviceDescriptor] in
            guard let index = state.devices.firstIndex(where: { $0.id == id }) else {
                throw DeviceError.deviceNotFound(id.rawValue)
            }
            change(&state.devices[index])
            return state.devices
        }
        changes.send(devices)
    }
}

/// Records everything it is asked to do and draws touches on its fake screen.
public final class FakeSession: DeviceSession, DeviceMicrophoneProvider, DeviceAudioPreview, AppProcessReporting {
    private let microphoneFactory = Mutex<(@Sendable () async throws -> any DeviceMicrophone)?>(nil)
    private let mediaImporter = Mutex<(@Sendable ([URL]) async throws -> Void)?>(nil)

    /// Makes `addMedia` run `importer`. Without one, importing media is unsupported.
    public func setMediaImporter(_ importer: @escaping @Sendable ([URL]) async throws -> Void) {
        mediaImporter.withLock { $0 = importer }
    }

    public func addMedia(_ fileURLs: [URL]) async throws {
        guard let importer = mediaImporter.withLock({ $0 }) else { throw DeviceError.unsupported("importing media") }
        try await importer(fileURLs)
    }

    public func setMicrophone(_ factory: @escaping @Sendable () async throws -> any DeviceMicrophone) {
        microphoneFactory.withLock { $0 = factory }
    }

    public var supportsMicrophone: Bool { microphoneFactory.withLock { $0 != nil } }

    public func openMicrophone() async throws -> any DeviceMicrophone {
        guard let factory = microphoneFactory.withLock({ $0 }) else { throw DeviceError.unsupported("microphone") }
        return try await factory()
    }

    public enum Event: Hashable, Sendable {
        case touch(TouchPhase, CGPoint)
        /// A touch from any finger but the first.
        case extraTouch(TouchPoint)
        case key(HIDKey, KeyPhase)
        case button(HardwareButton)
        /// A button pressed and held.
        case heldButton(HardwareButton, Duration)
        /// The Digital Crown turned by an amount over a duration.
        case crown(Double, Duration)
        case fold(FoldRequest)
        case systemAction(SystemAction)
        case emulatorEvent(EmulatorEvent)
        case downloadAppData(String)
        case replaceAppData(String)
        case deleteReport(String)
        case orientation(DeviceOrientation)
        /// The system Back (Android's Back key).
        case systemBack
        case hideKeyboard
        case toggleKeyboard
        case resetRecentKeyboard
        case setting(DeviceSetting)
        /// Nil clears the simulated location.
        case location(GeoLocation?)
        case route([GeoLocation], speed: Double)
        case launch(String)
        case terminate(String)
        case install(URL)
        case uninstall(String)
        case clearAppData(String)
        case openURL(URL)
        /// A push notification's payload, and the app it was for.
        case push(Data, bundleID: String)
        /// A nil bundle ID is every app.
        case permission(PermissionChange, PrivacyService, bundleID: String?)
        /// Nil removes every status bar override.
        case statusBar(StatusBarOverride?)
        case keychainReset
        /// A snapshot saved, loaded or deleted, by the name it was asked for.
        case snapshotSaved(String)
        case snapshotLoaded(String)
        case snapshotDeleted(String)
        /// Text put on the pasteboard, and whether it was pasted too.
        case pasteboard(String, inserted: Bool)
    }

    private struct State {
        var events: [Event] = []
        var previewsAudio = false
        var prefersAudio = false
        var mirrorSource = "Generated frames"
        var mirrorSourceReads: [String] = []
        /// The app actions on offer (see `setAppActions`).
        var appActions: AppActionKinds = []
        var statusBar: StatusBarOverride?
        var uiTree: UIElement
        var apps: [AppInfo]
        var foregroundBundleID: String?
        var isInvalidated = false
        var reports: [DiagnosticReport] = FakeSession.sampleReports
        /// What `readDiagnosticReport` returns for a report; `sampleCrashReport` for the others.
        var reportContents: [DiagnosticReport.ID: Data] = [:]
        var logs: [LogEntry] = FakeSession.sampleLogs
        var openedLogStream = false
        var orientation: DeviceOrientation = .portrait
        /// Whether the keyboard is up, for `hideKeyboard`.
        var keyboardShown = false
        var recentKeyboard = false
        /// The made-up clipboard of this device: no clipboard of the Mac's is read or written.
        var clipboard = ""
        /// Set by `refuseInput`: what touches, keys and buttons throw instead of arriving.
        var inputRefusal: DeviceError?
        /// Bundle ids running now, for `runningApps`; nil is a device that cannot tell.
        var running: [String]? = []
        /// Set by `makeFoldable`: what the device reports about its posture and display.
        var fold: (state: PostureState, display: ActiveDisplay)?
        /// Set by `makeTwoScreenFoldable` or `makeFoldable(..., inner:)`: the second screen, and whether it is the one shown.
        var innerScreen: InnerScreen?
        /// Set by `makeDisplaySwitchable`: the display shown in place of `fakeDisplay`, once
        /// `switchDisplay(to:)` has been called, and how many switches there have been.
        var switchable: (display: FakeDisplay?, revision: Int)?
        var unsupportedSettings: [DeviceSettingKey: String] = [:]
        /// An emulator's snapshots, newest first.
        var snapshots: [EmulatorSnapshot] = []
        /// The device's pasteboard text, for `pasteText` and `pasteboardText`.
        var pasteboard: String?
        var settings = DeviceSettingsState(
            appearance: .light, contentSize: .large, increaseContrast: false, reduceMotion: false,
            reduceTransparency: false, showBorders: false, voiceOver: false, slowAnimations: false, colorFilter: ColorFilter.none,
            liquidGlass: 0, volume: 0.5, audioOutput: .system, audioInput: .system
        )
    }

    /// A foldable's inner screen, shown while the device is open. `fakeDisplay` is its cover.
    private struct InnerScreen {
        var display: FakeDisplay
        var cover: ActiveDisplay
        var inner: ActiveDisplay
        var isShown = false
        /// How long a fold takes to finish after the screen changed, as a simulator's hinge eases.
        var foldDuration: Duration
        var beforeFoldDelay: (@Sendable (FoldRequest) async -> Void)? = nil
    }

    public let device: DeviceDescriptor
    /// A phone's capabilities; a watch adds the Digital Crown and the Action button, an emulator
    /// takes calls and messages, and a device made foldable adds `.foldable`.
    public var capabilities: DeviceCapabilities {
        var capabilities: DeviceCapabilities = [
            .display, .touch, .multiTouch, .keyboard, .hardwareButtons, .systemActions, .uiTree, .apps, .openURL,
            .appData, .diagnosticReports, .logs, .rotation, .settings, .location,
        ]
        if device.platform == .watchOS { capabilities.formUnion([.digitalCrown, .actionButton]) }
        if device.kind == .emulator { capabilities.insert(.emulatorEvents) }
        if state.withLock({ $0.fold != nil }) { capabilities.insert(.foldable) }
        return capabilities
    }
    public let fakeDisplay: FakeDisplay
    private let state: Mutex<State>
    private let liveLogs = Broadcaster<LogEntry>(delivery: .everyValue, replaysLatest: false)
    private let orientations = Broadcaster<DeviceOrientation>(delivery: .latestOnly, replaysLatest: true, initial: .portrait)
    public let screenStates = Broadcaster<DeviceScreenState>(delivery: .latestOnly, replaysLatest: true, initial: .available)
    /// The screen shown, for a foldable with two (see `makeTwoScreenFoldable`).
    private let activeDisplays = Broadcaster<ActiveDisplay>(delivery: .latestOnly, replaysLatest: true)

    /// The screen shown now: a two-screen foldable's inner screen while it is open, otherwise
    /// `fakeDisplay`.
    public var display: (any DeviceDisplay)? { shownDisplay }

    /// `display`, as the fake display it is.
    public var shownDisplay: FakeDisplay {
        state.withLock { state -> FakeDisplay? in
            if let switched = state.switchable?.display { return switched }
            guard let inner = state.innerScreen, inner.isShown else { return nil }
            return inner.display
        } ?? fakeDisplay
    }

    public init(
        device: DeviceDescriptor, pixelSize: CGSize = CGSize(width: 1206, height: 2622), scale: Double = 3,
        picture: FakeDisplay.Picture = .standard, colorSpaceName: String? = nil
    ) {
        self.device = device
        self.sound = FakeSoundCapture(mutesTheMac: device.kind == .simulator)
        self.fakeDisplay = FakeDisplay(pixelSize: pixelSize, scale: scale, picture: picture, colorSpaceName: colorSpaceName)
        let pointSize = CGSize(width: pixelSize.width / scale, height: pixelSize.height / scale)
        var state = State(uiTree: Self.sampleTree(pointSize: pointSize), apps: Self.sampleApps)
        // An emulator has a battery, a network link and a cellular radio, and takes calls and
        // messages, as an Android emulator does.
        if device.kind == .emulator {
            state.settings.batteryLevel = 100
            state.settings.charger = .ac
            state.settings.batteryStatus = .charging
            state.settings.batteryHealth = .good
            state.settings.networkSpeed = .unlimited
            state.settings.networkLatency = NetworkLatency.none
            state.settings.cellularData = .home
            state.settings.cellularVoice = .home
            state.settings.signalStrength = CellularState.signalStrengths.upperBound
        }
        if device.platform == .android {
            state.settings.airplaneMode = false
        }
        self.state = Mutex(state)
    }

    /// A closed iPhone Duo with the simulator's two screens: the cover, and the inner screen, a
    /// portrait panel that draws its two-pane picture sideways. It folds as a simulator does (see
    /// `makeTwoScreenFoldable`).
    public static func iPhoneDuo(device: DeviceDescriptor, foldDuration: Duration = .milliseconds(600)) -> FakeSession {
        let session = FakeSession(device: device, pixelSize: CGSize(width: 1398, height: 2034), scale: 3)
        session.makeTwoScreenFoldable(
            inner: FakeDisplay(pixelSize: CGSize(width: 2007, height: 2853), scale: 3, picture: .twoPanesSideways),
            foldDuration: foldDuration)
        return session
    }

    // MARK: Test access

    public var events: [Event] { state.withLock { $0.events } }

    /// Lets a device that does not fold change displays later, as a real iPhone does when its
    /// cable goes in and the mirror moves to the live USB stream: `activeDisplayUpdates()` stays
    /// open, and `switchDisplay(to:)` makes the change.
    public func makeDisplaySwitchable() {
        state.withLock { $0.switchable = (nil, 0) }
        activeDisplays.send(ActiveDisplay(id: 0, name: "Display", info: fakeDisplay.info))
    }

    /// Shows `display` in place of the current one and reports it (see `makeDisplaySwitchable`).
    public func switchDisplay(to display: FakeDisplay) {
        let revision = state.withLock { state -> Int in
            let revision = (state.switchable?.revision ?? 0) + 1
            state.switchable = (display, revision)
            return revision
        }
        activeDisplays.send(ActiveDisplay(id: revision, name: "Display", info: display.info))
    }

    /// Makes the device a foldable that reports `posture` and shows `display`. When `inner` is
    /// given, it also becomes a two-screen foldable with that inner display (folding immediately).
    public func makeFoldable(_ posture: PostureState, display: ActiveDisplay, inner: FakeDisplay? = nil) {
        let update = state.withLock { state -> (ActiveDisplay, DeviceOrientation)? in
            if let inner {
                let showsInner = DevicePosture.showsInnerDisplay(
                    hingeAngle: posture.hingeAngle ?? posture.posture.presetAngle ?? 0, showingInner: false
                )
                let innerDisplay = ActiveDisplay(id: display.id + 1, name: "Inner", info: inner.info)
                let active = showsInner ? innerDisplay : display
                state.fold = (posture, active)
                state.innerScreen = InnerScreen(
                    display: inner, cover: display, inner: innerDisplay, isShown: showsInner, foldDuration: .zero
                )
                return (active, Self.pictureOrientation(state))
            }
            state.fold = (posture, display)
            state.innerScreen = nil
            return nil
        }
        if let (active, orientation) = update {
            activeDisplays.send(active)
            orientations.send(orientation)
        }
    }

    /// Makes the device a closed foldable with a second screen, `inner`, that folds as an iPhone
    /// Duo simulator does. `fakeDisplay` is the cover. A fold changes the screen shown at once
    /// when the angle asked for crosses `DevicePosture.innerDisplayOpening` or
    /// `coverDisplayClosing`, reports it through `activeDisplayUpdates()`, and turns the picture's
    /// orientation a quarter turn clockwise while the inner screen is shown, as the inner panel
    /// draws sideways. The fold then takes `foldDuration` to return, as a simulator's hinge eases.
    /// Tests can suspend a fold after it starts by supplying `beforeFoldDelay`.
    public func makeTwoScreenFoldable(
        inner: FakeDisplay, foldDuration: Duration = .milliseconds(600),
        beforeFoldDelay: (@Sendable (FoldRequest) async -> Void)? = nil
    ) {
        let cover = ActiveDisplay(id: 1, name: "Cover", info: fakeDisplay.info)
        let screen = InnerScreen(
            display: inner, cover: cover, inner: ActiveDisplay(id: 3, name: "Inner", info: inner.info),
            foldDuration: foldDuration, beforeFoldDelay: beforeFoldDelay
        )
        state.withLock { state in
            state.fold = (PostureState(posture: .closed, settable: Set(DevicePosture.presets), hingeAngle: 0, angleSettable: true), cover)
            state.innerScreen = screen
        }
        activeDisplays.send(cover)
    }
    /// Shows pictures of an app on the screen in place of the test pattern: `pictures` on
    /// `fakeDisplay` (a foldable's cover) and `inner` on a two-screen foldable's inner screen. From
    /// then on the pictures follow the device's appearance setting and the way it is held or
    /// folded (see `FakeScreenPictures`).
    public func showPictures(_ pictures: FakeScreenPictures?, inner: FakeScreenPictures? = nil) {
        fakeDisplay.show(pictures)
        state.withLock { $0.innerScreen?.display }?.show(inner)
        refreshPictureScenes()
    }

    /// Tells each display that shows pictures the appearance and orientation to draw them for.
    private func refreshPictureScenes() {
        let (appearance, cover, inner) = state.withLock { state -> (Appearance, DeviceOrientation, FakeDisplay?) in
            (state.settings.appearance ?? .light, state.orientation, state.innerScreen?.display)
        }
        fakeDisplay.setPictureScene(appearance: appearance, orientation: cover)
        // The inner panel draws its picture a quarter turn from the device (see `orientation`).
        inner?.setPictureScene(appearance: appearance, orientation: cover.turned(by: .landscapeRight))
    }

    /// Animates the cover and, on a two-screen foldable, the inner screen (see `FakeDisplay.startAnimating`).
    public func animateDisplays(
        framesPerSecond: Double = 60, jitterMilliseconds: Double = 0, stampsFrames: Bool = false, burstFrames: Int = 0,
        grain: Bool = false
    ) {
        fakeDisplay.startAnimating(
            framesPerSecond: framesPerSecond, jitterMilliseconds: jitterMilliseconds, seed: 1,
            stampsFrames: stampsFrames, burstFrames: burstFrames, grain: grain
        )
        state.withLock { $0.innerScreen?.display }?.startAnimating(
            framesPerSecond: framesPerSecond, jitterMilliseconds: jitterMilliseconds, seed: 2,
            stampsFrames: stampsFrames, burstFrames: burstFrames, grain: grain
        )
    }

    public var isInvalidated: Bool { state.withLock { $0.isInvalidated } }

    public func setUITree(_ tree: UIElement) { state.withLock { $0.uiTree = tree } }
    public func setKeyboardShown(_ shown: Bool) { state.withLock { $0.keyboardShown = shown } }
    public func setRecentKeyboard(_ recent: Bool) { state.withLock { $0.recentKeyboard = recent } }
    /// Makes touches, keys and buttons throw `error` instead of arriving, as a real device
    /// without its input driver does; nil takes them again.
    public func refuseInput(_ error: DeviceError?) { state.withLock { $0.inputRefusal = error } }
    private func checkInput() throws {
        if let refusal = state.withLock({ $0.inputRefusal }) { throw refusal }
    }
    /// The apps `runningApps` reports; nil makes the device unable to tell.
    public func setRunningApps(_ ids: [String]?) { state.withLock { $0.running = ids } }
    public func setApps(_ apps: [AppInfo]) { state.withLock { $0.apps = apps } }
    public func setReports(_ reports: [DiagnosticReport]) { state.withLock { $0.reports = reports } }
    /// What reading each of these reports returns; any other report reads as `sampleCrashReport`.
    public func setReportContents(_ contents: [DiagnosticReport.ID: Data]) {
        state.withLock { $0.reportContents = contents }
    }
    /// Replaces the lines `recentLogs` reads; open `logStream`s are not told.
    public func setLogs(_ logs: [LogEntry]) { state.withLock { $0.logs = logs } }
    /// Sets the appearance setting without recording an event, as the device had it before the
    /// session opened; pictures shown on the screen follow it.
    public func setAppearance(_ appearance: Appearance) {
        state.withLock { $0.settings.appearance = appearance }
        refreshPictureScenes()
    }
    /// A live log subscription has been registered and can receive its first entry.
    public var hasOpenedLogStream: Bool { state.withLock { $0.openedLogStream } }

    /// Adds a line to the log; open `logStream`s deliver it.
    public func appendLog(_ entry: LogEntry) {
        state.withLock { $0.logs.append(entry) }
        liveLogs.send(entry)
    }

    public static let sampleReports: [DiagnosticReport] = [
        DiagnosticReport(
            id: "NotesDemo-2026-12-03-101500.ips", kind: .crash, name: "NotesDemo-2026-12-03-101500.ips",
            processName: "NotesDemo", bundleID: "com.example.Notes", date: Date(timeIntervalSince1970: 1_796_292_900)
        ),
        DiagnosticReport(
            id: "NotesDemo-2026-12-02-180210.hang", kind: .hang, name: "NotesDemo-2026-12-02-180210.hang",
            processName: "NotesDemo", bundleID: "com.example.Notes", date: Date(timeIntervalSince1970: 1_796_234_530)
        ),
        DiagnosticReport(
            id: "JetsamEvent-2026-12-01-090000.ips", kind: .diagnostic, name: "JetsamEvent-2026-12-01-090000.ips",
            processName: "JetsamEvent", date: Date(timeIntervalSince1970: 1_796_115_600)
        ),
    ]

    /// A small `.ips` crash report: a one-line JSON header, then the JSON body.
    public static let sampleCrashReport = """
        {"app_name":"NotesDemo","timestamp":"2026-12-03 10:15:00.00 +0800","app_version":"1.2","bundleID":"com.example.Notes","bug_type":"309","os_version":"iPhone OS 26.3 (23D127)","name":"NotesDemo"}
        {"procName":"NotesDemo","bundleInfo":{"CFBundleIdentifier":"com.example.Notes","CFBundleShortVersionString":"1.2"},"exception":{"type":"EXC_BREAKPOINT","signal":"SIGTRAP","codes":"0x0000000000000001, 0x0000000100a3c2f4"},"termination":{"indicator":"Trace/BPT trap: 5"},"faultingThread":0,"threads":[{"triggered":true,"queue":"com.apple.main-thread","frames":[{"imageIndex":0,"symbol":"NoteStore.load(id:)","symbolLocation":212,"sourceFile":"NoteStore.swift","sourceLine":42},{"imageIndex":0,"symbol":"NoteListView.body.getter","symbolLocation":96,"sourceFile":"NoteListView.swift","sourceLine":17},{"imageIndex":1,"symbol":"UIApplicationMain","symbolLocation":148}]}],"usedImages":[{"name":"NotesDemo","arch":"arm64"},{"name":"UIKitCore","arch":"arm64"}]}
        """

    public static let sampleLogs: [LogEntry] = [
        LogEntry(
            date: Date(timeIntervalSince1970: 1_796_292_880), level: .notice, process: "NotesDemo", processID: 4242,
            subsystem: "com.example.Notes", category: "sync", message: "Sync started"
        ),
        LogEntry(
            date: Date(timeIntervalSince1970: 1_796_292_890), level: .error, process: "NotesDemo", processID: 4242,
            subsystem: "com.example.Notes", category: "sync", message: "Sync failed: the server returned 503"
        ),
        LogEntry(
            date: Date(timeIntervalSince1970: 1_796_292_895), level: .info, process: "SpringBoard", processID: 60,
            message: "Application com.example.Notes did become active"
        ),
    ]

    public static let sampleApps: [AppInfo] = [
        AppInfo(bundleID: "com.apple.mobilesafari", name: "Safari", version: "26.3", isSystemApp: true),
        AppInfo(bundleID: "com.apple.Preferences", name: "Settings", version: "26.3", isSystemApp: true),
        AppInfo(bundleID: "com.example.Notes", name: "Notes Demo", version: "1.2", isDeveloperApp: true),
    ]

    public static func sampleTree(pointSize: CGSize) -> UIElement {
        UIElement(
            role: "Application", label: "Notes Demo", frame: CGRect(origin: .zero, size: pointSize),
            children: [
                UIElement(role: "StaticText", label: "Welcome", frame: CGRect(x: 24, y: 120, width: 200, height: 34), traits: ["header"]),
                UIElement(role: "TextField", label: "Email", value: "", identifier: "email-field", frame: CGRect(x: 24, y: 200, width: pointSize.width - 48, height: 44)),
                UIElement(role: "Button", label: "Sign In", identifier: "sign-in", frame: CGRect(x: 24, y: 270, width: pointSize.width - 48, height: 50)),
                UIElement(role: "Button", label: "Help", frame: CGRect(x: 24, y: 340, width: 80, height: 44), isEnabled: false),
            ]
        )
    }

    // MARK: Sound

    /// The device's sound: a simulator's is muted on the Mac while captured, an emulator's never
    /// plays there. A real device gives none.
    public let sound: FakeSoundCapture

    public var soundUnavailable: String? {
        device.kind == .physical ? "Tether does not capture the sound of a real device." : nil
    }

    public func makeSoundCapture() -> (any DeviceSoundCapture)? {
        device.kind == .physical ? nil : sound
    }

    // MARK: Clipboard

    /// What `copySelection` copies here: the fake screen has no selection of its own.
    public static let selectedText = "Lakeside Cabin"

    public var clipboardUnavailable: String? {
        switch (device.platform, device.kind) {
        case (.iOS, .simulator), (.iPadOS, .simulator), (.android, .emulator): nil
        default: "Tether cannot reach this device's clipboard."
        }
    }

    public func clipboardText() async throws -> String {
        if let reason = clipboardUnavailable { throw DeviceError.operationFailed(reason) }
        return state.withLock { $0.clipboard }
    }

    public func setClipboardText(_ text: String) async throws {
        if let reason = clipboardUnavailable { throw DeviceError.operationFailed(reason) }
        state.withLock { $0.clipboard = text }
    }

    public func copySelection(cut: Bool) async throws -> String? {
        try await setClipboardText(Self.selectedText)
        return Self.selectedText
    }

    // MARK: DeviceSession

    /// How the picture is turned: the way the device is held, turned a quarter turn clockwise
    /// while a two-screen foldable shows its inner screen, as a simulator reports it.
    public var orientation: DeviceOrientation { state.withLock { Self.pictureOrientation($0) } }

    private static func pictureOrientation(_ state: State) -> DeviceOrientation {
        state.orientation.turned(by: state.innerScreen?.isShown == true ? .landscapeRight : .portrait)
    }

    public func setOrientation(_ orientation: DeviceOrientation) async throws {
        state.withLock { state in
            state.events.append(.orientation(orientation))
            state.orientation = orientation.turnedBack(by: state.innerScreen?.isShown == true ? .landscapeRight : .portrait)
        }
        refreshPictureScenes()
        orientations.send(orientation)
    }

    public func orientationUpdates() -> AsyncStream<DeviceOrientation> {
        orientations.stream()
    }

    public func screenStateUpdates() -> AsyncStream<DeviceScreenState> {
        screenStates.stream()
    }

    public var previewsAudio: Bool { state.withLock { $0.previewsAudio } }

    /// Whether the sound was last asked for as `preferred`.
    public var prefersAudio: Bool { state.withLock { $0.prefersAudio } }

    public func setAudioPreviewEnabled(_ enabled: Bool, preferred: Bool) {
        state.withLock { state in
            state.previewsAudio = enabled
            state.prefersAudio = enabled && preferred
        }
    }

    public func diagnostics() async -> SessionDiagnostics {
        let source = state.withLock { state in
            state.mirrorSourceReads.append(state.mirrorSource)
            return state.mirrorSource
        }
        return SessionDiagnostics(engine: "Demo device", mirror: source, quality: "Lossless · native resolution", input: "Ready")
    }

    /// Changes what the diagnostics say about where the picture comes from; the display stays.
    public func setMirrorSource(_ source: String) {
        state.withLock { $0.mirrorSource = source }
    }

    /// Every source the diagnostics have named, in the order they were read.
    public var mirrorSourceReads: [String] { state.withLock { $0.mirrorSourceReads } }

    /// Makes these settings unsupported, as a simulator is for VoiceOver or colour filters: their
    /// fields read nil, `settingsSupport()` gives the reason, and `apply` throws it.
    public func setUnsupportedSettings(_ reasons: [DeviceSettingKey: String]) {
        state.withLock { $0.unsupportedSettings = reasons }
    }

    public func settings() async throws -> DeviceSettingsState {
        state.withLock { state in
            var settings = state.settings
            for key in state.unsupportedSettings.keys {
                settings = settings.clearing(key)
            }
            return settings
        }
    }

    /// Why a fake that is not an Android device has no airplane mode.
    public static let noAirplaneModeReason = "Only an Android device has airplane mode to set."

    public func settingsSupport() async -> DeviceSettingsSupport {
        let reasons = state.withLock { $0.unsupportedSettings }
        var support = DeviceSettingsSupport()
        let reported = state.withLock { $0.settings }
        for key in DeviceSettingKey.allCases {
            support[key] = reasons[key].map { .unsupported(reason: $0) } ?? .supported
        }
        for key in DeviceSettingsSupport.emulatorOnlyKeys where reasons[key] == nil && !reported.reports(key) {
            support[key] = .unsupported(reason: DeviceSettingsSupport.noEmulatedBatteryReason)
        }
        if reasons[.airplaneMode] == nil, !reported.reports(.airplaneMode) {
            support[.airplaneMode] = .unsupported(reason: Self.noAirplaneModeReason)
        }
        return support
    }

    public func apply(_ setting: DeviceSetting) async throws {
        if let reason = state.withLock({ $0.unsupportedSettings[setting.key] }) {
            throw DeviceError.unsupported(reason)
        }
        if DeviceSettingsSupport.emulatorOnlyKeys.contains(setting.key), !state.withLock({ $0.settings.reports(setting.key) }) {
            throw DeviceError.unsupported(DeviceSettingsSupport.noEmulatedBatteryReason)
        }
        if setting.key == .airplaneMode, !state.withLock({ $0.settings.reports(.airplaneMode) }) {
            throw DeviceError.unsupported(Self.noAirplaneModeReason)
        }
        state.withLock { state in
            state.events.append(.setting(setting))
            state.settings = state.settings.applying(setting)
        }
        if setting.key == .appearance { refreshPictureScenes() }
    }

    public func setSimulatedLocation(_ location: GeoLocation?) async throws {
        if let reason = state.withLock({ $0.unsupportedSettings[.simulatedLocation] }) {
            throw DeviceError.unsupported(reason)
        }
        if let location, !location.isValid {
            throw DeviceError.operationFailed("That is not a place on the map.")
        }
        state.withLock { state in
            state.events.append(.location(location))
            state.settings.simulatedLocation = location
        }
    }

    public func playRoute(_ route: [GeoLocation], speed: Double) async throws {
        guard let first = route.first else {
            throw DeviceError.operationFailed("A route needs at least one point.")
        }
        state.withLock { state in
            state.events.append(.route(route, speed: speed))
            state.settings.simulatedLocation = first
        }
    }

    public func sendTouch(_ phase: TouchPhase, at point: CGPoint) async throws {
        try checkInput()
        record(.touch(phase, point))
        shownDisplay.render(touch: phase == .ended || phase == .cancelled ? nil : point)
    }

    public func sendTouches(_ touches: [TouchPoint]) async throws {
        for touch in touches {
            if touch.finger == 0 {
                try await sendTouch(touch.phase, at: touch.location)
            } else {
                record(.extraTouch(touch))
            }
        }
    }

    public func sendKey(_ key: HIDKey, phase: KeyPhase) async throws {
        try checkInput()
        record(.key(key, phase))
    }

    public func perform(_ action: SystemAction) async throws {
        record(.systemAction(action))
    }

    public func send(_ event: EmulatorEvent) async throws {
        guard device.kind == .emulator else {
            throw DeviceError.unsupported(event.unsupportedFeature)
        }
        record(.emulatorEvent(event))
    }

    public func pressButton(_ button: HardwareButton) async throws {
        try checkInput()
        record(.button(button))
    }

    public func systemBack() async throws {
        record(.systemBack)
    }

    public func hideKeyboard() async throws -> KeyboardDismissal {
        state.withLock { state in
            state.events.append(.hideKeyboard)
            defer { state.keyboardShown = false }
            return state.keyboardShown ? .hidden : .notShown
        }
    }

    public func hasRecentKeyboard() async throws -> Bool { state.withLock { $0.recentKeyboard } }

    public func resetRecentKeyboard() async throws {
        state.withLock { state in
            state.events.append(.resetRecentKeyboard)
            state.recentKeyboard = false
        }
    }

    public func toggleKeyboard() async throws {
        state.withLock { state in
            state.events.append(.toggleKeyboard)
            state.keyboardShown.toggle()
        }
    }

    public func runningApps() async throws -> [String] {
        guard let running = state.withLock({ $0.running }) else { throw DeviceError.unsupported("telling which apps run") }
        return running
    }

    public func holdButton(_ button: HardwareButton, duration: Duration) async throws {
        record(.heldButton(button, duration))
    }

    public func rotateCrown(by amount: Double, duration: Duration) async throws {
        guard capabilities.contains(.digitalCrown) else { throw DeviceError.unsupported("the Digital Crown") }
        record(.crown(amount, duration))
    }

    public func postureState() async throws -> PostureState {
        guard let fold = state.withLock({ $0.fold }) else { throw DeviceError.unsupported("folding") }
        return fold.state
    }

    /// Takes the posture or angle asked for when the state says it can be set, as a simulator
    /// does, and fails with the state's reason otherwise. A two-screen foldable also changes the
    /// screen it shows (see `makeTwoScreenFoldable`).
    public func fold(_ request: FoldRequest) async throws {
        let change = try state.withLock { state -> (
            display: ActiveDisplay, orientation: DeviceOrientation, duration: Duration,
            beforeFoldDelay: (@Sendable (FoldRequest) async -> Void)?
        )? in
            guard var fold = state.fold else { throw DeviceError.unsupported("folding") }
            let allowed = switch request {
            case .posture(let posture): fold.state.settable.contains(posture)
            case .hingeAngle: fold.state.angleSettable
            }
            guard allowed, let angle = request.angle else {
                throw DeviceError.unsupported(fold.state.unsupportedReason ?? "this posture cannot be set")
            }
            fold.state.hingeAngle = angle
            fold.state.posture = DevicePosture(hingeAngle: angle)
            state.events.append(.fold(request))
            guard var inner = state.innerScreen else {
                state.fold = fold
                return nil
            }
            let wasShown = inner.isShown
            inner.isShown = DevicePosture.showsInnerDisplay(hingeAngle: angle, showingInner: wasShown)
            fold.display = inner.isShown ? inner.inner : inner.cover
            state.fold = fold
            state.innerScreen = inner
            return (fold.display, Self.pictureOrientation(state), inner.foldDuration, inner.beforeFoldDelay)
        }
        guard let change else { return }
        activeDisplays.send(change.display)
        orientations.send(change.orientation)
        await change.beforeFoldDelay?(request)
        if change.duration > .zero {
            try await Task.sleep(for: change.duration)
        }
    }

    public func activeDisplayUpdates() -> AsyncStream<ActiveDisplay> {
        let (fold, twoScreens, switchable) = state.withLock { ($0.fold, $0.innerScreen != nil, $0.switchable != nil) }
        if twoScreens || switchable { return activeDisplays.stream() }
        let display = fold?.display ?? ActiveDisplay(id: 0, name: "Display", info: fakeDisplay.info)
        return AsyncStream { continuation in
            continuation.yield(display)
            continuation.finish()
        }
    }

    public func uiTree() async throws -> UIElement {
        state.withLock { $0.uiTree }
    }

    public func appProcessID(bundleID: String, process: String) async throws -> Int32? {
        state.withLock { $0.apps.first { $0.bundleID == bundleID }?.processID }
    }

    public func installedApps() async throws -> [AppInfo] {
        state.withLock { $0.apps }
    }

    public func foregroundApp() async throws -> AppInfo? {
        state.withLock { state in
            state.apps.first { $0.bundleID == state.foregroundBundleID }
        }
    }

    @discardableResult
    public func launchApp(bundleID: String, options: AppLaunchOptions) async throws -> Int32? {
        try state.withLock { state in
            guard state.apps.contains(where: { $0.bundleID == bundleID }) else {
                throw DeviceError.operationFailed("\(bundleID) is not installed.")
            }
            state.events.append(.launch(bundleID))
            state.foregroundBundleID = bundleID
        }
        return 4242
    }

    public func terminateApp(bundleID: String) async throws {
        state.withLock { state in
            state.events.append(.terminate(bundleID))
            if state.foregroundBundleID == bundleID { state.foregroundBundleID = nil }
        }
    }

    public func installApp(at url: URL) async throws {
        state.withLock { state in
            state.events.append(.install(url))
            let name = url.deletingPathExtension().lastPathComponent
            state.apps.append(AppInfo(bundleID: "com.example.\(name)", name: name, version: "1.0", isDeveloperApp: true))
        }
    }

    public func uninstallApp(bundleID: String) async throws {
        state.withLock { state in
            state.events.append(.uninstall(bundleID))
            state.apps.removeAll { $0.bundleID == bundleID }
        }
    }

    public func clearAppData(bundleID: String) async throws {
        try state.withLock { state in
            guard device.kind != .physical, state.apps.contains(where: { $0.bundleID == bundleID && $0.isDeveloperApp && !$0.isSystemApp }) else {
                throw DeviceError.operationFailed("Not an installed test app.")
            }
            state.events.append(.clearAppData(bundleID))
            state.running?.removeAll { $0 == bundleID }
            if state.foregroundBundleID == bundleID { state.foregroundBundleID = nil }
        }
    }

    public func openURL(_ url: URL) async throws {
        record(.openURL(url))
    }

    public func pasteText(_ text: String, insert: Bool) async throws {
        state.withLock { state in
            state.pasteboard = text
            state.events.append(.pasteboard(text, inserted: insert))
        }
    }

    public func pasteboardText() async throws -> String? {
        state.withLock { $0.pasteboard }
    }

    /// Puts text on the pasteboard as if something on the device had copied it.
    public func setPasteboard(_ text: String?) {
        state.withLock { $0.pasteboard = text }
    }

    public func downloadAppData(bundleID: String, to directory: URL) async throws -> URL {
        let app = try state.withLock { state -> AppInfo in
            guard let app = state.apps.first(where: { $0.bundleID == bundleID }) else {
                throw DeviceError.operationFailed("\(bundleID) is not installed.")
            }
            state.events.append(.downloadAppData(bundleID))
            return app
        }
        let package = directory.appending(path: "\(app.name).xcappdata", directoryHint: .isDirectory)
        let documents = package.appending(path: "AppData/Documents", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: documents, withIntermediateDirectories: true)
        try Data("Fake data for \(bundleID)\n".utf8).write(to: documents.appending(path: "notes.txt"))
        return package
    }

    public func replaceAppData(bundleID: String, with package: URL) async throws {
        guard FileManager.default.fileExists(atPath: package.appending(path: "AppData").path) else {
            throw DeviceError.operationFailed("\(package.lastPathComponent) is not an app data package.")
        }
        try state.withLock { state in
            guard let app = state.apps.first(where: { $0.bundleID == bundleID }) else {
                throw DeviceError.operationFailed("\(bundleID) is not installed.")
            }
            guard app.isDeveloperApp else {
                throw DeviceError.operationFailed("\(app.name) was not installed for development, so its data cannot be replaced.")
            }
            state.events.append(.replaceAppData(bundleID))
        }
    }

    /// A flat tile in a colour picked from the bundle identifier, with the app's first letter.
    public func appIcon(bundleID: String) async throws -> Data? {
        guard let app = state.withLock({ $0.apps.first { $0.bundleID == bundleID } }) else { return nil }
        return FakeAppIcon.png(letter: app.name.first.map(String.init) ?? "?", seed: bundleID)
    }

    public func diagnosticReports() async throws -> [DiagnosticReport] {
        state.withLock { $0.reports.sorted { $0.date > $1.date } }
    }

    public func readDiagnosticReport(_ id: DiagnosticReport.ID) async throws -> Data {
        let (exists, contents) = state.withLock { ($0.reports.contains { $0.id == id }, $0.reportContents[id]) }
        guard exists else {
            throw DeviceError.operationFailed("There is no report named \(id).")
        }
        return contents ?? Data(Self.sampleCrashReport.utf8)
    }

    public func deleteDiagnosticReport(_ id: DiagnosticReport.ID) async throws {
        state.withLock { state in
            state.events.append(.deleteReport(id))
            state.reports.removeAll { $0.id == id }
        }
    }

    public func logStream(matching filter: LogFilter) -> AsyncThrowingStream<LogEntry, any Error> {
        let entries = liveLogs.stream()
        state.withLock { $0.openedLogStream = true }
        return AsyncThrowingStream { continuation in
            let task = Task {
                for await entry in entries where filter.matches(entry) {
                    continuation.yield(entry)
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    public func recentLogs(matching filter: LogFilter, last interval: Duration, limit: Int) async throws -> [LogEntry] {
        // The fake ignores `interval`: its sample lines have fixed dates.
        Array(state.withLock { $0.logs }.filter(filter.matches).suffix(max(0, limit)))
    }

    public func invalidate() async {
        state.withLock { $0.isInvalidated = true }
        liveLogs.finish()
        orientations.finish()
        screenStates.finish()
        activeDisplays.finish()
    }

    private func record(_ event: Event) {
        state.withLock { $0.events.append(event) }
    }
}

// MARK: App actions

/// The fake performs none of them: it records each call and, for the status bar, keeps what it
/// was given. A new session offers no actions until `setAppActions` says which.
extension FakeSession: AppActionsSession {
    public var appActions: AppActionKinds { state.withLock { $0.appActions } }

    /// The actions the session offers from now on. `.userDefaults` is left out: the fake keeps
    /// no preferences for apps.
    public func setAppActions(_ kinds: AppActionKinds) {
        state.withLock { $0.appActions = kinds.subtracting(.userDefaults) }
    }

    public func sendPushNotification(_ payload: Data, to bundleID: String) async throws {
        try require(.pushNotifications, "push notifications")
        if let problem = PushPayload.problem(in: payload) { throw problem }
        record(.push(payload, bundleID: bundleID))
    }

    public func changePermission(_ change: PermissionChange, of service: PrivacyService, for bundleID: String?) async throws {
        try require(.permissions, "changing permissions")
        record(.permission(change, service, bundleID: bundleID))
    }

    public func statusBarOverride() async throws -> StatusBarOverride? {
        try require(.statusBar, "overriding the status bar")
        return state.withLock { $0.statusBar }
    }

    public func setStatusBarOverride(_ override: StatusBarOverride?) async throws {
        try require(.statusBar, "overriding the status bar")
        let override = (override?.isEmpty ?? true) ? nil : override
        state.withLock { state in
            state.events.append(.statusBar(override))
            state.statusBar = override
        }
    }

    public func resetKeychain() async throws {
        try require(.keychainReset, "resetting the keychain")
        record(.keychainReset)
    }

    private func require(_ kind: AppActionKinds, _ name: String) throws {
        guard appActions.contains(kind) else { throw DeviceError.unsupported(name) }
    }
}

/// A display backed by a real `IOSurface` with a drawn test pattern, or pictures of an app's
/// screen (see `show(_:)`).
public final class FakeDisplay: DeviceDisplay {
    /// What the display shows.
    public enum Picture: Sendable {
        /// One screen of rows under a light band.
        case standard
        /// Two panes side by side under a light band, drawn a quarter turn anticlockwise in the
        /// panel, so it is upright after a quarter turn clockwise, with the panes either side of
        /// the turned picture's middle: an iPhone Duo's inner screen draws its picture this way.
        case twoPanesSideways
        /// `colourPatches` in a grid of two columns and four rows, upright, each patch's bytes
        /// written as they are: what a viewer shows is what the display's colour space makes of
        /// them.
        case colourPatches
    }

    /// The colours `Picture.colourPatches` shows, as red, green and blue bytes, left to right
    /// and then top to bottom: the primaries, colours inside sRGB (a skin tone, the system
    /// blue, mid grey, a dark violet) and yellow.
    public static let colourPatches: [(red: UInt8, green: UInt8, blue: UInt8)] = [
        (255, 0, 0), (0, 255, 0),
        (0, 0, 255), (204, 102, 76),
        (0, 136, 255), (128, 128, 128),
        (40, 20, 60), (255, 204, 0),
    ]

    public var info: DisplayInfo { state.withLock { $0 } }
    private let state: Mutex<DisplayInfo>
    public let picture: Picture
    private let surface: IOSurface
    let sequence = Mutex<UInt64>(0)
    private let pictureOrientation: DeviceOrientation
    let broadcaster = Broadcaster<DisplayFrame>(delivery: .latestOnly, replaysLatest: true)
    /// Set while the picture animates (see `startAnimating`).
    let animator = Mutex<FakeDisplayAnimator?>(nil)
    /// The pictures shown in place of the test pattern, and how they are drawn (see `show(_:)`).
    let scene = Mutex(Scene())
    private let standIn = Mutex<IOSurface?>(nil)

    /// A display that `startsDark` has no picture until `render(touch:)` draws one, like a
    /// foldable's screen the guest has not drawn on since it turned on.
    ///
    /// `colorSpaceName` is what the display says its pictures are (nil: sRGB); the pictures'
    /// bytes are the same either way.
    public init(pixelSize: CGSize, scale: Double, picture: Picture = .standard, pictureOrientation: DeviceOrientation = .portrait,
                startsDark: Bool = false, colorSpaceName: String? = nil) {
        self.pictureOrientation = pictureOrientation
        self.state = Mutex(DisplayInfo(pixelSize: pixelSize, scale: scale, colorSpaceName: colorSpaceName))
        self.picture = picture
        self.surface = Self.makeSurface(width: Int(pixelSize.width), height: Int(pixelSize.height))
        if !startsDark { render(touch: nil) }
    }

    deinit { animator.withLock { $0?.stop() } }

    /// A BGRA surface that Core Animation and the video encoder accept.
    static func makeSurface(width: Int, height: Int) -> IOSurface {
        guard let surface = IOSurface.picture(width: width, height: height) else {
            preconditionFailure("Could not allocate a \(width)x\(height) IOSurface")
        }
        return surface
    }

    public var latestFrame: DisplayFrame? { broadcaster.latest }

    public func frames() -> AsyncStream<DisplayFrame> {
        broadcaster.stream()
    }

    public func frames(keeping count: Int) -> AsyncStream<DisplayFrame> {
        broadcaster.stream(keeping: count)
    }

    public var standInFrame: DisplayFrame? {
        guard latestFrame == nil, let surface = standIn.withLock({ $0 }) else { return nil }
        return DisplayFrame(surface: surface, sequence: 0)
    }

    /// Says what the pictures from the next one on are encoded in, as a real iPhone's display learns
    /// from its live pictures. Nil is sRGB.
    public func setColorSpace(named name: String?) { state.withLock { $0.colorSpaceName = name } }

    /// Offers `surface` as the stand-in picture until the display has one of its own.
    public func setStandIn(_ surface: IOSurface?) { standIn.withLock { $0 = surface } }

    /// Redraws the test pattern or the shown picture, with a touch indicator at `touch` (display
    /// points) when set. Each call publishes a frame, so a swipe's moves are frames of their own.
    ///
    /// While the display animates, this only moves the touch indicator: the next animated frame
    /// shows it, and no still picture replaces the moving one.
    public func render(touch: CGPoint?) {
        if let animator = animator.withLock({ $0 }) {
            animator.setTouch(touch)
            return
        }
        surface.lock(options: [], seed: nil)
        let width = surface.width
        let height = surface.height
        if let context = CGContext(
            data: surface.baseAddress,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: surface.bytesPerRow,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue
        ) {
            // Draw in display points with a top-left origin, like the device does.
            context.translateBy(x: 0, y: CGFloat(height))
            context.scaleBy(x: info.scale, y: -info.scale)
            if !drawPicture(in: context, nativeSize: info.pointSize) {
                drawTestPattern(in: context)
            }
            if let touch {
                context.setFillColor(CGColor(red: 1, green: 0.62, blue: 0.04, alpha: 0.9))
                context.fillEllipse(in: CGRect(x: touch.x - 18, y: touch.y - 18, width: 36, height: 36))
            }
        }
        surface.unlock(options: [], seed: nil)

        let next = sequence.withLock { value -> UInt64 in
            value += 1
            return value
        }
        broadcaster.send(DisplayFrame(surface: surface, sequence: next, info: info))
    }

    /// `picture`, turned by `pictureOrientation`, in a context that draws in display points with
    /// a top-left origin.
    private func drawTestPattern(in context: CGContext) {
        context.saveGState()
        let nativeSize = info.pointSize
        let size = pictureOrientation.uprightSize(for: nativeSize)
        context.translateBy(x: nativeSize.width / 2, y: nativeSize.height / 2)
        context.rotate(by: -CGFloat(pictureOrientation.quarterTurnsToUpright) * .pi / 2)
        context.translateBy(x: -size.width / 2, y: -size.height / 2)

        switch picture {
        case .standard:
            Self.drawScreen(in: context, size: size)
        case .colourPatches:
            // The context is in the device's RGB space, so these bytes are written unconverted.
            let patch = CGSize(width: size.width / 2, height: size.height / 4)
            for (index, colour) in Self.colourPatches.enumerated() {
                context.setFillColor(
                    red: CGFloat(colour.red) / 255, green: CGFloat(colour.green) / 255, blue: CGFloat(colour.blue) / 255,
                    alpha: 1
                )
                context.fill(CGRect(
                    x: CGFloat(index % 2) * patch.width, y: CGFloat(index / 2) * patch.height,
                    width: patch.width, height: patch.height
                ))
            }
        case .twoPanesSideways:
            // Upright point (u, v) lands at panel point (v, height - u).
            context.saveGState()
            context.concatenate(CGAffineTransform(a: 0, b: -1, c: 1, d: 0, tx: 0, ty: size.height))
            Self.drawTwoPanes(in: context, size: CGSize(width: size.height, height: size.width))
            context.restoreGState()
        }

        context.restoreGState()
    }

    /// The background and the light band at the top, which makes an upside-down image obvious.
    private static func drawBackground(in context: CGContext, size: CGSize) {
        let colors = [CGColor(red: 0.11, green: 0.13, blue: 0.22, alpha: 1), CGColor(red: 0.20, green: 0.33, blue: 0.55, alpha: 1)] as CFArray
        if let gradient = CGGradient(colorsSpace: CGColorSpaceCreateDeviceRGB(), colors: colors, locations: [0, 1]) {
            context.drawLinearGradient(gradient, start: .zero, end: CGPoint(x: 0, y: size.height), options: [])
        }
        context.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 0.9))
        context.fill(CGRect(x: 0, y: 0, width: size.width, height: 54))
    }

    private static func fillRoundedRects(_ rects: [CGRect], radius: CGFloat, in context: CGContext) {
        context.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 0.16))
        for rect in rects {
            context.addPath(CGPath(roundedRect: rect, cornerWidth: radius, cornerHeight: radius, transform: nil))
        }
        context.fillPath()
    }

    /// `Picture.standard`, in points with a top-left origin.
    private static func drawScreen(in context: CGContext, size: CGSize) {
        drawBackground(in: context, size: size)
        let rows = (0..<3).map { CGRect(x: 24, y: 200 + CGFloat($0) * 70, width: size.width - 48, height: 50) }
        fillRoundedRects(rows, radius: 12, in: context)
    }

    /// `Picture.twoPanesSideways` as it looks upright, in points with a top-left origin: a list
    /// in the left pane and cards in the right, either side of the middle where the hinge runs.
    private static func drawTwoPanes(in context: CGContext, size: CGSize) {
        drawBackground(in: context, size: size)
        let pane = size.width / 2
        let rows = (0..<5).map { CGRect(x: 24, y: 96 + CGFloat($0) * 64, width: pane - 48, height: 48) }
        fillRoundedRects(rows, radius: 12, in: context)
        let cardWidth = (pane - 60) / 2
        let cards = [
            CGRect(x: pane + 24, y: 96, width: pane - 48, height: 220),
            CGRect(x: pane + 24, y: 332, width: cardWidth, height: 140),
            CGRect(x: pane + 36 + cardWidth, y: 332, width: cardWidth, height: 140),
        ]
        fillRoundedRects(cards, radius: 16, in: context)
    }
}

/// An `AgentServer` that does nothing but report what it is told to, for previews and UI tests.
public final class FakeAgentServer: AgentServer {
    private let statusBroadcaster = Broadcaster<AgentServerStatus>(delivery: .latestOnly, replaysLatest: true, initial: .stopped)
    private let activityBroadcaster = Broadcaster<AgentActivity>(delivery: .everyValue, replaysLatest: false)

    private let disconnects = Mutex(0)

    public init() {}

    /// How many times `disconnectAll()` was called.
    public var disconnectAllCount: Int { disconnects.withLock { $0 } }

    public var status: AgentServerStatus { statusBroadcaster.latest ?? .stopped }

    public func start() async throws { statusBroadcaster.send(.running(clientCount: 0)) }
    public func stop() async { statusBroadcaster.send(.stopped) }
    public func disconnectAll() async { disconnects.withLock { $0 += 1 } }
    public func statusUpdates() -> AsyncStream<AgentServerStatus> { statusBroadcaster.stream() }
    public func activity() -> AsyncStream<AgentActivity> { activityBroadcaster.stream() }

    /// Publishes an activity as if an agent had made a tool call.
    public func emit(_ activity: AgentActivity) { activityBroadcaster.send(activity) }
    public func setStatus(_ status: AgentServerStatus) { statusBroadcaster.send(status) }
}

// MARK: - Fake app icons

enum FakeAppIcon {
    static func png(letter: String, seed: String, side: Int = 120) -> Data? {
        // A stable hue per bundle identifier (not `hashValue`, which changes every launch).
        let hue = CGFloat(seed.utf8.reduce(UInt32(7)) { ($0 &* 31) &+ UInt32($1) } % 360) / 360
        let colour = CGColor(colorSpace: CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB(), components: Self.rgb(hue: hue) + [1])
        guard
            let colour,
            let context = CGContext(
                data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: 0,
                space: CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            )
        else { return nil }
        context.setFillColor(colour)
        context.fill(CGRect(x: 0, y: 0, width: side, height: side))

        let font = CTFontCreateWithName("HelveticaNeue-Bold" as CFString, CGFloat(side) * 0.56, nil)
        let text = NSAttributedString(string: letter.uppercased(), attributes: [
            NSAttributedString.Key(kCTFontAttributeName as String): font,
            NSAttributedString.Key(kCTForegroundColorAttributeName as String): CGColor(gray: 1, alpha: 1),
        ])
        let line = CTLineCreateWithAttributedString(text)
        let bounds = CTLineGetBoundsWithOptions(line, .useOpticalBounds)
        context.textPosition = CGPoint(x: (CGFloat(side) - bounds.width) / 2 - bounds.minX, y: (CGFloat(side) - bounds.height) / 2 - bounds.minY)
        CTLineDraw(line, context)

        guard let image = context.makeImage() else { return nil }
        let data = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(data, "public.png" as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(destination, image, nil)
        return CGImageDestinationFinalize(destination) ? data as Data : nil
    }

    /// A mid-bright, fairly saturated colour of `hue` (0 to 1) as red, green, blue.
    private static func rgb(hue: CGFloat) -> [CGFloat] {
        let saturation: CGFloat = 0.62, brightness: CGFloat = 0.82
        let sector = hue * 6
        let chroma = brightness * saturation
        let x = chroma * (1 - abs(sector.truncatingRemainder(dividingBy: 2) - 1))
        let m = brightness - chroma
        let (r, g, b): (CGFloat, CGFloat, CGFloat) = switch Int(sector) % 6 {
        case 0: (chroma, x, 0)
        case 1: (x, chroma, 0)
        case 2: (0, chroma, x)
        case 3: (0, x, chroma)
        case 4: (x, 0, chroma)
        default: (chroma, 0, x)
        }
        return [r + m, g + m, b + m]
    }
}


extension DeviceSettingsState {
    fileprivate func clearing(_ key: DeviceSettingKey) -> DeviceSettingsState {
        var copy = self
        switch key {
        case .appearance: copy.appearance = nil
        case .contentSize: copy.contentSize = nil
        case .increaseContrast: copy.increaseContrast = nil
        case .reduceMotion: copy.reduceMotion = nil
        case .reduceTransparency: copy.reduceTransparency = nil
        case .showBorders: copy.showBorders = nil
        case .voiceOver: copy.voiceOver = nil
        case .slowAnimations: copy.slowAnimations = nil
        case .colorFilter: copy.colorFilter = nil
        case .liquidGlass: copy.liquidGlass = nil
        case .volume: copy.volume = nil
        case .audioOutput: copy.audioOutput = nil
        case .audioInput: copy.audioInput = nil
        case .batteryLevel: copy.batteryLevel = nil
        case .charger: copy.charger = nil
        case .batteryStatus: copy.batteryStatus = nil
        case .batteryHealth: copy.batteryHealth = nil
        case .networkSpeed: copy.networkSpeed = nil
        case .networkLatency: copy.networkLatency = nil
        case .cellularData: copy.cellularData = nil
        case .cellularVoice: copy.cellularVoice = nil
        case .signalStrength: copy.signalStrength = nil
        case .airplaneMode: copy.airplaneMode = nil
        case .simulatedLocation: copy.simulatedLocation = nil
        }
        return copy
    }
}

// MARK: Emulator snapshots

/// An emulator keeps its snapshots in memory, newest first; any other device has none.
extension FakeSession: EmulatorSnapshotSession {
    public var snapshotsUnsupportedReason: String? {
        device.kind == .emulator ? nil : "Only Android emulators keep snapshots; \(device.name) is not one."
    }

    /// Replaces the emulator's snapshots.
    public func setSnapshots(_ snapshots: [EmulatorSnapshot]) {
        state.withLock { $0.snapshots = snapshots }
    }

    public func snapshots() async throws -> [EmulatorSnapshot] {
        try requireSnapshots()
        return state.withLock { $0.snapshots }
    }

    public func snapshotThumbnail(_ snapshot: EmulatorSnapshot) async throws -> Data? { nil }

    @discardableResult
    public func saveSnapshot(named name: String) async throws -> EmulatorSnapshot {
        try requireSnapshots()
        let name = try EmulatorSnapshotName.check(name)
        return try state.withLock { state in
            if EmulatorSnapshotName.isTaken(name, in: state.snapshots) {
                throw DeviceError.operationFailed("\(device.name) already has a snapshot named “\(name)”.")
            }
            let snapshot = EmulatorSnapshot(
                id: EmulatorSnapshotName.id(for: name, taken: state.snapshots.map(\.id)), name: name,
                createdAt: Date(timeIntervalSince1970: 1_765_000_000), sizeBytes: 2_000_000_000, status: .compatible)
            state.snapshots.insert(snapshot, at: 0)
            state.events.append(.snapshotSaved(name))
            return snapshot
        }
    }

    public func loadSnapshot(named name: String) async throws {
        try requireSnapshots()
        try state.withLock { state in
            guard let found = EmulatorSnapshotName.find(name, in: state.snapshots) else {
                throw DeviceError.operationFailed("\(device.name) has no snapshot named “\(name)”.")
            }
            for index in state.snapshots.indices {
                if state.snapshots[index].id == found.id {
                    state.snapshots[index].status = .loaded
                } else if state.snapshots[index].status == .loaded {
                    state.snapshots[index].status = .compatible
                }
            }
            state.events.append(.snapshotLoaded(name))
        }
    }

    public func deleteSnapshot(named name: String) async throws {
        try requireSnapshots()
        try state.withLock { state in
            guard let found = EmulatorSnapshotName.find(name, in: state.snapshots) else {
                throw DeviceError.operationFailed("\(device.name) has no snapshot named “\(name)”.")
            }
            state.snapshots.removeAll { $0.id == found.id }
            state.events.append(.snapshotDeleted(name))
        }
    }

    private func requireSnapshots() throws {
        if snapshotsUnsupportedReason != nil { throw DeviceError.unsupported("snapshots") }
    }
}
