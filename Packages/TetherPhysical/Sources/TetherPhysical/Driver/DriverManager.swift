import Foundation
import Synchronization
import TetherCore

/// Where the driver runs.
public struct DriverDestination: Hashable, Sendable {
    /// The UDID `xcodebuild -destination id=` takes (the hardware UDID for a device).
    public var udid: String
    public var isSimulator: Bool

    public init(udid: String, isSimulator: Bool) {
        self.udid = udid
        self.isSimulator = isSimulator
    }

    var xcodebuildDestination: String {
        "platform=\(isSimulator ? "iOS Simulator" : "iOS"),id=\(udid)"
    }

    var sdkSuffix: String { isSimulator ? "iphonesimulator" : "iphoneos" }
}

/// How to build and sign the driver. Nothing here is stored in the repo: the team and bundle
/// prefix come from the app's preferences (`resolved(team:bundlePrefix:projectURL:environment:)`)
/// or, for the command-line tools and tests, from the environment.
public struct DriverConfiguration: Hashable, Sendable {
    /// `Driver/TetherDriver.xcodeproj`.
    public var projectURL: URL
    /// Where xcodebuild puts its build products.
    public var derivedDataURL: URL
    /// The Apple developer team that signs the runner on a device. Unused on a simulator.
    public var developmentTeam: String?
    /// The runner's bundle identifier is `<prefix>.TetherDriverUITests.xctrunner`. A device
    /// build needs a prefix the team may register.
    public var bundlePrefix: String?

    public static let teamVariable = "TETHER_DEVELOPMENT_TEAM"
    public static let bundlePrefixVariable = "TETHER_BUNDLE_PREFIX"
    public static let projectVariable = "TETHER_DRIVER_PROJECT"
    /// Overrides where the driver is built, so a test or a second checkout keeps its build apart
    /// from the one the app uses.
    public static let derivedDataVariable = "TETHER_DRIVER_DERIVED_DATA"

    public init(projectURL: URL, derivedDataURL: URL, developmentTeam: String? = nil, bundlePrefix: String? = nil) {
        self.projectURL = projectURL
        self.derivedDataURL = derivedDataURL
        self.developmentTeam = developmentTeam
        self.bundlePrefix = bundlePrefix
    }

    /// The prefix the project uses when none is given.
    public static let projectBundlePrefix = "dev.tether.driver"

    /// The runner's name in the test target; the installed app is `<prefix>.<name>.xctrunner`.
    static let runnerTargetName = "TetherDriverUITests"

    /// Reads the team and prefix from `TETHER_DEVELOPMENT_TEAM` and `TETHER_BUNDLE_PREFIX`, and
    /// finds the project next to this source file unless `TETHER_DRIVER_PROJECT` says otherwise,
    /// building into `TETHER_DRIVER_DERIVED_DATA` when it is set.
    public static func fromEnvironment(_ environment: [String: String] = ProcessInfo.processInfo.environment) -> DriverConfiguration {
        let project = environment[projectVariable].flatMap { $0.isEmpty ? nil : URL(filePath: $0) } ?? defaultProjectURL
        let derivedData = environment[derivedDataVariable].flatMap { $0.isEmpty ? nil : URL(filePath: $0, directoryHint: .isDirectory) }
        return DriverConfiguration(
            projectURL: project,
            derivedDataURL: derivedData ?? defaultDerivedDataURL,
            developmentTeam: nonEmpty(environment[teamVariable]),
            bundlePrefix: nonEmpty(environment[bundlePrefixVariable])
        )
    }

    /// The app's choice: the team and prefix the person chose and the project the app copied
    /// out of its bundle, each falling back to the environment and then to the defaults. A team
    /// without a prefix gets `defaultBundlePrefix(forTeam:)`.
    public static func resolved(
        team: String?,
        bundlePrefix: String?,
        projectURL: URL?,
        environment: [String: String] = ProcessInfo.processInfo.environment
    ) -> DriverConfiguration {
        var configuration = fromEnvironment(environment)
        if let projectURL { configuration.projectURL = projectURL }
        if let team = nonEmpty(team) {
            configuration.developmentTeam = team
            configuration.bundlePrefix = nonEmpty(bundlePrefix) ?? defaultBundlePrefix(forTeam: team)
        } else if let bundlePrefix = nonEmpty(bundlePrefix) {
            configuration.bundlePrefix = bundlePrefix
        }
        return configuration
    }

