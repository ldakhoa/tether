import CryptoKit
import Foundation
import TetherCore

/// Why the Android backend cannot run, and what to do about it.
struct SetupFailure: Error, Sendable, Equatable {
    var reason: String
    var recovery: String?
}

/// The Android SDK on this Mac and the files the emulator keeps: AVDs, system images, and the
/// announcements running emulators write.
public struct AndroidSDK: Sendable, Hashable {
    /// The SDK folder (the one with `emulator/` and `system-images/`).
    public let root: URL
    /// Where AVDs live: `<name>.ini` files next to `<name>.avd` folders.
    public let avdHome: URL

    public var emulatorURL: URL { root.appending(path: "emulator/emulator") }
    public var systemImagesURL: URL { root.appending(path: "system-images", directoryHint: .isDirectory) }

    public init(root: URL, avdHome: URL) {
        self.root = root
        self.avdHome = avdHome
    }

    /// The variable that names the one adb to use (`tether serve --adb`). Empty names none.
    public static let adbVariable = "TETHER_SERVE_ADB"

    /// Why the adb the Mac's owner named cannot be used; nil when none is named or it runs here. It
    /// does not repeat the path, which may travel further than this Mac.
    public static func namedAdbProblem(
        environment: [String: String] = ProcessInfo.processInfo.environment, fileManager: FileManager = .default
    ) -> (reason: String, recovery: String)? {
        guard environment[adbVariable]?.isEmpty == false,
              locateAdb(environment: environment, fileManager: fileManager) == nil else { return nil }
        return ("The adb named in this Mac's settings cannot run: it is missing, is no program, or is made for another processor.",
                "Correct the adb setting, or set it to auto.")
    }

