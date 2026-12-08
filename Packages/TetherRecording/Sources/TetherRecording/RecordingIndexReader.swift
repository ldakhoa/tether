import Foundation

public enum RecordingIndexReader {
    /// Reads an index independently of its movie. A prefix ending at a row boundary can be
    /// inspected without a footer. Malformed rows and inconsistent counts are reported as errors.
    public static func read(from url: URL) throws -> RecordingIndex {
        let file: FileHandle
        do {
            file = try FileHandle(forReadingFrom: url)
        } catch let error as CocoaError where error.code == .fileReadNoSuchFile || error.code == .fileNoSuchFile {
            throw RecordingIndexError.missing(url)
        }
        defer { try? file.close() }

        var rows = Rows()
        var remainder = Data()
        while let chunk = try file.read(upToCount: 64 * 1024), !chunk.isEmpty {
            remainder.append(chunk)
            var start = remainder.startIndex
            while let end = remainder[start...].firstIndex(of: 0x0A) {
                try rows.read(remainder[start..<end])
                start = end + 1
            }
            remainder = Data(remainder[start...])
            guard remainder.count <= Rows.maximumRowSize else { throw rows.invalidRow }
        }
        if !remainder.isEmpty { try rows.read(remainder) }
        guard let header = rows.header else { throw RecordingIndexError.invalidLine(1) }
        return RecordingIndex(header: header, frames: rows.frames, events: rows.events, footer: rows.footer)
    }

    private struct Rows {
        static let maximumRowSize = 64 * 1024
        private enum Kind: String, Decodable { case header, frame, event, footer }
        private struct Tag: Decodable { let type: Kind }

        private let decoder = JSONDecoder()
        private var line = 0
        private var changedFrames = 0
        var header: RecordingIndex.Header?
        var frames: [RecordingIndex.Frame] = []
        var events: [RecordingIndex.Event] = []
        var footer: RecordingIndex.Footer?

        var invalidRow: RecordingIndexError { .invalidLine(line + 1) }

        mutating func read(_ bytes: Data) throws {
            defer { line += 1 }
            guard bytes.count <= Self.maximumRowSize, footer == nil,
                  let tag = try? decoder.decode(Tag.self, from: bytes) else { throw invalidRow }
            if tag.type == .header {
                guard line == 0, let decoded = try? decoder.decode(RecordingIndex.Header.self, from: bytes),
                      decoded.fps > 0, decoded.width > 0, decoded.height > 0,
                      decoded.clock.wallMinusUptimeSec.isFinite, decoded.clock.originUptimeSec.isFinite
                else { throw invalidRow }
                header = decoded
                return
            }
            guard header != nil else { throw invalidRow }

            switch tag.type {
            case .frame:
                guard frames.count < RecordingIndexWriter.frameLimit,
                      let row = try? decoder.decode(RecordingIndex.Frame.self, from: bytes),
                      row.i == frames.count, row.pts.isFinite, row.pts >= 0, row.uptime.isFinite,
                      frames.last.map({ row.pts > $0.pts }) ?? true else { throw invalidRow }
                frames.append(row)
                if row.changed { changedFrames += 1 }
            case .event:
                guard events.count < RecordingIndexWriter.eventLimit,
                      let row = try? decoder.decode(RecordingIndex.Event.self, from: bytes),
                      row.t.isFinite, row.tEnd.map({ $0.isFinite && $0 >= row.t }) ?? true,
                      [row.x, row.y, row.endX, row.endY].allSatisfy({ $0.map { (0...1).contains($0) } ?? true })
                else { throw invalidRow }
                events.append(row)
            case .footer:
                guard let row = try? decoder.decode(RecordingIndex.Footer.self, from: bytes),
                      row.frames == frames.count, row.changedFrames == changedFrames, row.events == events.count,
                      row.eventsDropped >= 0, row.durationSec.isFinite, row.durationSec >= (frames.last?.pts ?? 0)
                else { throw invalidRow }
                footer = row
            case .header:
                throw invalidRow
            }
        }
    }
}
