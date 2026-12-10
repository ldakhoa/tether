import Foundation
import Synchronization
import TetherCore

/// Android emulators (AVDs) from the Android SDK on this Mac.
///
/// Tether starts emulators itself, always without a window (`-no-window`), and talks to them
/// over their own protocols: the adb daemon inside the device on the emulator's adb port, the
/// emulator's gRPC control service for frames and input, and its console for the location and
/// stopping. No adb or Java binary is run, and an adb server someone else runs is left alone.
///
/// Running emulators are found from the `avd/running/pid_<pid>.ini` files every emulator writes,
/// so emulators started from Android Studio show up too. Those were usually started without
/// gRPC; their sessions fall back to adb for frames (a few per second) and input.
///
/// ## Changes Tether leaves on an emulator
///
/// Rotation sets `system/accelerometer_rotation` to 0 and `system/user_rotation`, and the text
/// size sets `system/font_scale`, as Settings would. Nothing else changes unless a caller asks.
public final class AndroidBackend: DeviceBackend {
    public static let backendID = "android"

    public let id = AndroidBackend.backendID
    public let displayName = "Android Emulators"

    private struct State {
        var sdk: Result<AndroidSDK, SetupFailure>?
        var booted: Set<Int32> = []
        var booting: Set<String> = []
        var pollTask: Task<Void, Never>?
    }

    private let sdkOverride: AndroidSDK?
    private let consolePorts: [Int]
    private let state = Mutex(State())
    private let changes = Broadcaster<[DeviceDescriptor]>(delivery: .latestOnly, replaysLatest: true)

    /// - Parameters:
    ///   - sdk: The SDK to use; found from the environment by default.
    ///   - consolePorts: Console ports `boot` may start an emulator on (the adb port is one
    ///     higher). By default the range adb scans, 5554–5584, so other adb tools see it too.
    public init(sdk: AndroidSDK? = nil, consolePorts: [Int] = Array(stride(from: 5554, through: 5584, by: 2))) {
        self.sdkOverride = sdk
        self.consolePorts = consolePorts
    }

    deinit {
        state.withLock { $0.pollTask }?.cancel()
        changes.finish()
    }

    // MARK: SDK

    func sdk() -> Result<AndroidSDK, SetupFailure> {
        if let sdkOverride { return .success(sdkOverride) }
        return state.withLock { state in
            if case .success(let sdk)? = state.sdk { return .success(sdk) }
            // A failure is looked up again next time, so installing the SDK is picked up.
            let located = AndroidSDK.locate()
            state.sdk = located
            return located
        }
    }

    func sdkOrThrow() throws -> AndroidSDK {
        switch sdk() {
        case .success(let sdk): return sdk
        case .failure(let failure):
            throw DeviceError.backendUnavailable(failure.recovery.map { "\(failure.reason) \($0)" } ?? failure.reason)
        }
    }

    // MARK: DeviceBackend

    public func availability() async -> BackendAvailability {
        switch sdk() {
        case .success:
            return .available
        case .failure(let failure):
            return .unavailable(reason: failure.reason, recovery: failure.recovery)
        }
    }

    public func devices() async throws -> [DeviceDescriptor] {
        let sdk = try sdkOrThrow()
        let avds = sdk.avds()
        let running = AndroidSDK.runningEmulators()
        let bootingNames = state.withLock { $0.booting }

        // Ask each running emulator that has not finished booting yet whether it has now.
        let unknown = running.filter { emulator in !state.withLock { $0.booted.contains(emulator.processID) } }
        let finished = await withTaskGroup(of: Int32?.self) { group in
            for emulator in unknown {
                group.addTask { await Self.hasFinishedBooting(emulator) ? emulator.processID : nil }
            }
            var finished: Set<Int32> = []
            for await pid in group { if let pid { finished.insert(pid) } }
            return finished
        }
        let booted = state.withLock { state -> Set<Int32> in
            state.booted.formUnion(finished)
            state.booted.formIntersection(running.map(\.processID))
            return state.booted
        }

        var descriptors: [DeviceDescriptor] = []
        var seen: Set<String> = []
        for avd in avds {
            let emulator = running.first { $0.avdName == avd.name }
            descriptors.append(
                Self.descriptor(
                    for: avd, emulator: emulator, isBooted: emulator.map { booted.contains($0.processID) } ?? false,
                    isStarting: bootingNames.contains(avd.name)))
            seen.insert(avd.name)
        }
        // Emulators whose AVD lives elsewhere (another ANDROID_AVD_HOME).
        for emulator in running where !seen.contains(emulator.avdName) {
            descriptors.append(
                DeviceDescriptor(
                    id: DeviceID(emulator.avdName), name: emulator.avdName.replacingOccurrences(of: "_", with: " "),
                    kind: .emulator, platform: .android, osVersion: "", modelName: "Android Emulator",
                    state: booted.contains(emulator.processID) ? .booted : .booting, backendID: Self.backendID))
        }
        return descriptors
    }