    /// Finds an `adb` binary that can execute on this Mac: the one the Mac's owner names, and then no
    /// other; else the SDK's `platform-tools/adb`, then Homebrew's and `PATH`. Skips binaries for
    /// another architecture (e.g. an old x86_64 adb on an Apple silicon Mac without Rosetta).
    public static func locateAdb(
        environment: [String: String] = ProcessInfo.processInfo.environment,
        home: URL = URL.homeDirectory,
        fileManager: FileManager = .default
    ) -> URL? {
        if let named = environment[adbVariable], !named.isEmpty {
            let url = URL(filePath: named)
            var isFolder: ObjCBool = false
            guard named.hasPrefix("/"), fileManager.fileExists(atPath: named, isDirectory: &isFolder), !isFolder.boolValue,
                  fileManager.isExecutableFile(atPath: named), binaryMatchesHostArchitecture(at: url) else { return nil }
            return url
        }
        var candidates: [URL] = []
        for key in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
            if let value = environment[key], !value.isEmpty {
                candidates.append(URL(filePath: value, directoryHint: .isDirectory).appending(path: "platform-tools/adb"))
            }
        }
        candidates.append(home.appending(path: "Library/Android/sdk/platform-tools/adb"))
        candidates.append(URL(filePath: "/opt/homebrew/bin/adb"))
        candidates.append(URL(filePath: "/usr/local/bin/adb"))
        if let path = environment["PATH"] {
            for folder in path.split(separator: ":") where !folder.isEmpty {
                candidates.append(URL(filePath: String(folder), directoryHint: .isDirectory).appending(path: "adb"))
            }
        }
        var seen: Set<String> = []
        for url in candidates {
            let path = url.path(percentEncoded: false)
            guard seen.insert(path).inserted, fileManager.isExecutableFile(atPath: path) else { continue }
            if Self.binaryMatchesHostArchitecture(at: url) {
                return url
            }
        }
        return nil
    }

    /// Checks a Mach-O header quickly (without spawning a process) so an x86_64-only binary from an
    /// old Android SDK is not mistaken for a runnable adb on an arm64 Mac without Rosetta.
    static func binaryMatchesHostArchitecture(at url: URL) -> Bool {
        guard let handle = try? FileHandle(forReadingFrom: url), let header = try? handle.read(upToCount: 4096) else { return true }
        #if arch(arm64)
            return supportsArchitecture(header, cpuType: 0x0100_000C)
        #else
            return supportsArchitecture(header, cpuType: 0x0100_0007)
        #endif
    }

    static func supportsArchitecture(_ header: Data, cpuType: UInt32) -> Bool {
        guard header.count >= 4 else { return true }
        let magic = header.readBE(UInt32.self, at: 0)
        if magic == 0xCFFA_EDFE {
            return header.count >= 8 && header.readLE(UInt32.self, at: 4) == cpuType
        }
        guard magic == 0xCAFE_BABE || magic == 0xCAFE_BABF else { return true }
        guard header.count >= 8 else { return false }
        let count = Int(header.readBE(UInt32.self, at: 4))
        let stride = magic == 0xCAFE_BABE ? 20 : 32
        guard count <= (header.count - 8) / stride else { return false }
        return (0..<count).contains { header.readBE(UInt32.self, at: 8 + $0 * stride) == cpuType }
    }

    /// Finds the SDK: `ANDROID_HOME`, then `ANDROID_SDK_ROOT`, then `~/Library/Android/sdk`.
    static func locate(
        environment: [String: String] = ProcessInfo.processInfo.environment,
        home: URL = URL.homeDirectory,
        fileManager: FileManager = .default
    ) -> Result<AndroidSDK, SetupFailure> {
        var candidates: [URL] = []
        for key in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
            if let value = environment[key], !value.isEmpty { candidates.append(URL(filePath: value, directoryHint: .isDirectory)) }
        }
        candidates.append(home.appending(path: "Library/Android/sdk", directoryHint: .isDirectory))
        let avdHome = Self.avdHome(environment: environment, home: home)
        guard let root = candidates.first(where: { fileManager.isExecutableFile(atPath: $0.appending(path: "emulator/emulator").path) }) else {
            let anySDK = candidates.first { fileManager.fileExists(atPath: $0.path) }
            return .failure(
                SetupFailure(
                    reason: anySDK == nil
                        ? "The Android SDK is not installed, so Android emulators are not available."
                        : "The Android SDK at \(anySDK!.path(percentEncoded: false)) has no emulator.",
                    recovery: anySDK == nil
                        ? "Install Android Studio and open it once, or set ANDROID_HOME to an SDK folder."
                        : "Install the Android Emulator from Android Studio's SDK Manager."
                ))
        }
        return .success(AndroidSDK(root: root, avdHome: avdHome))
    }

    /// What to tell a person who set `ANDROID_HOME` or `ANDROID_SDK_ROOT` to a folder with no
    /// emulator in it while another SDK is found instead (`~/Library/Android/sdk`): Tether goes on
    /// with that one without a word otherwise. Nil when neither variable is set, the folder works,
    /// or there is no SDK at all (`locate` says why then).
    public static func ignoredSetting(
        environment: [String: String] = ProcessInfo.processInfo.environment,
        home: URL = URL.homeDirectory,
        fileManager: FileManager = .default
    ) -> String? {
        guard case .success(let used) = locate(environment: environment, home: home, fileManager: fileManager) else { return nil }
        for key in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
            guard let value = environment[key], !value.isEmpty else { continue }
            let folder = URL(filePath: value, directoryHint: .isDirectory)
            guard folder.standardizedFileURL != used.root.standardizedFileURL else { return nil }
            guard !fileManager.isExecutableFile(atPath: folder.appending(path: "emulator/emulator").path) else { continue }
            return "\(key) names \(value), which has no emulator, so Tether uses the Android SDK at \(used.root.path) instead."
        }
        return nil
    }

    /// `ANDROID_AVD_HOME`, then `ANDROID_EMULATOR_HOME/avd`, then `ANDROID_USER_HOME/avd`, then
    /// `~/.android/avd`, as the emulator looks for them.
    static func avdHome(environment: [String: String], home: URL) -> URL {
        if let value = environment["ANDROID_AVD_HOME"], !value.isEmpty { return URL(filePath: value, directoryHint: .isDirectory) }
        for key in ["ANDROID_EMULATOR_HOME", "ANDROID_USER_HOME"] {
            if let value = environment[key], !value.isEmpty {
                return URL(filePath: value, directoryHint: .isDirectory).appending(path: "avd", directoryHint: .isDirectory)
            }
        }
        return home.appending(path: ".android/avd", directoryHint: .isDirectory)
    }

    // MARK: AVDs

    /// Never publish a partial inventory on a read failure. A successful empty listing
    /// tells the app that a device and any draft pinned to it have gone away.
    func avds(
        fileManager: FileManager = .default, missingHomeIsEmpty: Bool = true,
        invalidPointer: (String) -> Void = { _ in }
    ) throws -> [AVD] {
        let entries: [URL]
        do {
            entries = try fileManager.contentsOfDirectory(at: avdHome, includingPropertiesForKeys: nil)
        } catch CocoaError.fileReadNoSuchFile where missingHomeIsEmpty {
            // A newly installed SDK may not have an AVD directory yet.
            return []
        }
        return try entries.filter { $0.pathExtension == "ini" }
            .compactMap { pointer in
                let avd = try AVD.load(iniURL: pointer, avdHome: avdHome, sdkRoot: root, fileManager: fileManager)
                if avd == nil { invalidPointer(pointer.lastPathComponent) }
                return avd
            }
            .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }

    func avd(named name: String) -> AVD? {
        try? AVD.load(iniURL: avdHome.appending(path: "\(name).ini"), avdHome: avdHome, sdkRoot: root)
    }

    // MARK: System images

    /// Every installed system image (`system-images/android-<api>/<tag>/<abi>`).
    func systemImages(fileManager: FileManager = .default) -> [SystemImage] {
        var images: [SystemImage] = []
        let levels = (try? fileManager.contentsOfDirectory(at: systemImagesURL, includingPropertiesForKeys: nil)) ?? []
        for level in levels {
            for tag in (try? fileManager.contentsOfDirectory(at: level, includingPropertiesForKeys: nil)) ?? [] {
                for abi in (try? fileManager.contentsOfDirectory(at: tag, includingPropertiesForKeys: nil)) ?? [] {
                    let properties = (try? String(contentsOf: abi.appending(path: "source.properties"), encoding: .utf8))
                        .map(AndroidParsing.properties) ?? [:]
                    guard fileManager.fileExists(atPath: abi.appending(path: "system.img").path) else { continue }
                    let relative = "system-images/\(level.lastPathComponent)/\(tag.lastPathComponent)/\(abi.lastPathComponent)/"
                    images.append(
                        SystemImage(
                            path: relative,
                            apiLevel: properties["AndroidVersion.ApiLevel"].flatMap(Int.init)
                                ?? Int(level.lastPathComponent.replacingOccurrences(of: "android-", with: "")) ?? 0,
                            tag: properties["SystemImage.TagId"] ?? tag.lastPathComponent,
                            tagDisplay: properties["SystemImage.TagDisplay"] ?? tag.lastPathComponent,
                            abi: properties["SystemImage.Abi"] ?? abi.lastPathComponent))
                }
            }
        }
        return images.sorted { ($0.apiLevel, $0.path) > ($1.apiLevel, $1.path) }
    }

    // MARK: Running emulators

    /// Folders where running emulators announce themselves with a `pid_<pid>.ini` file.
    static func discoveryDirectories(environment: [String: String] = ProcessInfo.processInfo.environment) -> [URL] {
        var directories = [URL.homeDirectory.appending(path: "Library/Caches/TemporaryItems/avd/running", directoryHint: .isDirectory)]
        let temporary = environment["TMPDIR"].flatMap { $0.isEmpty ? nil : $0 } ?? NSTemporaryDirectory()
        directories.append(URL(filePath: temporary, directoryHint: .isDirectory).appending(path: "avd/running", directoryHint: .isDirectory))
        return directories
    }

    /// Live announcements take precedence over the console, which has no gRPC metadata.
    public static func runningEmulators(fileManager: FileManager = .default) -> [RunningEmulator] {
        runningEmulators(fileManager: fileManager, requireAnnouncements: false)
    }

    static func runningEmulators(fileManager: FileManager = .default, requireAnnouncements: Bool) -> [RunningEmulator] {
        let found = discoverEmulators(fileManager: fileManager)
        if requireAnnouncements && !found.listeners.isEmpty { return [] }
        return runningEmulators(
            announced: found.announced, listeners: found.listeners, avdName: EmulatorConsole.avdName(port:))
    }

    /// Local discovery only. Resolving a console-only listener would contact an
    /// unverified guest. Keep those listeners separate from the announcements.
    struct Discovery {
        let announced: [RunningEmulator]
        let listeners: [EmulatorListener]

        /// Starting or erasing needs a complete inventory. Stopping a
        /// positively identified running guest only needs its own process.
        enum Purpose: Equatable { case shutdown, completeInventory }

        func verified(for id: DeviceID, generation: String, purpose: Purpose) throws -> [RunningEmulator] {
            let matches = announced.filter { $0.avdName == id.rawValue }
            guard !generation.isEmpty, matches.count <= 1,
                  matches.allSatisfy({ $0.avdGeneration == generation }) else {
                throw DeviceError.deviceNotFound(id.rawValue)
            }
            if !listeners.isEmpty {
                guard purpose == .shutdown, let target = matches.first,
                      !listeners.contains(where: {
                          $0.processID == target.processID || $0.consolePort == target.consolePort
                      }) else {
                    throw DeviceError.deviceNotFound(id.rawValue)
                }
            }
            if let target = matches.first,
               announced.contains(where: { $0.processID != target.processID && $0.consolePort == target.consolePort }) {
                throw DeviceError.deviceNotFound(id.rawValue)
            }
            return purpose == .shutdown ? matches : announced
        }
    }

    static func discoverEmulators(fileManager: FileManager = .default) -> Discovery {
        var result: [Int32: RunningEmulator] = [:]
        for directory in discoveryDirectories() {
            let files = (try? fileManager.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil)) ?? []
            for file in files where file.lastPathComponent.hasPrefix("pid_") && file.pathExtension == "ini" {
                guard let text = try? String(contentsOf: file, encoding: .utf8),
                    let emulator = RunningEmulator(fileName: file.lastPathComponent, contents: text),
                    kill(emulator.processID, 0) == 0
                else { continue }
                result[emulator.processID] = emulator
            }
        }
        let listeners = EmulatorListener.unadvertised(excluding: Set(result.keys))
        return Discovery(announced: Array(result.values), listeners: listeners)
    }

    static func runningEmulators(
        announced: [RunningEmulator], listeners: [EmulatorListener], avdName: (Int) -> String?
    ) -> [RunningEmulator] {
        var result = announced
        for listener in listeners {
            guard !result.contains(where: { $0.processID == listener.processID || $0.consolePort == listener.consolePort }),
                let name = avdName(listener.consolePort)?.trimmingCharacters(in: .whitespacesAndNewlines),
                !name.isEmpty, !name.contains(where: \.isNewline)
            else { continue }
            result.append(RunningEmulator(listener: listener, avdName: name))
        }
        return result.sorted { $0.consolePort < $1.consolePort }
    }
}

