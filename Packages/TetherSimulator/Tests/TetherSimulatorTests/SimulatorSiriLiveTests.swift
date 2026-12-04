import CoreGraphics
import Foundation
import ImageIO
import Testing
import TetherCore

@testable import TetherSimulator

/// What holding the side (lock) button, or the Siri button, does on an iPhone simulator, on a full
/// boot and on a slim one. Reboots the device in `TETHER_SIM_UDID`, so it runs only with
/// `TETHER_SIM_SIRI_TESTS=1` as well, on its own (`--filter SimulatorSiriLiveTests`), through
/// `Scripts/with-simulator.sh`. `TETHER_SIM_SIRI_DIR` names a folder for the screenshots and a
/// short report; without it they are not kept.
@Suite(
    .enabled(
        if: LiveSimulator.enabled && LiveSimulator.udid != nil && ProcessInfo.processInfo.environment["TETHER_SIM_SIRI_TESTS"] == "1",
        "set TETHER_SIM_SIRI_TESTS=1 as well to reboot the test simulator"))
struct SimulatorSiriLiveTests {
    /// How long a hold lasts: well past what the drawn side button counts as a hold.
    static let holdDuration = Duration.milliseconds(1500)

    struct Outcome {
        var boot: String
        var button: HardwareButton
        /// Whether the screen changed while the button was held (Siri's glow and warp of the screen).
        var changedWhileHeld: Bool
        /// Whether it changed at any time up to four seconds after.
        var screenChanged: Bool
        var siriProcesses: [String]
        var newProcesses: [String]
        var foreground: String
    }

    @Test func holdingTheSideButtonOrSiriOnFullAndSlimBoots() async throws {
        let id = DeviceID(try #require(LiveSimulator.udid))
        let folder = ProcessInfo.processInfo.environment["TETHER_SIM_SIRI_DIR"].map { URL(filePath: $0, directoryHint: .isDirectory) }
        if let folder { try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true) }
        let backend = SimulatorBackend()
        var outcomes: [Outcome] = []

        for slim in [false, true] {
            let boot = slim ? "slim" : "full"
            try await backend.shutdown(id)
            try await backend.boot(id, options: BootOptions(slim: slim))
            let device = try #require(try await SimulatorBackend().devices().first { $0.id == id })
            #expect(device.state == .booted)
            #expect(device.isSlim == slim)
            // The home screen, wallpaper included, settles well after boot reports ready.
            try await Task.sleep(for: .seconds(20))

            let session = try await backend.openSimulatorSession(for: id)
            for button in [HardwareButton.lock, .siri] {
                try await session.pressButton(.home)
                try await Task.sleep(for: .seconds(3))
                let before = try await session.screenshot().image
                try save(before, to: folder, name: "\(boot)-\(button.rawValue)-1-before")
                let processesBefore = try await siriProcesses(id)

                // A picture part way through the hold, then pictures after it.
                async let hold: Void = session.holdButton(button, duration: Self.holdDuration)
                try await Task.sleep(for: .milliseconds(1200))
                let during = try await session.screenshot().image
                try save(during, to: folder, name: "\(boot)-\(button.rawValue)-2-during-hold")
                try await hold
                try await Task.sleep(for: .seconds(1))
                let soon = try await session.screenshot().image
                try save(soon, to: folder, name: "\(boot)-\(button.rawValue)-3-after-1s")
                try await Task.sleep(for: .seconds(3))
                let after = try await session.screenshot().image
                try save(after, to: folder, name: "\(boot)-\(button.rawValue)-4-after-4s")
                let processes = try await siriProcesses(id)
                let foreground = try await session.foregroundApp()?.bundleID ?? "none"

                outcomes.append(
                    Outcome(
                        boot: boot, button: button, changedWhileHeld: Self.differs(before, during),
                        screenChanged: Self.differs(before, during) || Self.differs(before, soon) || Self.differs(before, after),
                        siriProcesses: processes, newProcesses: Set(processes).subtracting(processesBefore).sorted(),
                        foreground: foreground))

                // Away from Siri, and awake again if the hold locked the device.
                try await session.pressButton(.home)
                try await Task.sleep(for: .seconds(1))
                try await session.pressButton(.home)
                try await Task.sleep(for: .seconds(2))
            }
            await session.invalidate()
        }
        try await backend.shutdown(id)

        let report = outcomes.map {
            "\($0.boot) boot, hold \($0.button.rawValue): changed while held \($0.changedWhileHeld), by 4 s after \($0.screenChanged); new siri processes \($0.newProcesses); foreground \($0.foreground); all \($0.siriProcesses.sorted())"
        }.joined(separator: "\n")
        print(report)
        // On a full boot, holding the lock button starts Siri, which warps and glows the screen for as
        // long as the button is held. The Siri button itself does nothing visible in a simulator, and
        // a slim boot leaves the services Siri needs off, so neither of those is asserted.
        let fullLock = try #require(outcomes.first { $0.boot == "full" && $0.button == .lock })
        #expect(fullLock.changedWhileHeld, "holding the lock button for \(Self.holdDuration) should start Siri\n\(report)")
        if let folder { try Data((report + "\n").utf8).write(to: folder.appending(path: "siri-report.txt")) }
    }

    /// Whether more than a status bar's worth of the image changed.
    static func differs(_ first: CGImage, _ second: CGImage) -> Bool {
        guard first.width == second.width, first.height == second.height,
            let a = first.dataProvider?.data as Data?, let b = second.dataProvider?.data as Data?, a.count == b.count
        else { return true }
        let stride = 16
        var different = 0
        var total = 0
        a.withUnsafeBytes { left in
            b.withUnsafeBytes { right in
                var index = 0
                while index < a.count {
                    total += 1
                    if abs(Int(left[index]) - Int(right[index])) > 12 { different += 1 }
                    index += stride
                }
            }
        }
        return Double(different) / Double(max(total, 1)) > 0.03
    }

    private func save(_ image: CGImage, to folder: URL?, name: String) throws {
        guard let folder else { return }
        let url = folder.appending(path: "\(name).png")
        guard let destination = CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil) else { return }
        CGImageDestinationAddImage(destination, image, nil)
        CGImageDestinationFinalize(destination)
    }

    /// Running jobs whose label mentions Siri or the assistant.
    private func siriProcesses(_ id: DeviceID) async throws -> [String] {
        let simctl = try await SimulatorBackend().simctlOrThrow()
        let output = try await simctl.check(["spawn", id.rawValue, "launchctl", "list"], operation: "launchctl").standardOutput
        return output.split(separator: "\n").dropFirst().compactMap { row in
            let fields = row.split(separator: "\t")
            guard fields.count == 3, fields[0] != "-" else { return nil }
            let label = String(fields[2])
            return label.localizedCaseInsensitiveContains("siri") || label.localizedCaseInsensitiveContains("assistant") ? label : nil
        }
    }
}
