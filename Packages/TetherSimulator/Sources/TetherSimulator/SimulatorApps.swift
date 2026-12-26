import CoreGraphics
import Foundation
import ImageIO
import TetherCore
import UniformTypeIdentifiers

// Installing, removing and inspecting apps on a simulator: what an `.app` or `.ipa` is before it
// goes on the device, the app's icon from its bundle on the Mac, and its data container as an
// `.xcappdata` package.

/// What an app bundle says about itself, read before it is installed.
struct AppBundleInfo: Sendable, Equatable {
    var bundleID: String
    var name: String
    /// CFBundleSupportedPlatforms, e.g. ["iPhoneSimulator"]. Empty when the bundle does not say.
    var supportedPlatforms: [String]

    init(bundleID: String, name: String, supportedPlatforms: [String]) {
        self.bundleID = bundleID
        self.name = name
        self.supportedPlatforms = supportedPlatforms
    }

    init?(infoPlist: [String: Any]) {
        guard let bundleID = infoPlist["CFBundleIdentifier"] as? String, !bundleID.isEmpty else { return nil }
        self.bundleID = bundleID
        self.name = (infoPlist["CFBundleDisplayName"] as? String) ?? (infoPlist["CFBundleName"] as? String) ?? bundleID
        self.supportedPlatforms = (infoPlist["CFBundleSupportedPlatforms"] as? [String]) ?? []
    }

    /// Simulator platform names, as CFBundleSupportedPlatforms spells them.
    static let simulatorPlatforms: Set<String> = ["iPhoneSimulator", "AppleTVSimulator", "WatchSimulator", "XRSimulator"]

    /// Why the bundle cannot run on a simulator, or nil when it can (or does not say).
    var simulatorMismatch: String? {
        guard !supportedPlatforms.isEmpty, Set(supportedPlatforms).isDisjoint(with: Self.simulatorPlatforms) else { return nil }
        return "\(name) is built for \(supportedPlatforms.joined(separator: ", ")), not for the simulator. Build it with a simulator destination (sdk iphonesimulator)."
    }

    /// Reads the Info.plist of an `.app` folder or the app inside an `.ipa`.
    static func read(at url: URL) async throws -> AppBundleInfo {
        let data: Data
        switch url.pathExtension.lowercased() {
        case "app":
            let plist = url.appending(path: "Info.plist")
            guard let contents = FileManager.default.contents(atPath: plist.path) else {
                throw DeviceError.operationFailed("\(url.lastPathComponent) has no Info.plist, so it is not an app bundle.")
            }
            data = contents
        case "ipa":
            data = try await infoPlistInArchive(url)
        default:
            throw DeviceError.unsupported("installing \(url.pathExtension.isEmpty ? "this file" : ".\(url.pathExtension) files") on a simulator")
        }
        guard let plist = try? PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any],
            let info = AppBundleInfo(infoPlist: plist)
        else {
            throw DeviceError.operationFailed("The Info.plist in \(url.lastPathComponent) has no bundle identifier.")
        }
        return info
    }

    /// `Payload/<name>.app/Info.plist` from an `.ipa` (a zip archive).
    private static func infoPlistInArchive(_ url: URL) async throws -> Data {
        let unzip = URL(filePath: "/usr/bin/unzip")
        let listing = try await Subprocess.run(unzip, arguments: ["-Z1", url.path], timeout: .seconds(60))
        guard listing.succeeded else {
            throw DeviceError.operationFailed("\(url.lastPathComponent) is not a readable .ipa: \(listing.failureMessage)")
        }
        guard let entry = infoPlistEntry(inListing: listing.standardOutput) else {
            throw DeviceError.operationFailed("\(url.lastPathComponent) has no Payload/<name>.app/Info.plist, so it is not an .ipa.")
        }
        let extract = try await Subprocess.run(unzip, arguments: ["-p", url.path, entry], timeout: .seconds(60))
        guard extract.succeeded else {
            throw DeviceError.operationFailed("Could not read \(entry) from \(url.lastPathComponent): \(extract.failureMessage)")
        }
        // The bytes as they are: Xcode writes a binary plist, which text decoding would spoil.
        return extract.standardOutputData
    }

    /// The app's own Info.plist among an archive's entries (not one of a nested extension).
    static func infoPlistEntry(inListing listing: String) -> String? {
        listing.split(whereSeparator: \.isNewline).map(String.init).first { entry in
            let parts = entry.split(separator: "/", omittingEmptySubsequences: false)
            return parts.count == 3 && parts[0] == "Payload" && parts[1].hasSuffix(".app") && parts[2] == "Info.plist"
        }
    }
}