    static func descriptor(for avd: AVD, emulator: RunningEmulator?, isBooted: Bool, isStarting: Bool) -> DeviceDescriptor {
        var state: DeviceState = emulator == nil ? (isStarting ? .booting : .shutdown) : (isBooted ? .booted : .booting)
        var reason: String?
        if emulator == nil && !isStarting {
            if avd.systemImageURL == nil {
                state = .unavailable
                reason = "Its system image is not installed."
            } else if let abi = avd.abi, !SystemImage(path: "", apiLevel: 0, tag: "", tagDisplay: "", abi: abi).runsNatively {
                state = .unavailable
                reason = "Its \(abi) system image does not run on this Mac."
            }
        }
        return DeviceDescriptor(
            id: DeviceID(avd.name), name: avd.displayName, kind: .emulator, platform: .android,
            osVersion: avd.apiLevel.map(AndroidParsing.androidVersion(apiLevel:)) ?? "",
            modelName: avd.modelName, modelIdentifier: avd.config["hw.device.name"], state: state,
            backendID: backendID, unavailabilityReason: reason, formFactor: avd.formFactor)
    }

    public func deviceChanges() -> AsyncStream<[DeviceDescriptor]> {
        let stream = changes.stream()
        startPollingIfNeeded()
        return stream
    }

    private func startPollingIfNeeded() {
        state.withLock { state in
            guard state.pollTask == nil else { return }
            state.pollTask = Task { [weak self] in
                var last: [DeviceDescriptor]?
                while !Task.isCancelled {
                    guard let self else { return }
                    let current = (try? await self.devices()) ?? []
                    if current != last {
                        self.changes.send(current)
                        last = current
                    }
                    try? await Task.sleep(for: .seconds(2))
                }
            }
        }
    }

    // MARK: Booting

    public func boot(_ id: DeviceID) async throws {
        try await boot(id, consolePort: nil)
    }

    /// `options.coldBoot` starts the emulator without its saved state; `slim` does not apply.
    public func boot(_ id: DeviceID, options: BootOptions) async throws {
        try await boot(id, consolePort: nil, coldBoot: options.coldBoot)
    }

