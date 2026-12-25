import Foundation
import Testing
import TetherCore

/// `LogTimestamp` stands in for a `DateFormatter`, so it is compared with one, to the last bit.
@Suite struct LogTimestampTests {
    private let formatter: DateFormatter = {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd HH:mm:ss.SSSSSSZ"
        return formatter
    }()

    /// SplitMix64, so that every run checks the same timestamps.
    private struct Seeded: RandomNumberGenerator {
        var state: UInt64
        mutating func next() -> UInt64 {
            state &+= 0x9E37_79B9_7F4A_7C15
            var value = state
            value = (value ^ (value >> 30)) &* 0xBF58_476D_1CE4_E5B9
            value = (value ^ (value >> 27)) &* 0x94D0_49BB_1331_11EB
            return value ^ (value >> 31)
        }
    }

    @Test func matchesTheFormatterOnGeneratedTimestamps() {
        var random = Seeded(state: 1)
        var differing: [String] = []
        for index in 0..<6000 {
            // Most near the present, the rest over every year the function takes.
            let years = index % 3 == 0 ? 1600...9999 : 1960...2045
            let offset = Int.random(in: -14...14, using: &random)
            let fields: [CVarArg] = [
                Int.random(in: years, using: &random), Int.random(in: 1...12, using: &random),
                Int.random(in: 1...28, using: &random), Int.random(in: 0...23, using: &random),
                Int.random(in: 0...59, using: &random), Int.random(in: 0...59, using: &random),
                Int.random(in: 0...999_999, using: &random), offset < 0 ? "-" as NSString : "+" as NSString,
                abs(offset), [0, 30, 45][Int.random(in: 0...2, using: &random)],
            ]
            let text = String(format: "%04d-%02d-%02d %02d:%02d:%02d.%06d%@%02d%02d", arguments: fields)
            guard let date = LogTimestamp.date(from: text), date == formatter.date(from: text) else {
                differing.append(text)
                continue
            }
        }
        #expect(differing.isEmpty, "\(differing.count) differ, first \(differing.prefix(5))")
    }

    @Test(arguments: [
        "1969-12-31 23:59:59.999999+0000", "1970-01-01 00:00:00.000999+0000", "1601-01-01 00:00:00.000001-1200",
        "2024-02-29 23:59:59.999999+0800", "2000-02-29 00:00:00.000000-0800", "2026-12-31 23:59:59.999500+1400",
        "2026-01-31 12:00:00.123456-0000",
    ])
    func readsUnusualDates(_ text: String) {
        let date = LogTimestamp.date(from: text)
        #expect(date != nil)
        #expect(date == formatter.date(from: text))
    }

    /// Whatever is not the exact layout with a real date is the formatter's to accept or refuse.
    @Test(arguments: [
        "2025-02-29 10:00:00.000000+0800", "1900-02-29 10:00:00.000000+0800", "2026-04-31 10:00:00.000000+0800",
        "2026-13-01 10:00:00.000000+0800", "2026-00-10 10:00:00.000000+0800", "2026-01-00 10:00:00.000000+0800",
        "2026-12-03 24:00:00.000000+0800", "2026-12-03 10:60:00.000000+0800", "2026-12-31 23:59:60.000000+0000",
        "2026-12-03 10:00:00.000000+2500", "2026-12-03 10:00:00.000000+0860", "1582-10-10 10:00:00.000000+0000",
        "0000-01-01 10:00:00.000000+0000", "2026-12-03 10:00:00.000000+08:00", "2026-12-03 10:00:00.00000+0800",
        "2026-12-03 10:00:00.000000Z", "2026-12-03T10:00:00.000000+0800", "2026-12-03 10:00:00.000000+0800 ",
        " 2026-12-03 10:00:00.000000+0800", "2026-12-03 10:00:00.00000a+0800", "2026-12-0\u{663} 10:00:00.00000+0800",
        "", "yesterday",
    ])
    func leavesEverythingElseToTheFormatter(_ text: String) {
        #expect(LogTimestamp.date(from: text) == nil)
    }
}