// MARK: - Icons

enum AppIcon {
    /// The largest icon image an app bundle ships as a loose PNG, re-encoded as a standard PNG.
    ///
    /// iOS apps name their icon files in Info.plist (`CFBundleIcons` → `CFBundlePrimaryIcon` →
    /// `CFBundleIconFiles`, plus the `~ipad` variant). Xcode's asset catalogue compiler writes the
    /// home-screen sizes next to Assets.car as `AppIcon60x60@2x.png` and the like, and system apps
    /// ship the same, so the loose files cover apps built with Xcode and the system apps. Nil when
    /// the bundle has none.
    static func png(forBundleAt bundle: URL) -> Data? {
        // The device set may be on another disk, behind a link. A link inside the bundle is not
        // followed: an app can put one there, to a file of the Mac.
        let bundle = bundle.resolvingSymlinksInPath()
        guard let data = SimulatorStateFile.contents(of: bundle.appending(path: "Info.plist")),
            let plist = try? PropertyListSerialization.propertyList(from: data, format: nil) as? [String: Any]
        else { return nil }
        let names = iconNames(inInfoPlist: plist)
        guard !names.isEmpty, let files = try? FileManager.default.contentsOfDirectory(atPath: bundle.path) else { return nil }
        var best: (image: CGImage, width: Int)?
        for file in candidateFiles(files, names: names) {
            guard let data = SimulatorStateFile.contents(of: bundle.appending(path: file)),
                let source = CGImageSourceCreateWithData(data as CFData, nil),
                let image = CGImageSourceCreateImageAtIndex(source, 0, nil)
            else { continue }
            if image.width > (best?.width ?? 0) { best = (image, image.width) }
        }
        guard let image = best?.image else { return nil }
        let output = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(output, UTType.png.identifier as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImage(destination, image, nil)
        return CGImageDestinationFinalize(destination) ? output as Data : nil
    }

    /// Icon base names from Info.plist, most specific first.
    static func iconNames(inInfoPlist plist: [String: Any]) -> [String] {
        var names: [String] = []
        for key in ["CFBundleIcons", "CFBundleIcons~ipad"] {
            guard let icons = plist[key] as? [String: Any], let primary = icons["CFBundlePrimaryIcon"] as? [String: Any] else { continue }
            names += (primary["CFBundleIconFiles"] as? [String]) ?? []
            if let name = primary["CFBundleIconName"] as? String { names.append(name) }
        }
        names += (plist["CFBundleIconFiles"] as? [String]) ?? []
        if let file = plist["CFBundleIconFile"] as? String { names.append(file) }
        var seen = Set<String>()
        return names.map { ($0 as NSString).deletingPathExtension }.filter { !$0.isEmpty && seen.insert($0).inserted }
    }

    /// PNG files in the bundle whose name starts with one of the icon names
    /// ("AppIcon60x60" matches "AppIcon60x60@2x.png" and "AppIcon60x60@2x~ipad.png").
    static func candidateFiles(_ files: [String], names: [String]) -> [String] {
        files.filter { file in
            file.lowercased().hasSuffix(".png") && names.contains { file.hasPrefix($0) }
        }.sorted()
    }
}

// MARK: - App data packages

/// An app's data container as Xcode's `.xcappdata` package: `AppData/` holds the container's
/// Documents, Library, tmp and SystemData, and `AppDataInfo.plist` says where it came from.
enum AppDataPackage {
    /// CoreSimulator's bookkeeping file at the top of every container. It identifies the
    /// container, so it is neither copied out nor replaced.
    static let containerMetadata = ".com.apple.mobile_container_manager.metadata.plist"