/// An Android Virtual Device: `<name>.ini` pointing at a `<name>.avd` folder with `config.ini`.
public struct AVD: Sendable, Hashable {
    public var name: String
    public var iniURL: URL
    public var folderURL: URL
    public var config: [String: String]
    /// Absolute folder of the system image the AVD runs, when it is installed.
    public var systemImageURL: URL?

    /// Stable across boot, shutdown and configuration edits. Recreating even the same
    /// folder changes its identity. Keep filesystem identifiers out of saved reviews.
    static func generation(of folder: URL) -> String? {
        guard let metadata = try? FileManager.default.attributesOfItem(atPath: folder.resolvingSymlinksInPath().path),
              metadata[.type] as? FileAttributeType == .typeDirectory,
              let volume = metadata[.systemNumber] as? NSNumber,
              let file = metadata[.systemFileNumber] as? NSNumber,
              let created = metadata[.creationDate] as? Date else { return nil }
        let key = "\(volume):\(file):\(created.timeIntervalSinceReferenceDate.bitPattern)"
        return Data(SHA256.hash(data: Data(key.utf8))).base64EncodedString()
    }

    /// As `generation(of:)`, without the number of the volume, which can change when the Mac
    /// restarts.
    static func identity(of folder: URL) -> String? {
        guard let folder = DeviceFootprint(folder: folder.resolvingSymlinksInPath()) else { return nil }
        return Data(SHA256.hash(data: Data("\(folder.inode):\(folder.created)".utf8))).base64EncodedString()
    }