    /// `dev.tether.driver.<team, lowercased>`: bundle identifiers are unique across every team,
    /// so a prefix shared by everyone could be taken; one with the team in it is the team's own.
    public static func defaultBundlePrefix(forTeam team: String) -> String {
        let cleaned = team.lowercased().filter { $0.isASCII && ($0.isLetter || $0.isNumber) }
        return cleaned.isEmpty ? projectBundlePrefix : "\(projectBundlePrefix).\(cleaned)"
    }

    /// Whether `prefix` can start a bundle identifier: letters, digits, hyphens and dots, in
    /// parts that are not empty.
    public static func isValidBundlePrefix(_ prefix: String) -> Bool {
        let parts = prefix.split(separator: ".", omittingEmptySubsequences: false)
        guard !parts.isEmpty else { return false }
        return parts.allSatisfy { part in
            !part.isEmpty && part.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-") }
        }
    }

    /// The bundle identifier of the runner as installed on a device.
    public var runnerBundleID: String {
        "\(bundlePrefix ?? Self.projectBundlePrefix).\(Self.runnerTargetName).xctrunner"
    }

    /// `~/Library/Caches/dev.tether.physical/DriverDerivedData`.
    public static var defaultDerivedDataURL: URL {
        let caches = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first ?? FileManager.default.temporaryDirectory
        return caches.appending(path: "dev.tether.physical/DriverDerivedData", directoryHint: .isDirectory)
    }

    private static func nonEmpty(_ value: String?) -> String? {
        guard let value = value?.trimmingCharacters(in: .whitespacesAndNewlines), !value.isEmpty else { return nil }
        return value
    }