    /// Starts the AVD without a window and waits until Android has finished booting.
    /// - Parameters:
    ///   - consolePort: The console port to use; by default the first free one of `consolePorts`.
    ///   - coldBoot: Boot Android from the start instead of resuming the state the emulator saved
    ///     when it last stopped (`-no-snapshot-load`). It still saves its state when it stops.
    ///     Refused for an emulator that is already running.
    public func boot(_ id: DeviceID, consolePort: Int?, coldBoot: Bool = false, timeout: Duration = .seconds(300)) async throws {
        let sdk = try sdkOrThrow()
        guard let avd = sdk.avd(named: id.rawValue) else { throw DeviceError.deviceNotFound(id.rawValue) }
        if let running = AndroidSDK.runningEmulators().first(where: { $0.avdName == avd.name }) {
            if coldBoot {
                throw DeviceError.operationFailed("\(avd.displayName) is already running. Shut it down first to start it with a cold boot.")
            }
            try await waitUntilBooted(running, name: avd.displayName, timeout: timeout)
            return
        }
        let descriptor = Self.descriptor(for: avd, emulator: nil, isBooted: false, isStarting: false)
        if descriptor.state == .unavailable {
            throw DeviceError.operationFailed("\(avd.displayName) cannot start: \(descriptor.unavailabilityReason ?? "unavailable").")
        }
        guard let port = try consolePort ?? freeConsolePort() else {
            throw DeviceError.operationFailed("Every emulator console port from \(consolePorts.first ?? 0) to \(consolePorts.last ?? 0) is taken.")
        }
        let grpcPort = (port + 3000...port + 3100).first { !LoopbackSocket.isListening(port: $0) } ?? port + 3000

        state.withLock { _ = $0.booting.insert(avd.name) }
        defer { state.withLock { _ = $0.booting.remove(avd.name) } }

        let process = try launchEmulator(sdk: sdk, avd: avd, consolePort: port, grpcPort: grpcPort, coldBoot: coldBoot)
        let deadline = ContinuousClock.now + timeout
        // Wait for the emulator to announce itself, then for Android.
        var running: RunningEmulator?
        while running == nil {
            if !process.isRunning {
                throw DeviceError.operationFailed("The emulator for \(avd.displayName) stopped while starting: \(Self.logTail(port: port))")
            }
            if ContinuousClock.now > deadline { throw DeviceError.timedOut("\(avd.displayName) to start") }
            running = AndroidSDK.runningEmulators().first { $0.processID == process.processIdentifier }
            if running == nil { try await Task.sleep(for: .milliseconds(500)) }
        }
        try await waitUntilBooted(running!, name: avd.displayName, timeout: deadline - ContinuousClock.now)
    }

    private func freeConsolePort() throws -> Int? {
        let used = Set(AndroidSDK.runningEmulators().flatMap { [$0.consolePort, $0.adbPort] })
        return consolePorts.first { port in
            !used.contains(port) && !used.contains(port + 1) && !LoopbackSocket.isListening(port: port)
                && !LoopbackSocket.isListening(port: port + 1)
        }
    }

    /// What the emulator is started with: no window, no audio, the console and gRPC ports, and
    /// with `coldBoot`, `-no-snapshot-load`, which boots Android from the start and still saves
    /// the state when the emulator stops.
    static func emulatorArguments(avdName: String, consolePort: Int, grpcPort: Int, coldBoot: Bool) -> [String] {
        var arguments = [
            "-avd", avdName, "-no-window", "-no-audio", "-no-boot-anim",
            "-port", String(consolePort), "-grpc", String(grpcPort),
            // The emulator listens for gRPC on every interface; the token keeps others out.
            "-grpc-use-token",
        ]
        if coldBoot { arguments.append("-no-snapshot-load") }
        return arguments
    }

    private func launchEmulator(sdk: AndroidSDK, avd: AVD, consolePort: Int, grpcPort: Int, coldBoot: Bool) throws -> Process {
        let process = Process()
        process.executableURL = sdk.emulatorURL
        process.arguments = Self.emulatorArguments(
            avdName: avd.name, consolePort: consolePort, grpcPort: grpcPort, coldBoot: coldBoot)
        var environment = ProcessInfo.processInfo.environment
        environment["ANDROID_AVD_HOME"] = sdk.avdHome.path
        environment["ANDROID_SDK_ROOT"] = sdk.root.path
        process.environment = environment
        let log = Self.logURL(port: consolePort)
        try? FileManager.default.createDirectory(at: log.deletingLastPathComponent(), withIntermediateDirectories: true)
        FileManager.default.createFile(atPath: log.path, contents: nil)
        let handle = try FileHandle(forWritingTo: log)
        process.standardOutput = handle
        process.standardError = handle
        process.standardInput = FileHandle.nullDevice
        do {
            try process.run()
        } catch {
            throw DeviceError.operationFailed("Could not start the emulator: \(error.localizedDescription)")
        }
        return process
    }

    static func logURL(port: Int) -> URL {
        URL.cachesDirectory.appending(path: "dev.tether.android/emulator-\(port).log")
    }

