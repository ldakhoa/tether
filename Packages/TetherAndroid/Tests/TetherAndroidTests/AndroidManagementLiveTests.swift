import Foundation
import Testing
import TetherCore

@testable import TetherAndroid

/// Renaming, cold booting and wiping a real emulator. Runs only with
/// `TETHER_ANDROID_LIVE_TESTS=1`, inside `Scripts/with-emulator.sh --no-boot`, which holds the
/// emulator slot, picks free ports, and stops the emulator whatever happens:
///
///     Scripts/heavy.sh swift build -j 8 --build-tests --package-path Packages/TetherAndroid
///     TETHER_ANDROID_LIVE_TESTS=1 Scripts/with-emulator.sh --no-boot TetherTest-Android \
///         Scripts/heavy.sh swift test -j 8 --package-path Packages/TetherAndroid \
///         --filter AndroidManagementLiveTests
///
/// The AVD must exist and is wiped: use one made for testing (`tether-android create
/// TetherTest-Android`). Its display name is set back at the end.
@Suite(
    .enabled(
        if: ProcessInfo.processInfo.environment["TETHER_ANDROID_LIVE_TESTS"] == "1"
            && ProcessInfo.processInfo.environment["TETHER_EMULATOR_CONSOLE_PORT"] != nil,
        "set TETHER_ANDROID_LIVE_TESTS=1 and run inside Scripts/with-emulator.sh --no-boot"))
struct AndroidManagementLiveTests {
    let environment = ProcessInfo.processInfo.environment
    let marker = "/data/local/tmp/tether-wipe-marker"

    @Test func renameColdBootAndWipe() async throws {
        let id = DeviceID(try #require(environment["TETHER_EMULATOR_AVD"]))
        let port = try #require(environment["TETHER_EMULATOR_CONSOLE_PORT"].flatMap(Int.init))
        let original = try #require(try await AndroidBackend().devices().first { $0.id == id }).name

        // Rename while stopped; a new backend, reading the files again, sees the new name.
        try await AndroidBackend().renameDevice(id, to: "TetherTest Renamed")
        #expect(try await AndroidBackend().devices().first { $0.id == id }?.name == "TetherTest Renamed")
        step("rename", "\(original) is now listed as TetherTest Renamed after a reload")

        // A cold boot starts the emulator with -no-snapshot-load.
        let backend = AndroidBackend()
        try await backend.boot(id, consolePort: port, coldBoot: true)
        if let base = environment["TETHER_ANDROID_GRPC_PORT"].flatMap(Int.init) {
            let control = try #require(AndroidSDK.runningEmulators().first { $0.avdName == id.rawValue }?.grpcPort)
            #expect((base...min(base + 100, 65535)).contains(control))
            #expect((control - base).isMultiple(of: 2))
            #expect(control != port && control != port + 1)
        }
        let arguments = emulatorArguments(avd: id.rawValue)
        #expect(arguments.contains("-no-snapshot-load"), "\(arguments)")
        step("cold boot", "booted; the emulator runs with: \(arguments)")
        await #expect(throws: DeviceError.self) { try await backend.boot(id, consolePort: port, coldBoot: true) }

        // Renaming a running emulator holds when it shuts down.
        try await backend.renameDevice(id, to: "TetherTest Renamed Again")

        // Leave something in the emulator's data, then try to wipe it while it runs.
        let session = try await backend.openAndroidSession(for: id)
        _ = try await session.runShell("echo kept > \(marker)")
        #expect(try await session.runShell("cat \(marker)").output.contains("kept"))
        await session.invalidate()
        await #expect(throws: DeviceError.self) { try await backend.wipeDeviceData(id) }
        step("refused", "wiping refused while the emulator runs; the marker file is on the device")

        try await backend.shutdown(id)
        try await waitForExit(avd: id.rawValue)
        #expect(try await AndroidBackend().devices().first { $0.id == id }?.name == "TetherTest Renamed Again")
        let folder = try #require(await backend.deviceFolder(id))
        step("shut down", "name after the emulator exited: TetherTest Renamed Again; folder holds \(contents(folder))")

        // A plain boot after a shutdown still sees the marker.
        try await backend.boot(id, consolePort: port)
        #expect(!emulatorArguments(avd: id.rawValue).contains("-no-snapshot-load"))
        var check = try await backend.openAndroidSession(for: id)
        #expect(try await check.runShell("cat \(marker)").output.contains("kept"))
        await check.invalidate()
        try await backend.shutdown(id)
        try await waitForExit(avd: id.rawValue)
        step("kept", "a plain boot still had the marker file")

        // Wipe, boot, and the marker is gone.
        try await backend.wipeDeviceData(id)
        step("wiped", "folder now holds \(contents(folder))")
        try await backend.boot(id, consolePort: port)
        check = try await backend.openAndroidSession(for: id)
        let after = try await check.runShell("ls \(marker) 2>&1; echo status $?")
        await check.invalidate()
        #expect(!after.output.contains("status 0"), "\(after.output)")
        step("fresh", "after the wipe and a boot: \(after.output.trimmingCharacters(in: .whitespacesAndNewlines))")
        try await backend.shutdown(id)
        try await waitForExit(avd: id.rawValue)
        try await AndroidBackend().renameDevice(id, to: original)
    }

    /// The command line of the emulator process running `avd`, from `ps`.
    private func emulatorArguments(avd: String) -> [String] {
        let process = Process()
        process.executableURL = URL(filePath: "/bin/ps")
        process.arguments = ["-axww", "-o", "args="]
        let pipe = Pipe()
        process.standardOutput = pipe
        try? process.run()
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        let line = String(decoding: data, as: UTF8.self).split(separator: "\n").first {
            $0.contains("qemu") && $0.contains("-avd \(avd) ")
        }
        return line.map { $0.split(separator: " ").map(String.init).filter { $0.hasPrefix("-") } } ?? []
    }

    private func waitForExit(avd: String) async throws {
        for _ in 0..<120 where !emulatorArguments(avd: avd).isEmpty {
            try await Task.sleep(for: .milliseconds(500))
        }
        #expect(emulatorArguments(avd: avd).isEmpty)
    }

    private func contents(_ folder: URL) -> String {
        ((try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? []).sorted().joined(separator: ", ")
    }

    private func step(_ name: String, _ detail: String) {
        print("[management] \(name): \(detail)")
    }
}