    /// A pointer we cannot read may still describe an installed device. A readable
    /// but malformed or orphaned pointer must not hide the other emulators.
    static func load(iniURL: URL, avdHome: URL, sdkRoot: URL, fileManager: FileManager = .default) throws -> AVD? {
        let data = try Data(contentsOf: iniURL)
        guard let text = String(data: data, encoding: .utf8) else { return nil }
        let pointer = AndroidParsing.properties(text)
        let name = iniURL.deletingPathExtension().lastPathComponent
        func directory(_ url: URL) throws -> URL? {
            do {
                let values = try fileManager.attributesOfItem(atPath: url.resolvingSymlinksInPath().path)
                return values[.type] as? FileAttributeType == .typeDirectory ? url : nil
            } catch CocoaError.fileReadNoSuchFile {
                return nil
            }
        }
        var folder: URL?
        if let path = pointer["path"], !path.isEmpty {
            folder = try directory(URL(filePath: path, directoryHint: .isDirectory))
        }
        if folder == nil, let relative = pointer["path.rel"], !relative.isEmpty {
            folder = try directory(avdHome.deletingLastPathComponent().appending(path: relative, directoryHint: .isDirectory))
        }
        guard let folder else { return nil }
        let config = (try? String(contentsOf: folder.appending(path: "config.ini"), encoding: .utf8)).map(AndroidParsing.properties) ?? [:]
        var image: URL?
        for key in ["image.sysdir.1", "image.sysdir.2"] {
            if let relative = config[key], !relative.isEmpty {
                let candidate = sdkRoot.appending(path: relative, directoryHint: .isDirectory)
                if fileManager.fileExists(atPath: candidate.appending(path: "system.img").path) {
                    image = candidate
                    break
                }
            }
        }
        return AVD(name: name, iniURL: iniURL, folderURL: folder, config: config, systemImageURL: image)
    }