    static func logTail(port: Int) -> String {
        let text = (try? String(contentsOf: logURL(port: port), encoding: .utf8)) ?? ""
        let lines = text.split(whereSeparator: \.isNewline).suffix(3).joined(separator: " ")
        return lines.isEmpty ? "it printed nothing." : lines
    }

    private func waitUntilBooted(_ emulator: RunningEmulator, name: String, timeout: Duration) async throws {
        let deadline = ContinuousClock.now + timeout
        while !(await Self.hasFinishedBooting(emulator)) {
            if kill(emulator.processID, 0) != 0 { throw DeviceError.operationFailed("The emulator for \(name) stopped while booting.") }
            if ContinuousClock.now > deadline { throw DeviceError.timedOut("\(name) to finish booting") }
            try await Task.sleep(for: .seconds(1))
        }
        _ = state.withLock { $0.booted.insert(emulator.processID) }
    }

    /// True once adb answers and Android says `sys.boot_completed`.
    static func hasFinishedBooting(_ emulator: RunningEmulator) async -> Bool {
        guard let key = try? AdbKey.load(),
            let adb = try? await AdbConnection.connect(port: emulator.adbPort, key: key, timeout: .seconds(3))
        else { return false }
        defer { adb.close() }
        let result = try? await adb.shell("getprop sys.boot_completed", timeout: .seconds(5))
        return result?.output.trimmingCharacters(in: .whitespacesAndNewlines) == "1"
    }

    public func shutdown(_ id: DeviceID) async throws {
        guard let emulator = AndroidSDK.runningEmulators().first(where: { $0.avdName == id.rawValue }) else { return }
        // The console's "kill" lets the emulator save its state and exit; SIGTERM is the fallback.
        if let console = try? EmulatorConsole(port: emulator.consolePort) {
            _ = try? await console.commandAsync("kill")
            console.close()
        } else {
            kill(emulator.processID, SIGTERM)
        }
        let deadline = ContinuousClock.now + .seconds(60)
        while kill(emulator.processID, 0) == 0 {
            if ContinuousClock.now > deadline {
                kill(emulator.processID, SIGTERM)
                throw DeviceError.timedOut("the emulator to stop")
            }
            try await Task.sleep(for: .milliseconds(500))
        }
        _ = state.withLock { $0.booted.remove(emulator.processID) }
    }

    // MARK: Sessions

    public func openSession(for id: DeviceID) async throws -> any DeviceSession {
        try await openAndroidSession(for: id)
    }

    /// Like `openSession(for:)`, typed for callers that want Android specifics.
    public func openAndroidSession(for id: DeviceID) async throws -> AndroidSession {
        let descriptor = try await devices().first { $0.id == id }
        guard let descriptor else { throw DeviceError.deviceNotFound(id.rawValue) }
        guard descriptor.state == .booted,
            let emulator = AndroidSDK.runningEmulators().first(where: { $0.avdName == id.rawValue })
        else { throw DeviceError.notBooted(descriptor.name) }
        let avd = try? sdkOrThrow().avd(named: id.rawValue)
        return try await AndroidSession.open(device: descriptor, emulator: emulator, foldableSpec: avd?.foldableSpec)
    }

    // MARK: Creating and removing AVDs

    public var supportsDeviceManagement: Bool { true }

    /// Foldable hardware profile for creating foldable AVDs.
    struct FoldableProfile: Sendable {
        var axis: FoldAxis
        /// When set on API 34+, creates a dual-display foldable (Pixel Fold / Pixel 9 Pro Fold).
        var dualDisplayCover: (width: Int, height: Int, density: Int)?
        /// Sub-region cover dimensions (`hw.displayRegion.0.1.*`), used for single-display
        /// foldables and as fallback on older API levels.
        var coverRegion: (x: Int, y: Int, width: Int, height: Int)
        var hingeArea: String
    }

    struct AVDProfile: Sendable {
        var template: DeviceTemplate
        var width: Int
        var height: Int
        var density: Int
        var foldable: FoldableProfile?
    }

