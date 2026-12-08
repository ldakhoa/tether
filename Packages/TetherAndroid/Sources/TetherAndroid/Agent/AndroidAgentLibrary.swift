import Foundation

/// Locates `TetherAndroidAgent.dex`, the lightweight on-device mirroring and input server that
/// Tether runs over adb on physical Android devices and non-gRPC emulators.
public enum AndroidAgentLibrary {
    public static let fileName = "TetherAndroidAgent.dex"

    /// Searches `TETHER_ANDROID_AGENT_DEX`, the app bundle, beside the executable, and the
    /// package's local build folder.
    public static func locate(
        environment: [String: String] = ProcessInfo.processInfo.environment,
        bundle: Bundle = .main,
        fileManager: FileManager = .default
    ) -> URL? {
        var candidates: [URL] = []
        if let override = environment["TETHER_ANDROID_AGENT_DEX"], !override.isEmpty {
            candidates.append(URL(filePath: override))
        }
        if let resource = bundle.url(forResource: "TetherAndroidAgent", withExtension: "dex") {
            candidates.append(resource)
        }
        if let resourceFolder = bundle.resourceURL {
            candidates.append(resourceFolder.appending(path: fileName))
        }
        if let executable = bundle.executableURL {
            let directory = executable.resolvingSymlinksInPath().deletingLastPathComponent()
            candidates.append(directory.appending(path: fileName))
        }
        // Source checkout relative to this file: Packages/TetherAndroid/Agent/build/TetherAndroidAgent.dex
        let sourceDir = URL(filePath: #filePath)
            .deletingLastPathComponent()  // Agent/
            .deletingLastPathComponent()  // TetherAndroid/
            .deletingLastPathComponent()  // Sources/
            .deletingLastPathComponent()  // TetherAndroid package root
        candidates.append(sourceDir.appending(path: "Agent/build/\(fileName)"))
        return candidates.first {
            let file = $0.resolvingSymlinksInPath()
            return fileManager.isReadableFile(atPath: file.path(percentEncoded: false))
                && (try? file.resourceValues(forKeys: [.isRegularFileKey]))?.isRegularFile == true
        }
    }
}