    public var displayName: String {
        config["avd.ini.displayname"].flatMap { $0.isEmpty ? nil : $0 } ?? name.replacingOccurrences(of: "_", with: " ")
    }

    public var apiLevel: Int? {
        if let target = config["target"] ?? config["image.sysdir.1"],
            let match = target.firstMatch(of: /android-(\d+)/)
        {
            return Int(match.1)
        }
        return nil
    }

    public var abi: String? { config["abi.type"] }

    /// "Pixel 5" from `hw.device.name = pixel_5`.
    public var modelName: String {
        guard let device = config["hw.device.name"], !device.isEmpty else { return "Android Emulator" }
        return device.split(separator: "_").map { $0.prefix(1).uppercased() + $0.dropFirst() }.joined(separator: " ")
    }

    /// Foldable geometry read from `config.ini`, or nil for non-foldable AVDs.
    public var foldableSpec: AndroidFoldableSpec? {
        AndroidFoldableSpec.fromAVDConfig(config)
    }

    /// Phone, tablet, book foldable or flip foldable, from `config.ini`.
    public var formFactor: DeviceFormFactor {
        if let foldable = foldableSpec { return foldable.formFactor }
        let width = config["hw.lcd.width"].flatMap(Double.init)
        let height = config["hw.lcd.height"].flatMap(Double.init)
        let density = config["hw.lcd.density"].flatMap(Int.init)
        let size = (width != nil && height != nil) ? CGSize(width: width!, height: height!) : nil
        return AndroidFoldableSpec.inferFormFactor(
            modelName: modelName,
            deviceCodeName: config["hw.device.name"],
            characteristics: nil,
            screenPixels: size,
            density: density,
            supportedDeviceStates: [:],
            hasHingeSensor: false
        )
    }
}