    /// Hardware profiles a new AVD can have: phones, tablets, and book/flip foldables.
    static let profiles: [AVDProfile] = [
        AVDProfile(
            template: DeviceTemplate(id: "phone", name: "Phone (1080 × 2340, 440 dpi)", platform: .android, modelIdentifier: "pixel_5"),
            width: 1080, height: 2340, density: 440, foldable: nil
        ),
        AVDProfile(
            template: DeviceTemplate(id: "pixel-9", name: "Pixel 9 (1080 × 2424, 420 dpi)", platform: .android, modelIdentifier: "pixel_9"),
            width: 1080, height: 2424, density: 420, foldable: nil
        ),
        AVDProfile(
            template: DeviceTemplate(id: "small-phone", name: "Small Phone (720 × 1280, 320 dpi)", platform: .android, modelIdentifier: "pixel"),
            width: 720, height: 1280, density: 320, foldable: nil
        ),
        AVDProfile(
            template: DeviceTemplate(id: "tablet", name: "Tablet (1600 × 2560, 320 dpi)", platform: .android, modelIdentifier: "pixel_c"),
            width: 1600, height: 2560, density: 320, foldable: nil
        ),
        AVDProfile(
            template: DeviceTemplate(
                id: "foldable-pixel",
                name: "Pixel 9 Pro Fold (2076 × 2152 · Foldable)",
                platform: .android,
                modelIdentifier: "pixel_9_pro_fold"
            ),
            width: 2076, height: 2152, density: 390,
            foldable: FoldableProfile(
                axis: .vertical,
                dualDisplayCover: nil,
                coverRegion: (x: 0, y: 0, width: 1038, height: 2152),
                hingeArea: "1038-0-0-2152"
            )
        ),
        AVDProfile(
            template: DeviceTemplate(
                id: "foldable-book",
                name: "7.6\" Book Foldable (1768 × 2208 · Foldable)",
                platform: .android,
                modelIdentifier: "7.6in_foldable"
            ),
            width: 1768, height: 2208, density: 420,
            foldable: FoldableProfile(
                axis: .vertical,
                dualDisplayCover: nil,
                coverRegion: (x: 0, y: 0, width: 884, height: 2208),
                hingeArea: "884-0-0-2208"
            )
        ),
        AVDProfile(
            template: DeviceTemplate(
                id: "foldable-flip",
                name: "6.7\" Flip Foldable (1080 × 2640 · Clamshell)",
                platform: .android,
                modelIdentifier: "6.7in_foldable"
            ),
            width: 1080, height: 2640, density: 420,
            foldable: FoldableProfile(
                axis: .horizontal,
                dualDisplayCover: nil,
                coverRegion: (x: 0, y: 0, width: 1080, height: 1320),
                hingeArea: "0-1320-1080-0"
            )
        ),
    ]

    public func catalog() async throws -> DeviceCatalog {
        let sdk = try sdkOrThrow()
        let runtimes = sdk.systemImages().filter(\.runsNatively).map { image in
            OSRuntime(
                id: image.path,
                name: "Android \(AndroidParsing.androidVersion(apiLevel: image.apiLevel)) (API \(image.apiLevel)) · \(image.tagDisplay)",
                platform: .android, version: AndroidParsing.androidVersion(apiLevel: image.apiLevel))
        }
        return DeviceCatalog(templates: Self.profiles.map(\.template), runtimes: runtimes)
    }