    /// `Packages/TetherPhysical/Driver/TetherDriver.xcodeproj`, found from this file's path: for
    /// the package's own tests and tools. The app builds from a copy it carries.
    public static var defaultProjectURL: URL {
        #if DEBUG
        URL(filePath: #filePath)
            .deletingLastPathComponent()  // Driver
            .deletingLastPathComponent()  // TetherPhysical
            .deletingLastPathComponent()  // Sources
            .deletingLastPathComponent()  // package root
            .appending(path: "Driver/TetherDriver.xcodeproj", directoryHint: .isDirectory)
        #else
        // Release builds carry the project and must not embed the build machine's path.
        let bundle = Bundle.main
        let root = bundle.bundleURL.pathExtension == "app"
            ? (bundle.resourceURL ?? bundle.bundleURL).appending(path: "DriverProject")
            : (bundle.executableURL ?? bundle.bundleURL).deletingLastPathComponent()
                .deletingLastPathComponent().appending(path: "driver")
        return root.appending(path: "Driver/TetherDriver.xcodeproj", directoryHint: .isDirectory)
        #endif
    }

    /// Build settings for `xcodebuild`. Throws when a device build has no team.
    func buildSettings(for destination: DriverDestination) throws -> [String] {
        var settings: [String] = []
        if let bundlePrefix { settings.append("TETHER_BUNDLE_PREFIX=\(bundlePrefix)") }
        if destination.isSimulator {
            // Simulators run ad-hoc signed code; no team or profile is needed.
            settings.append("CODE_SIGN_IDENTITY=-")
            settings.append("CODE_SIGN_STYLE=Manual")
            settings.append("DEVELOPMENT_TEAM=")
        } else {
            guard let developmentTeam else {
                throw DeviceError.operationFailed(
                    "Building the input driver for a device needs your Apple developer team. In Tether, choose Set Up Control… on the device and pick a team; for the command-line tools, set \(Self.teamVariable) to your team ID (Xcode › Settings › Accounts) and \(Self.bundlePrefixVariable) to a bundle ID prefix you own, e.g. com.example."
                )
            }
            settings.append("DEVELOPMENT_TEAM=\(developmentTeam)")
            settings.append("CODE_SIGN_STYLE=Automatic")
        }
        return settings
    }
}

/// Builds the XCUITest driver, runs it on one device, and keeps a client to it. When the runner
/// dies (the device locked, the test timed out, the cable came out), the next request starts it
/// again.
public actor DriverManager {
    public enum Status: Sendable, Equatable {
        case stopped
        case building
        case starting
        case running(port: UInt16, host: String)
        case failed(String)
    }

    public let destination: DriverDestination
    public let configuration: DriverConfiguration
    private(set) public var status: Status = .stopped

    private var process: ChildProcess?
    private var client: DriverClient?
    private var starting: Task<DriverClient, any Error>?
    /// The build in progress, which a second `build()` (the runner built in the background after
    /// set-up, and the first UI tree asked for meanwhile) waits for instead of starting another
    /// xcodebuild in the same folder.
    private var building: Task<URL, any Error>?
    private var restarts: [ContinuousClock.Instant] = []
    private var lastOutput: String?
    private var resultBundle: URL?

    /// How long the runner may take to print its ready line. The first launch on a simulator
    /// took about 50 s in testing.
    public var startTimeout: Duration = .seconds(240)

    /// Called each time the runner answers after a start.
    private let onStart: @Sendable () -> Void
    /// Told true when the runner begins to start and false when that ended, however it did. In
    /// between, iOS may ask for the device's passcode before it lets the runner go on.
    private let onStarting: @Sendable (Bool) -> Void

    public init(
        destination: DriverDestination, configuration: DriverConfiguration = .fromEnvironment(),
        onStart: @escaping @Sendable () -> Void = {}, onStarting: @escaping @Sendable (Bool) -> Void = { _ in }
    ) {
        self.onStart = onStart
        self.onStarting = onStarting
        self.destination = destination
        self.configuration = configuration
    }

    // MARK: Building

    /// The `.xctestrun` file of the last build for this kind of destination, if there is one.
    public func builtTestRun() -> URL? {
        let products = configuration.derivedDataURL.appending(path: "Build/Products", directoryHint: .isDirectory)
        return Self.newestTestRun(in: products, sdk: destination.sdkSuffix)
    }

    /// The last build, if it was made from the driver's sources as they are now. The build
    /// folder outlives the app: after an update (a new `DriverWire.version`, or any change to
    /// the runner) the old build would start a runner that does not speak this protocol.
    func currentTestRun() -> URL? {
        guard let testRun = builtTestRun(), let stamp = try? String(contentsOf: stampURL, encoding: .utf8),
            stamp == Self.sourceStamp(projectURL: configuration.projectURL)
        else { return nil }
        return testRun
    }

    /// Written after each build for this kind of destination.
    private var stampURL: URL {
        configuration.derivedDataURL.appending(path: "TetherDriver-\(destination.sdkSuffix).stamp")
    }

    /// The protocol version, and the number, size and newest date of the runner's sources: the
    /// project file, the runner's Swift files and the shared `DriverWire.swift`.
    static func sourceStamp(projectURL: URL) -> String {
        let driverFolder = projectURL.deletingLastPathComponent()
        var files = [projectURL.appending(path: "project.pbxproj")]
        let runner = driverFolder.appending(path: "TetherDriverUITests", directoryHint: .isDirectory)
        files += ((try? FileManager.default.contentsOfDirectory(at: runner, includingPropertiesForKeys: nil)) ?? [])
            .filter { $0.pathExtension == "swift" }
        files.append(driverFolder.deletingLastPathComponent().appending(path: "Sources/TetherPhysical/Driver/DriverWire.swift"))
        var count = 0
        var bytes = 0
        var newest = 0
        for file in files {
            guard let values = try? file.resourceValues(forKeys: [.fileSizeKey, .contentModificationDateKey]) else { continue }
            count += 1
            bytes += values.fileSize ?? 0
            newest = max(newest, Int(values.contentModificationDate?.timeIntervalSince1970 ?? 0))
        }
        return "wire \(DriverWire.version), \(count) files, \(bytes) bytes, \(newest)"
    }

    static func newestTestRun(in directory: URL, sdk: String) -> URL? {
        let files = (try? FileManager.default.contentsOfDirectory(
            at: directory, includingPropertiesForKeys: [.contentModificationDateKey]
        )) ?? []
        return files
            .filter { $0.pathExtension == "xctestrun" && $0.lastPathComponent.contains("_\(sdk)") }
            .max { lhs, rhs in
                let l = (try? lhs.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast
                let r = (try? rhs.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast
                return l < r
            }
    }

    /// The `xcodebuild build-for-testing` arguments.
    func buildArguments() throws -> [String] {
        var arguments = [
            "xcodebuild", "build-for-testing",
            "-project", configuration.projectURL.path,
            "-scheme", "TetherDriver",
            // The device itself rather than any iOS device, so automatic signing can register it
            // with the team and put it in the profile when it is not there yet.
            "-destination", destination.xcodebuildDestination,
            "-derivedDataPath", configuration.derivedDataURL.path,
            "-quiet",
        ]
        if !destination.isSimulator {
            arguments += ["-allowProvisioningUpdates", "-allowProvisioningDeviceRegistration"]
        }
        arguments += try configuration.buildSettings(for: destination)
        return arguments
    }

    /// Builds the driver for this destination and returns the `.xctestrun` file. A call made
    /// while a build runs waits for that build; cancelling any caller stops it.
    @discardableResult
    public func build() async throws -> URL {
        if let building {
            return try await withTaskCancellationHandler { try await building.value } onCancel: { building.cancel() }
        }
        let task = Task { try await self.performBuild() }
        building = task
        defer { building = nil }
        return try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() }
    }

    private func performBuild() async throws -> URL {
        guard FileManager.default.fileExists(atPath: configuration.projectURL.path) else {
            throw DeviceError.operationFailed("The driver project is missing at \(configuration.projectURL.path). Set \(DriverConfiguration.projectVariable) to its path.")
        }
        status = .building
        let stamp = Self.sourceStamp(projectURL: configuration.projectURL)
        try? FileManager.default.removeItem(at: stampURL)
        let output = try await Subprocess.run(Subprocess.xcrun, arguments: try buildArguments(), timeout: .seconds(900))
        guard output.succeeded, let testRun = builtTestRun() else {
            let text = output.standardErrorText + "\n" + output.standardOutputText
            status = .failed("build failed")
            if let advice = Self.buildFailureAdvice(text) {
                throw DeviceError.operationFailed("Building the input driver failed. \(advice)")
            }
            throw DeviceError.operationFailed("Building the input driver failed: \(Self.lastErrorLines(text))")
        }
        try? Data(stamp.utf8).write(to: stampURL)
        status = .stopped
        return testRun
    }

    /// The lines xcodebuild marks as errors, or the last lines when there are none.
    static func lastErrorLines(_ text: String) -> String {
        let lines = text.split(separator: "\n").map(String.init)
        let errors = lines.filter { $0.contains("error:") }
        let chosen = errors.isEmpty ? Array(lines.suffix(5)) : Array(errors.prefix(5))
        return chosen.joined(separator: "\n")
    }

    /// What the person has to do when xcodebuild could not sign the driver, in plain words, or
    /// nil when the output names no signing problem Tether knows.
    public static func buildFailureAdvice(_ output: String) -> String? {
        let text = output.lowercased()
        if text.contains("no account for team") || text.contains("no accounts") || text.contains("add an account")
            || text.contains("not signed in") || text.contains("sign in with your apple")
        {
            return "Xcode has no Apple Account for this team on this Mac. Open Xcode › Settings › Accounts, add the account the team belongs to, and try again."
        }
        if text.contains("requires a development team") || text.contains("no team") && text.contains("signing") {
            return "Signing needs a team. Choose the Apple developer team to sign with, and try again."
        }
        if text.contains("failed to register bundle identifier") || text.contains("cannot be registered")
            || text.contains("is not available") && text.contains("bundle identifier")
        {
            return "Apple would not register the runner's bundle identifier for this team; another team may own it. Choose a different bundle ID prefix, and try again."
        }
        if text.contains("maximum number of") || text.contains("too many") && text.contains("app id") {
            return "The team has reached Apple's limit on new app IDs for now (a Personal Team may create only a few a week). Use a bundle ID prefix the team already has, or try again later."
        }
        if text.contains("device") && (text.contains("not registered") || text.contains("isn't registered") || text.contains("register the device")) {
            return "The device is not registered with this team and Xcode could not register it. Open Xcode with the device connected, let it register the device under Settings › Accounts, and try again."
        }
        if text.contains("no profiles for") || text.contains("no provisioning profile") || text.contains("provisioning profile")
            && (text.contains("doesn't include") || text.contains("does not include") || text.contains("expired"))
        {
            return "Xcode could not make a provisioning profile for the runner. Check the team's account in Xcode › Settings › Accounts (a Personal Team's profiles expire after 7 days), then try again."
        }
        if text.contains("no signing certificate") || text.contains("no certificate") || text.contains("certificate") && text.contains("revoked") {
            return "There is no valid Apple Development certificate for this team on this Mac. Open Xcode › Settings › Accounts, choose the team and Manage Certificates, add an Apple Development certificate, and try again."
        }
        if text.contains("errsecinternalcomponent") || text.contains("user interaction is not allowed") {
            return "macOS did not let codesign use the signing key. Unlock the login keychain, allow codesign to use the key when macOS asks (Always Allow), and try again."
        }
        return nil
    }

    /// What the person has to do on the device when the driver could not start for a reason
    /// Tether recognises in xcodebuild's output, or nil.
    static func startFailureAdvice(_ output: String) -> String? {
        let text = output.lowercased()
        // Seen on a real iPhone: the first UI test on a device makes iOS ask for the passcode
        // to enable UI automation, and nobody answered.
        if text.contains("authentication cancelled") || text.contains("authentication canceled") {
            return "iOS asked for the device passcode to allow UI automation and the request was cancelled. Unlock the device, start again, and enter the passcode when it asks. The switch is also in Settings › Developer › Enable UI Automation."
        }
        // Also seen on a real iPhone: the same request, left unanswered for a minute. This Mac
        // can neither read nor change that switch, so the person has to be told.
        if text.contains("timed out while enabling automation mode") {
            return "iOS did not allow UI automation. On the device, turn on Settings › Developer › Enable UI Automation, keep the device unlocked, and start again. Without that switch, iOS asks for the passcode each time and gives up after a minute."
        }
        if text.contains("explicitly trusted") {
            return "The device does not trust this developer yet. On the device, open Settings › General › VPN & Device Management, choose the developer, tap Trust, and start again."
        }
        if text.contains("developer mode is disabled") || text.contains("developer mode disabled") || text.contains("developer mode is not enabled") {
            return "Developer Mode is off on the device. Turn it on in Settings › Privacy & Security › Developer Mode, restart the device when asked, and start again."
        }
        if text.contains("device is locked") || text.contains("device was locked") || text.contains("is passcode protected") {
            return "The device is locked. Unlock it, keep it awake, and start again."
        }
        return nil
    }

    // MARK: Running

    /// A client to a running driver, starting (and building, when there is no build yet) as
    /// needed.
    public func ensureRunning() async throws -> DriverClient {
        if let client, process?.isRunning == true { return client }
        if let starting { return try await starting.value }
        let task = Task { try await self.launch() }
        starting = task
        defer { starting = nil }
        return try await task.value
    }

    /// The last lines xcodebuild printed for the current or last runner, for diagnosing a stop.
    public func recentOutput(lines: Int = 15) -> String {
        guard let output = lastOutput else { return "" }
        return output.split(separator: "\n").suffix(lines).joined(separator: "\n")
    }

    /// The xcodebuild process hosting the runner, while it runs.
    var hostProcessID: Int32? { process?.isRunning == true ? process?.processIdentifier : nil }

    /// The client if the driver is running now, without starting it.
    public var runningClient: DriverClient? {
        process?.isRunning == true ? client : nil
    }

    /// Runs `body` against the driver, restarting it once when it turns out to be gone.
    public func withClient<T: Sendable>(_ body: @Sendable (DriverClient) async throws -> T) async throws -> T {
        let client = try await ensureRunning()
        do {
            return try await body(client)
        } catch is DriverUnreachable {
            await stopProcess()
            let fresh = try await ensureRunning()
            do {
                return try await body(fresh)
            } catch let error as DriverUnreachable {
                throw DeviceError.operationFailed("The input driver stopped answering: \(error.description)")
            }
        }
    }

    private func launch() async throws -> DriverClient {
        try throttleRestarts()
        await stopProcess()
        do {
            let testRun: URL
            if let current = currentTestRun() {
                testRun = current
            } else {
                testRun = try await build()
            }
            return try await launch(testRun: testRun)
        } catch is VersionMismatch {
            // A build the stamp did not catch (made by hand, or by an older Tether that wrote no
            // stamp, from the same sources): build again once, which also installs the new
            // runner on the device when it starts.
            let testRun = try await build()
            do {
                return try await launch(testRun: testRun)
            } catch let mismatch as VersionMismatch {
                status = .failed("wrong version")
                throw DeviceError.operationFailed(
                    "The input driver on the device speaks version \(mismatch.found) of Tether's protocol, and this Tether needs version \(DriverWire.version), even after building it again. Check that \(configuration.projectURL.path) belongs to this version of Tether."
                )
            }
        }
    }

    /// The runner printed a protocol version other than `DriverWire.version`.
    private struct VersionMismatch: Error {
        var found: Int
    }

    private func launch(testRun: URL) async throws -> DriverClient {
        status = .starting
        onStarting(true)
        defer { onStarting(false) }

        let token = Self.makeToken()
        let resultBundle = FileManager.default.temporaryDirectory.appending(path: "tether-physical/driver-\(UUID().uuidString).xcresult")
        try? FileManager.default.createDirectory(at: resultBundle.deletingLastPathComponent(), withIntermediateDirectories: true)
        self.resultBundle = resultBundle
        let ready = ReadyLine()
        let arguments = [
            "xcodebuild", "test-without-building",
            "-xctestrun", testRun.path,
            "-destination", destination.xcodebuildDestination,
            "-only-testing:\(DriverWire.testIdentifier)",
            // Keep logs and results out of the user's Xcode DerivedData; deleted on stop.
            "-derivedDataPath", configuration.derivedDataURL.path,
            "-resultBundlePath", resultBundle.path,
            // A runner that fails to start would otherwise make xcodebuild collect a sysdiagnose
            // from the device, which takes up to ten minutes and can ask for this Mac's password.
            "-collect-test-diagnostics", "never",
        ]
        // xcodebuild hands `TEST_RUNNER_*` variables to the runner without the prefix.
        let environment = ["TEST_RUNNER_\(DriverWire.tokenVariable)": token]
        let failure = StartFailureLine()
        let child = ChildProcess(Subprocess.xcrun, arguments: arguments, environment: environment, outputLimit: 1024 * 1024) { line in
            ready.consider(line)
            failure.consider(line)
        }
        try child.start()
        process = child

        let deadline = ContinuousClock.now + startTimeout
        while ContinuousClock.now < deadline {
            if let line = ready.value {
                guard line.version == DriverWire.version else {
                    await stopProcess()
                    throw VersionMismatch(found: line.version)
                }
                for host in DriverAddresses.candidates(from: line.addresses) {
                    let candidate = DriverClient(host: host, port: line.port, token: token)
                    if let info = try? await candidate.info(timeout: .seconds(5)), info.version == DriverWire.version {
                        client = candidate
                        status = .running(port: line.port, host: host)
                        onStart()
                        return candidate
                    }
                }
                await stopProcess()
                status = .failed("unreachable")
                throw DeviceError.operationFailed(
                    "The input driver started on the device but this Mac cannot reach it at \(line.addresses.joined(separator: ", ")) port \(line.port). Keep the device on the same network as the Mac (or on USB), and allow Local Network access if the device asks."
                )
            }
            // A failure Tether recognises is reported as soon as xcodebuild prints it; xcodebuild
            // itself can take minutes more to give up.
            if let advice = failure.advice {
                await stopProcess()
                status = .failed("could not start")
                throw DeviceError.operationFailed("The input driver could not start. \(advice)")
            }
            if !child.isRunning {
                let output = String(decoding: child.standardOutput + child.standardError, as: UTF8.self)
                process = nil
                status = .failed("exited")
                if let advice = Self.startFailureAdvice(output) {
                    throw DeviceError.operationFailed("The input driver could not start. \(advice)")
                }
                throw DeviceError.operationFailed("The input driver exited before it was ready: \(Self.lastErrorLines(output))")
            }
            try await Task.sleep(for: .milliseconds(200))
        }
        await stopProcess()
        status = .failed("timed out")
        throw DeviceError.timedOut("the input driver to start")
    }

    /// At most three starts a minute, so a device that kills the runner at once does not loop.
    private func throttleRestarts() throws {
        let now = ContinuousClock.now
        restarts = restarts.filter { now - $0 < .seconds(60) }
        guard restarts.count < 3 else {
            throw DeviceError.operationFailed("The input driver keeps stopping. Unlock the device, keep it awake, and try again in a minute.")
        }
        restarts.append(now)
    }

    /// Asks the driver to finish its test, then makes sure xcodebuild is gone.
    public func stop() async {
        if let client, process?.isRunning == true {
            _ = try? await client.send(.shutdown, body: Data("{}".utf8), timeout: .seconds(3))
            if let process { _ = await process.waitForExit(timeout: .seconds(10)) }
        }
        await stopProcess()
        restarts.removeAll()
    }

    private func stopProcess() async {
        client = nil
        if let process {
            await process.stop(grace: .seconds(5))
            lastOutput = String(decoding: process.standardOutput + process.standardError, as: UTF8.self)
        }
        if let resultBundle {
            try? FileManager.default.removeItem(at: resultBundle)
            self.resultBundle = nil
        }
        process = nil
        if case .running = status { status = .stopped }
    }

    static func makeToken() -> String {
        var generator = SystemRandomNumberGenerator()
        return (0..<4).map { _ in String(generator.next() as UInt64, radix: 16) }.joined()
    }
}

/// Watches xcodebuild's output for a start failure Tether has advice for, and keeps the first.
final class StartFailureLine: Sendable {
    private let state = Mutex<String?>(nil)

    var advice: String? { state.withLock { $0 } }

    func consider(_ line: String) {
        guard let advice = DriverManager.startFailureAdvice(line) else { return }
        state.withLock { if $0 == nil { $0 = advice } }
    }
}

/// Watches xcodebuild's output for the driver's ready line.
final class ReadyLine: Sendable {
    private let state = Mutex<DriverWire.Ready?>(nil)

    var value: DriverWire.Ready? { state.withLock { $0 } }

    func consider(_ line: String) {
        guard let ready = Self.parse(line) else { return }
        state.withLock { $0 = ready }
    }

    /// The runner's line may be prefixed by xcodebuild's own log decoration.
    static func parse(_ line: String) -> DriverWire.Ready? {
        guard let range = line.range(of: DriverWire.readyMarker) else { return nil }
        let json = line[range.upperBound...].trimmingCharacters(in: .whitespacesAndNewlines)
        return try? JSONDecoder().decode(DriverWire.Ready.self, from: Data(json.utf8))
    }
}
