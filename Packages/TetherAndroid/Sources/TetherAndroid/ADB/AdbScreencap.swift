import Foundation
import TetherCore

struct AdbScreencap {
    struct RawLayout {
        let width: Int
        let height: Int
        let pixelOffset: Int

        init?(_ data: Data) {
            var offset = 0
            if data.starts(with: "[Warning] Multiple displays".utf8) {
                for byte in data.prefix(4096) {
                    guard byte == 9 || byte == 10 || byte == 13 || (32...126).contains(byte) else { return nil }
                    offset += 1
                    if byte == 10, let frame = Self(data, offset: offset) {
                        self = frame
                        return
                    }
                }
                return nil
            }
            self.init(data, offset: 0)
        }

        private init?(_ data: Data, offset: Int) {
            let remaining = data.count - offset
            guard remaining >= 12 else { return nil }
            width = Int(data.readLE(UInt32.self, at: offset))
            height = Int(data.readLE(UInt32.self, at: offset + 4))
            guard width > 0, height > 0, width <= (remaining - 12) / 4 / height else { return nil }
            pixelOffset = data.count - width * height * 4
            guard pixelOffset - offset == 12 || pixelOffset - offset == 16 else { return nil }
        }
    }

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