    public func createDevice(name: String, templateID: DeviceTemplate.ID, runtimeID: OSRuntime.ID) async throws -> DeviceDescriptor {
        let sdk = try sdkOrThrow()
        let displayName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let avdID = AndroidAVDFiles.avdID(from: displayName) else {
            throw DeviceError.operationFailed("An Android emulator's name needs at least one letter or digit to make its AVD ID from.")
        }
        guard let image = sdk.systemImages().first(where: { $0.path == runtimeID }) else {
            throw DeviceError.operationFailed("No installed system image \(runtimeID).")
        }
        guard let profile = Self.profiles.first(where: { $0.template.id == templateID }) else {
            throw DeviceError.operationFailed("No device profile \(templateID).")
        }
        let ini = sdk.avdHome.appending(path: "\(avdID).ini")
        let folder = sdk.avdHome.appending(path: "\(avdID).avd", directoryHint: .isDirectory)
        let fileManager = FileManager.default
        // Never overwrite: a name that makes the AVD ID of an existing emulator (the file system
        // ignores case) is refused.
        guard !fileManager.fileExists(atPath: ini.path), !fileManager.fileExists(atPath: folder.path) else {
            throw DeviceError.operationFailed("An Android emulator with the AVD ID \(avdID) already exists. Choose another name.")
        }
        try fileManager.createDirectory(at: folder, withIntermediateDirectories: true)
        let pointer = AndroidAVDFiles.pointer(folder: folder, avdHome: sdk.avdHome, apiLevel: image.apiLevel)
        let config = AndroidAVDFiles.config(
            name: avdID, displayName: displayName, image: image, width: profile.width, height: profile.height,
            density: profile.density, deviceName: profile.template.modelIdentifier ?? "generic",
            foldable: profile.foldable)
        do {
            try config.write(to: folder.appending(path: "config.ini"), atomically: true, encoding: .utf8)
            try pointer.write(to: ini, atomically: true, encoding: .utf8)
        } catch {
            try? fileManager.removeItem(at: folder)
            try? fileManager.removeItem(at: ini)
            throw DeviceError.operationFailed("Could not write the AVD: \(error.localizedDescription)")
        }
        guard let avd = sdk.avd(named: avdID) else { throw DeviceError.operationFailed("The new AVD could not be read back.") }
        return Self.descriptor(for: avd, emulator: nil, isBooted: false, isStarting: false)
    }

    /// Removes the AVD's `<name>.ini` and the `.avd` folder it points to, and nothing else.
    public func deleteDevice(_ id: DeviceID) async throws {
        let sdk = try sdkOrThrow()
        guard let avd = sdk.avd(named: id.rawValue) else { throw DeviceError.deviceNotFound(id.rawValue) }
        if AndroidSDK.runningEmulators().contains(where: { $0.avdName == avd.name }) {
            try await shutdown(id)
        }
        guard avd.folderURL.pathExtension == "avd" else {
            throw DeviceError.operationFailed("\(avd.name)'s folder is not an .avd folder; not deleting it.")
        }
        try FileManager.default.removeItem(at: avd.folderURL)
        try FileManager.default.removeItem(at: avd.iniURL)
    }

    /// Erases the AVD's apps and data, as the emulator's `-wipe-data` would: removes the user
    /// data and cache images and the saved snapshots from its `.avd` folder
    /// (`AndroidAVDFiles.wipedFiles`), and nothing else, so the next boot makes them again from
    /// the system image and Android starts as new. `config.ini`, the `.ini` that points to the
    /// folder and any SD card stay. Refused while the emulator runs.
    public func wipeDeviceData(_ id: DeviceID) async throws {
        let sdk = try sdkOrThrow()
        guard let avd = sdk.avd(named: id.rawValue) else { throw DeviceError.deviceNotFound(id.rawValue) }
        if AndroidSDK.runningEmulators().contains(where: { $0.avdName == avd.name })
            || state.withLock({ $0.booting.contains(avd.name) })
        {
            throw DeviceError.operationFailed("\(avd.displayName) is running. Shut it down before wiping its data.")
        }
        guard avd.folderURL.pathExtension == "avd" else {
            throw DeviceError.operationFailed("\(avd.name)'s folder is not an .avd folder; not wiping it.")
        }
        let fileManager = FileManager.default
        let names = (try? fileManager.contentsOfDirectory(atPath: avd.folderURL.path)) ?? []
        for name in AndroidAVDFiles.wipedFiles(in: names) {
            do {
                try fileManager.removeItem(at: avd.folderURL.appending(path: name))
            } catch {
                throw DeviceError.operationFailed("Could not wipe \(avd.displayName): \(error.localizedDescription)")
            }
        }
    }

    /// The AVD's `.avd` folder, where its disk images, snapshots and `config.ini` live.
    public func deviceFolder(_ id: DeviceID) async -> URL? {
        guard case .success(let sdk) = sdk(), let avd = sdk.avd(named: id.rawValue) else { return nil }
        return FileManager.default.fileExists(atPath: avd.folderURL.path) ? avd.folderURL : nil
    }

