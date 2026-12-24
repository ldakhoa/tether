import CoreGraphics
import Foundation
import TetherCore

/// What a running Android guest says of itself, read once after it has booted.
struct AndroidGuestFacts: Equatable, Sendable {
    /// `ro.product.cpu.abilist`, the guest's own architecture first.
    var architectures: [String] = []
    /// `ro.build.characteristics`, such as "emulator" or "tablet".
    var characteristics: [String] = []
    /// The text after `GLES:` in SurfaceFlinger's report.
    var renderer: String?
    /// The service tier Tether started the guest with; nil for one with all its apps.
    var serviceTier: SimulatorServiceTier?

    static let script = [
        "echo abi=$(getprop ro.product.cpu.abilist)",
        "echo char=$(getprop ro.build.characteristics)",
        "echo tier=$(settings get global \(AndroidServiceTiers.setting))",
        "dumpsys SurfaceFlinger 2>/dev/null | grep -m1 'GLES:'",
    ].joined(separator: "; ")

    /// Reads `script`'s output. Nil when the guest named no architecture, which every booted
    /// guest does: the read failed.
    init?(output: String) {
        func list(_ text: String) -> [String] {
            text.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        }
        for line in output.split(whereSeparator: \.isNewline) {
            let line = line.trimmingCharacters(in: .whitespaces)
            if line.hasPrefix("abi=") {
                architectures = list(String(line.dropFirst("abi=".count)))
            } else if line.hasPrefix("char=") {
                characteristics = list(String(line.dropFirst("char=".count)).lowercased())
            } else if line.hasPrefix("tier=") {
                serviceTier = AndroidServiceTiers.tier(String(line.dropFirst("tier=".count)))
            } else if line.hasPrefix("GLES:") {
                let text = line.dropFirst("GLES:".count).trimmingCharacters(in: .whitespaces)
                renderer = text.isEmpty ? nil : text
            }
        }
        if architectures.isEmpty { return nil }
    }

    /// Asks a booted emulator over its own adb port. Nil when it does not answer in time.
    static func read(_ emulator: RunningEmulator) async -> AndroidGuestFacts? {
        guard let key = try? AdbKey.load(emulator: emulator.avdName),
              let adb = try? await AdbConnection.connect(port: emulator.adbPort, key: key, timeout: .seconds(3))
        else { return nil }
        defer { adb.close() }
        // The last command is a search, which fails when there is no such line.
        guard let result = try? await adb.shell(script, timeout: .seconds(10)) else { return nil }
        return AndroidGuestFacts(output: result.output)
    }
}

extension DeviceDescriptor {
    /// Shows the service tier a booted guest runs with.
    mutating func runs(with tier: SimulatorServiceTier?) {
        isSlim = tier != nil
        serviceTier = tier
    }
}

extension DeviceFacts {
    /// The facts of an emulator from its configuration and, while it runs, from its guest. What
    /// draws the screen is known only from the guest.
    init(avd: AVD, hinge: Bool, guest: AndroidGuestFacts?) {
        func value(_ key: String) -> String? { avd.config[key].flatMap { $0.isEmpty ? nil : $0 } }
        self.init(
            deviceType: value("hw.device.name"), maker: value("hw.device.manufacturer"),
            form: Self.androidForm(config: avd.config, hinge: hinge, characteristics: guest?.characteristics ?? []),
            architectures: guest?.architectures ?? avd.abi.map { [$0] } ?? [], renderer: guest?.renderer)
    }

    /// What the guest says alone, for an emulator whose configuration is not at hand.
    init(guest: AndroidGuestFacts) {
        self.init(
            form: Self.androidForm(config: [:], hinge: false, characteristics: guest.characteristics),
            architectures: guest.architectures, renderer: guest.renderer)
    }

    /// The shape an emulator is built with. The guest's characteristics or the image's tag name a
    /// watch, a television or a headset. A handheld is a foldable with a hinge, and otherwise a
    /// tablet from 600 dp of width, as Android itself decides. Nil when neither says.
    static func androidForm(config: [String: String], hinge: Bool, characteristics: [String]) -> Form? {
        if characteristics.contains("watch") { return .watch }
        if characteristics.contains("tv") { return .tv }
        if characteristics.contains("automotive") { return nil }
        let tag = config["tag.id"]?.lowercased() ?? ""
        if tag.contains("wear") { return .watch }
        if tag.contains("-tv") { return .tv }
        if tag.contains("-xr") { return .headset }
        // The images for phones and tablets; any other is for something without a word here.
        let handheld = ["default", "google_apis", "google_apis_playstore", "aosp_atd", "google_atd"]
        guard handheld.contains(where: { tag == $0 || tag.hasPrefix($0 + "_") }) else { return nil }
        if hinge { return .foldable }
        if characteristics.contains("tablet") { return .tablet }
        // This one changes its size, and its shape with it, while it runs.
        if config["hw.device.name"] == "resizable" { return nil }
        guard let width = config["hw.lcd.width"].flatMap(Double.init),
              let height = config["hw.lcd.height"].flatMap(Double.init),
              let density = config["hw.lcd.density"].flatMap(Double.init),
              width > 0, height > 0, density > 0 else { return nil }
        return min(width, height) * 160 / density >= 600 ? .tablet : .phone
    }
}