/// An installed system image an AVD can run.
public struct SystemImage: Sendable, Hashable {
    /// Relative to the SDK, with a trailing slash, as `image.sysdir.1` takes it.
    public var path: String
    public var apiLevel: Int
    public var tag: String
    public var tagDisplay: String
    public var abi: String

    /// True when the image's CPU matches this Mac's, which hardware acceleration needs.
    public var runsNatively: Bool {
        abi == DeviceCatalog.androidSystemImageABI || (DeviceCatalog.androidSystemImageABI == "x86_64" && abi == "x86")
    }
}

/// An emulator process found through an announcement or its console.
public struct RunningEmulator: Sendable, Hashable {
    public var processID: Int32
    public var avdName: String
    /// Only an announcement with an explicit directory can tie a running guest to the installed AVD.
    var avdGeneration: String?
    public var consolePort: Int
    public var adbPort: Int
    public var grpcPort: Int?
    /// A bearer token the gRPC service wants, when it was started with `-grpc-use-token`.
    public var grpcToken: String?
    /// False only when its command line says it was started with `-no-window`, as Tether starts them.
    public var hasWindow: Bool

    public var serial: String { "emulator-\(consolePort)" }

    init(listener: EmulatorListener, avdName: String) {
        processID = listener.processID
        self.avdName = avdName
        consolePort = listener.consolePort
        adbPort = consolePort + 1
        hasWindow = true
    }

    init?(fileName: String, contents: String) {
        let values = AndroidParsing.properties(contents)
        guard let pid = Int32(fileName.dropFirst(4).dropLast(4)) ?? values["pid"].flatMap({ Int32($0) }),
            pid > 0, let console = values["port.serial"].flatMap(Int.init), (1..<65535).contains(console)
        else { return nil }
        processID = pid
        consolePort = console
        adbPort = values["port.adb"].flatMap(Int.init) ?? console + 1
        // Emulator 30+ writes `avd.id` as the filename-safe AVD ID (matching `<id>.ini`) and
        // `avd.name` as the human-readable display name (which may contain spaces). Always prefer
        // `avd.id`, then the `.avd` folder name from `avd.dir`, before falling back to `avd.name`.
        avdGeneration = values["avd.dir"].flatMap { path in
            guard path.hasPrefix("/") else { return nil }
            return AVD.generation(of: URL(filePath: path, directoryHint: .isDirectory))
        }
        let dirID: String? = values["avd.dir"].flatMap { raw in
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { return nil }
            let url = URL(filePath: trimmed)
            guard url.pathExtension == "avd" else { return nil }
            let base = url.deletingPathExtension().lastPathComponent
            return base.isEmpty ? nil : base
        }
        avdName =
            values["avd.id"].flatMap { $0.isEmpty ? nil : $0 }
            ?? dirID
            ?? values["avd.name"].flatMap { $0.isEmpty ? nil : $0 }
            ?? "emulator-\(console)"
        grpcPort = values["grpc.port"].flatMap(Int.init)
        grpcToken = values["grpc.token"].flatMap { $0.isEmpty ? nil : $0 }
        hasWindow = values["cmdline"]?.contains("-no-window") != true
    }
}
