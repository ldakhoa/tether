import Foundation
import TetherCore

struct AdbScreencap {
    struct Display {
        let physicalID: UInt64
        let hardwareID: Int?
    }

    let displayID: UInt64?

    static func displays(_ surfaceFlinger: String) -> [Display] {
        surfaceFlinger.split(whereSeparator: \.isNewline).compactMap { line in
            guard let match = line.firstMatch(of: /^\s*Display\s+(\d+)\b/), let id = UInt64(match.1) else { return nil }
            let hardwareID = line.firstMatch(of: /EMU_display_(\d+)/) ?? line.firstMatch(of: /HWC display (\d+)/)
            return Display(physicalID: id, hardwareID: hardwareID.flatMap { Int($0.1) })
        }
    }

    init(displays: [Display], displayInfo: String, preferred: Int? = nil) {
        guard displays.count > 1 else {
            displayID = nil
            return
        }
        var powered: Set<UInt64> = []
        var primary: UInt64?
        for line in displayInfo.split(whereSeparator: \.isNewline) {
            guard let match = line.firstMatch(of: /uniqueId[= ]+"?local:(\d+)\b/), let id = UInt64(match.1),
                displays.contains(where: { $0.physicalID == id })
            else { continue }
            if line.contains("DisplayDeviceInfo{"), line.contains(/\bstate ON\b/) { powered.insert(id) }
            if line.contains("mBaseDisplayInfo="), line.contains("displayId 0,") { primary = id }
        }
        let candidates = powered.isEmpty ? displays : displays.filter { powered.contains($0.physicalID) }
        let selected = preferred.flatMap { index in candidates.first { $0.hardwareID == index } }
        displayID = selected?.physicalID
            ?? candidates.first { $0.physicalID == primary }?.physicalID
            ?? candidates.first { $0.hardwareID == 0 }?.physicalID
            ?? candidates.first?.physicalID
    }

    static func resolve(over adb: any AdbTransport, preferred: Int? = nil) async -> Self {
        let listing = try? await adb.shell("dumpsys SurfaceFlinger --display-id", timeout: .seconds(2))
        let displays = Self.displays(listing?.output ?? "")
        var info = ""
        if displays.count > 1 {
            info = (try? await adb.shell(
                "dumpsys display | grep -E 'DisplayDeviceInfo|mBaseDisplayInfo='", timeout: .seconds(2)).output) ?? ""
        }
        return Self(displays: displays, displayInfo: info, preferred: preferred)
    }

    func command(png: Bool) -> String {
        "screencap" + (png ? " -p" : "") + (displayID.map { " -d \($0)" } ?? "")
    }

    func read(over adb: any AdbTransport, png: Bool) async throws -> Data {
        try Task.checkCancellation()
        let result = try await adb.shell(command(png: png), timeout: png ? .seconds(20) : .seconds(10))
        guard result.succeeded else { throw DeviceError.operationFailed("screencap failed: \(result.failureMessage)") }
        return result.standardOutput
    }
}