    /// Changes the name the device list shows, `avd.ini.displayname` in the AVD's `config.ini`.
    /// The AVD ID and its files stay as they are, so whatever starts the emulator by its ID keeps
    /// working. As when creating one, two emulators may share a name but never an AVD ID. A
    /// running emulator keeps running; the list shows the new name straight away.
    public func renameDevice(_ id: DeviceID, to name: String) async throws {
        let sdk = try sdkOrThrow()
        guard let avd = sdk.avd(named: id.rawValue) else { throw DeviceError.deviceNotFound(id.rawValue) }
        let name = try AndroidAVDFiles.checkedDisplayName(name)
        let config = avd.folderURL.appending(path: "config.ini")
        let text = (try? String(contentsOf: config, encoding: .utf8)) ?? ""
        do {
            try AndroidAVDFiles.setting("avd.ini.displayname", to: name, in: text)
                .write(to: config, atomically: true, encoding: .utf8)
        } catch {
            throw DeviceError.operationFailed("Could not rename \(avd.displayName): \(error.localizedDescription)")
        }
    }
}

/// The two files that make an AVD.
enum AndroidAVDFiles {
    /// Turns a friendly display name like "Pixel 9 Pro Fold" into a safe AVD file/folder ID
    /// ("Pixel_9_Pro_Fold"). Returns nil when the name has no ASCII letters or digits.
    static func avdID(from displayName: String) -> String? {
        let trimmed = displayName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        var result = ""
        var lastWasSeparator = false
        for scalar in trimmed.unicodeScalars {
            let isSafe = (scalar.value >= 0x30 && scalar.value <= 0x39)
                || (scalar.value >= 0x41 && scalar.value <= 0x5A)
                || (scalar.value >= 0x61 && scalar.value <= 0x7A)
                || scalar == "." || scalar == "-" || scalar == "_"
            if isSafe {
                result.unicodeScalars.append(scalar)
                lastWasSeparator = false
            } else if !lastWasSeparator {
                result.append("_")
                lastWasSeparator = true
            }
        }
        let cleaned = result.trimmingCharacters(in: CharacterSet(charactersIn: "_."))
        guard cleaned.contains(where: { $0.isASCII && ($0.isLetter || $0.isNumber) }) else { return nil }
        return cleaned
    }

    /// Of the names in an `.avd` folder, those Wipe Data removes: the user data image
    /// (`userdata-qemu.img` and its `.qcow2` overlay), the cache and encryption key images, and
    /// the `snapshots` folder, whose saved states hold the old data too.
    static func wipedFiles(in names: [String]) -> [String] {
        let prefixes = ["userdata-qemu.img", "cache.img", "encryptionkey.img"]
        return names.filter { name in
            name == "snapshots" || prefixes.contains { name == $0 || name.hasPrefix("\($0).") }
        }.sorted()
    }