    /// "dev.tether.fixture 2026-12-03 10.15.00.xcappdata", like Xcode's Download Container…, made
    /// unique in `directory`.
    static func packageURL(bundleID: String, in directory: URL, date: Date = Date(), exists: (URL) -> Bool = { FileManager.default.fileExists(atPath: $0.path) }) -> URL {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd HH.mm.ss"
        let base = "\(bundleID) \(formatter.string(from: date))"
        var candidate = directory.appending(path: "\(base).xcappdata", directoryHint: .isDirectory)
        var counter = 2
        while exists(candidate) {
            candidate = directory.appending(path: "\(base) \(counter).xcappdata", directoryHint: .isDirectory)
            counter += 1
        }
        return candidate
    }

    /// The container's entries that belong in a package (or are replaced from one).
    static func copiedEntries(_ names: [String]) -> [String] {
        names.filter { $0 != containerMetadata && $0 != ".DS_Store" }.sorted()
    }

    /// Copies `container` into a new package in `directory` and returns the package.
    static func write(container: URL, bundleID: String, device: DeviceDescriptor, to directory: URL) throws -> URL {
        let fileManager = FileManager.default
        try fileManager.createDirectory(at: directory, withIntermediateDirectories: true)
        let package = packageURL(bundleID: bundleID, in: directory)
        let appData = package.appending(path: "AppData", directoryHint: .isDirectory)
        do {
            try fileManager.createDirectory(at: appData, withIntermediateDirectories: true)
            for name in copiedEntries(try fileManager.contentsOfDirectory(atPath: container.path)) {
                try fileManager.copyItem(at: container.appending(path: name), to: appData.appending(path: name))
            }
            let info: [String: Any] = [
                "BundleIdentifier": bundleID,
                "DeviceIdentifier": device.id.rawValue,
                "DeviceName": device.name,
                "DeviceModel": device.modelName,
                "OSVersion": device.osVersion,
                "DateCreated": Date(),
            ]
            let plist = try PropertyListSerialization.data(fromPropertyList: info, format: .xml, options: 0)
            try plist.write(to: package.appending(path: "AppDataInfo.plist"))
        } catch {
            try? fileManager.removeItem(at: package)
            throw DeviceError.operationFailed("Could not copy \(bundleID)'s data: \(error.localizedDescription)")
        }
        return package
    }

    /// The package's AppData folder, checked.
    static func appData(in package: URL) throws -> URL {
        let appData = package.appending(path: "AppData", directoryHint: .isDirectory)
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: appData.path, isDirectory: &isDirectory), isDirectory.boolValue else {
            throw DeviceError.operationFailed("\(package.lastPathComponent) is not an app data package: it has no AppData folder.")
        }
        return appData
    }

    /// Empties `container` (keeping its metadata file) and copies the package's AppData into it.
    /// The replacement is staged next to the container first, so a package that cannot be read
    /// leaves the old data in place.
    static func replace(container: URL, with package: URL) throws {
        let fileManager = FileManager.default
        let source = try appData(in: package)
        let staging = container.deletingLastPathComponent().appending(path: ".tether-replace-\(UUID().uuidString)", directoryHint: .isDirectory)
        defer { try? fileManager.removeItem(at: staging) }
        do {
            try fileManager.createDirectory(at: staging, withIntermediateDirectories: false)
            for name in copiedEntries(try fileManager.contentsOfDirectory(atPath: source.path)) {
                try fileManager.copyItem(at: source.appending(path: name), to: staging.appending(path: name))
            }
        } catch {
            throw DeviceError.operationFailed("Could not read \(package.lastPathComponent): \(error.localizedDescription)")
        }
        do {
            for name in copiedEntries(try fileManager.contentsOfDirectory(atPath: container.path)) {
                try fileManager.removeItem(at: container.appending(path: name))
            }
            for name in try fileManager.contentsOfDirectory(atPath: staging.path) {
                try fileManager.moveItem(at: staging.appending(path: name), to: container.appending(path: name))
            }
        } catch {
            throw DeviceError.operationFailed("Could not replace the app's data: \(error.localizedDescription)")
        }
    }
}