    /// A display name as `config.ini` can hold it: trimmed, not empty, on one line.
    static func checkedDisplayName(_ name: String) throws -> String {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw DeviceError.operationFailed("A device needs a name.") }
        guard !trimmed.unicodeScalars.contains(where: { CharacterSet.controlCharacters.contains($0) }) else {
            throw DeviceError.operationFailed("An Android emulator's name must be on one line.")
        }
        return trimmed
    }

    /// `text`, an `.ini` file, with `key` set to `value`: the line that sets it now says `value`,
    /// or a line is added at the end when none does. Every other line stays as it was.
    static func setting(_ key: String, to value: String, in text: String) -> String {
        var lines = text.components(separatedBy: "\n")
        let index = lines.firstIndex { line in
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            guard !trimmed.hasPrefix("#"), let equals = trimmed.firstIndex(of: "=") else { return false }
            return trimmed[..<equals].trimmingCharacters(in: .whitespaces) == key
        }
        if let index {
            let ending = lines[index].hasSuffix("\r") ? "\r" : ""
            lines[index] = "\(key)=\(value)\(ending)"
            return lines.joined(separator: "\n")
        }
        if lines.last == "" { lines.removeLast() }
        lines.append("\(key)=\(value)")
        return lines.joined(separator: "\n") + "\n"
    }

    static func pointer(folder: URL, avdHome: URL, apiLevel: Int) -> String {
        """
        avd.ini.encoding=UTF-8
        path=\(folder.path(percentEncoded: false))
        path.rel=avd/\(folder.lastPathComponent)
        target=android-\(apiLevel)

        """
    }

    static func config(
        name: String,
        displayName: String? = nil,
        image: SystemImage,
        width: Int,
        height: Int,
        density: Int,
        deviceName: String,
        foldable: AndroidBackend.FoldableProfile? = nil
    ) -> String {
        let cpu = image.abi.hasPrefix("arm64") ? "arm64" : image.abi.hasPrefix("x86_64") ? "x86_64" : image.abi
        let ramSize = (foldable != nil && image.apiLevel >= 34) ? "4096" : (image.apiLevel >= 33 ? "3072" : "2048")
        let shownName = displayName.flatMap { $0.isEmpty ? nil : $0 } ?? name
        var lines: [(String, String)] = [
            ("AvdId", name),
            ("avd.ini.displayname", shownName),
            ("avd.ini.encoding", "UTF-8"),
            ("abi.type", image.abi),
            ("hw.cpu.arch", cpu),
            ("hw.cpu.ncore", "4"),
            ("hw.ramSize", ramSize),
            ("vm.heapSize", "256"),
            ("disk.dataPartition.size", "4G"),
            ("image.sysdir.1", image.path),
            ("tag.id", image.tag),
            ("tag.display", image.tagDisplay),
            ("hw.device.name", deviceName),
            ("hw.lcd.width", String(width)),
            ("hw.lcd.height", String(height)),
            ("hw.lcd.density", String(density)),
            ("hw.keyboard", "yes"),
            ("hw.mainKeys", "no"),
            ("hw.gpu.enabled", "yes"),
            ("hw.gpu.mode", "auto"),
            ("hw.audioInput", "no"),
            ("hw.camera.back", "none"),
            ("hw.camera.front", "none"),
            ("hw.sdCard", "no"),
            ("hw.accelerometer", "yes"),
            ("hw.gps", "yes"),
            ("hw.sensors.orientation", "yes"),
            ("showDeviceFrame", "no"),
            ("PlayStore.enabled", "false"),
        ]
        if let foldable {
            let hingeType = foldable.axis == .horizontal ? "0" : "1"
            lines.append(contentsOf: [
                ("hw.keyboard.lid", "yes"),
                ("hw.sensor.hinge", "yes"),
                ("hw.sensor.hinge.count", "1"),
                ("hw.sensor.hinge.type", hingeType),
                ("hw.sensor.hinge.sub_type", "1"),
                ("hw.sensor.hinge.ranges", "0-180"),
                ("hw.sensor.hinge.defaults", "180"),
                ("hw.sensor.hinge.areas", foldable.hingeArea),
                ("hw.sensor.posture_list", "1, 2, 3"),
                ("hw.sensor.hinge_angles_posture_definitions", "0-30, 30-150, 150-180"),
                ("hw.sensor.hinge.fold_to_displayRegion.0.1_at_posture", "1"),
                ("hw.displayRegion.0.1.xOffset", String(foldable.coverRegion.x)),
                ("hw.displayRegion.0.1.yOffset", String(foldable.coverRegion.y)),
                ("hw.displayRegion.0.1.width", String(foldable.coverRegion.width)),
                ("hw.displayRegion.0.1.height", String(foldable.coverRegion.height)),
            ])
            if let dual = foldable.dualDisplayCover {
                lines.append(contentsOf: [
                    ("hw.display1.width", String(dual.width)),
                    ("hw.display1.height", String(dual.height)),
                    ("hw.display1.density", String(dual.density)),
                    ("hw.display1.xOffset", "-1"),
                    ("hw.display1.yOffset", "-1"),
                    ("hw.display1.flag", "0"),
                ])
            }
        }
        return lines.map { "\($0.0)=\($0.1)" }.joined(separator: "\n") + "\n"
    }
}
