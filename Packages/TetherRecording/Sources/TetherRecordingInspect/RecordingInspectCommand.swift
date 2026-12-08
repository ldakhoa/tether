import Foundation
import TetherRecording

enum RecordingInspectCommand {
    static let usage = """
        Usage:
          tether-recording-inspect frame <video-path> --at <seconds> --output <png-path> [--index <index-path>] [--json]
          tether-recording-inspect diff <video-path> --from <s1> --to <s2> [--output <png-path>] [--threshold <0-255>] [--json]
          tether-recording-inspect changes <video-path> [--index <index-path>] [--from <s1>] [--to <s2>] [--json]
          tether-recording-inspect --help
        """

    struct Response: Equatable {
        let status: Int32
        var stdout = ""
        var stderr = ""
    }

    enum Operation {
        case help
        case frame(video: URL, at: Double, output: URL, index: URL?, json: Bool)
        case diff(video: URL, from: Double, to: Double, output: URL?, threshold: UInt8, json: Bool)
        case changes(video: URL, index: URL?, from: Double?, to: Double?, json: Bool)
    }

    private struct UsageError: LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }

    static func parse(_ arguments: [String]) throws -> Operation {
        guard let command = arguments.first else { throw UsageError(message: "Missing subcommand.") }
        let help = ["--help", "-h"]
        if arguments.count == 1, help.contains(command) { return .help }

        let allowed: Set<String>
        switch command {
        case "frame": allowed = ["--at", "--output", "--index"]
        case "diff": allowed = ["--from", "--to", "--output", "--threshold"]
        case "changes": allowed = ["--index", "--from", "--to"]
        default: throw UsageError(message: "Unknown subcommand: \(command).")
        }

        var remaining = arguments.dropFirst()
        if remaining.count == 1, let option = remaining.first, help.contains(option) { return .help }
        guard let path = remaining.popFirst(), !path.isEmpty, !path.hasPrefix("-") else {
            throw UsageError(message: "Missing <video-path>.")
        }
        let video = URL(fileURLWithPath: path)
        var values: [String: String] = [:]
        var json = false
        while let option = remaining.popFirst() {
            if option == "--json", !json {
                json = true
                continue
            }
            guard allowed.contains(option) || option == "--json" else {
                throw UsageError(message: "Unexpected argument: \(option).")
            }
            guard option != "--json", values[option] == nil else {
                throw UsageError(message: "Duplicate option: \(option).")
            }
            guard let value = remaining.popFirst(), !value.isEmpty, !value.hasPrefix("--"), value != "-h" else {
                throw UsageError(message: "Missing value for \(option).")
            }
            values[option] = value
        }

        func required(_ option: String) throws -> String {
            guard let value = values[option] else { throw UsageError(message: "Missing required option \(option).") }
            return value
        }

        func seconds(_ value: String, option: String, signed: Bool = false) throws -> Double {
            guard let time = Double(value), time.isFinite, signed || time >= 0 else {
                let qualifier = signed ? "finite" : "finite, nonnegative"
                throw UsageError(message: "\(option) requires a \(qualifier) number of seconds.")
            }
            return time
        }

        func range(_ from: Double?, _ to: Double?) throws {
            if let from, let to, from > to { throw UsageError(message: "--from must be at or before --to.") }
        }

        let output = values["--output"].map { URL(fileURLWithPath: $0) }
        let index = values["--index"].map { URL(fileURLWithPath: $0) }
        switch command {
        case "frame":
            let at = try seconds(required("--at"), option: "--at")
            return .frame(video: video, at: at, output: URL(fileURLWithPath: try required("--output")), index: index, json: json)
        case "diff":
            let from = try seconds(required("--from"), option: "--from")
            let to = try seconds(required("--to"), option: "--to")
            try range(from, to)
            guard let threshold = UInt8(values["--threshold"] ?? "40") else {
                throw UsageError(message: "--threshold requires an integer from 0 to 255.")
            }
            return .diff(video: video, from: from, to: to, output: output, threshold: threshold, json: json)
        default:
            let from = try values["--from"].map { try seconds($0, option: "--from", signed: true) }
            let to = try values["--to"].map { try seconds($0, option: "--to", signed: true) }
            try range(from, to)
            return .changes(video: video, index: index, from: from, to: to, json: json)
        }
    }

    static func run(_ arguments: [String]) async -> Response {
        do {
            let operation = try parse(arguments)
            let output = try await execute(operation)
            return Response(status: 0, stdout: output + "\n")
        } catch let error as UsageError {
            return Response(status: 2, stderr: "\(error.message)\n\n\(usage)\n")
        } catch {
            return Response(status: 1, stderr: "tether-recording-inspect: \(error.localizedDescription)\n")
        }
    }

    private static func execute(_ operation: Operation) async throws -> String {
        switch operation {
        case .help:
            return usage
        case .frame(let video, let at, let output, let index, let json):
            if let index, !FileManager.default.fileExists(atPath: index.path) {
                throw RecordingIndexError.missing(index)
            }
            let frame = try await RecordingInspector.extractFrame(videoURL: video, at: at, outputURL: output, indexURL: index)
            if json { return try encode(FrameReport(frame: frame, requestedSeconds: at, output: output.path)) }
            return "Wrote \(output.path)\nFrame \(frame.i) at pts \(frame.pts) s (\(frame.width) × \(frame.height))"
        case .diff(let video, let from, let to, let output, let threshold, let json):
            let diff = try await RecordingInspector.diffFrames(videoURL: video, from: from, to: to, threshold: threshold, outputURL: output)
            let percent = 100 * Double(diff.changedPixels) / (Double(diff.width) * Double(diff.height))
            if json { return try encode(DiffReport(diff: diff, percentChanged: percent)) }
            var lines = [
                "\(diff.changedPixels) changed pixels (\(String(format: "%.2f", percent))%)",
                "Max delta: \(diff.maxDelta)",
            ]
            if let box = diff.bbox { lines.append("Bounding box: x=\(box.x), y=\(box.y), \(box.w) × \(box.h)") }
            if let path = diff.path { lines.append("Wrote \(path)") }
            return lines.joined(separator: "\n")
        case .changes(let video, let index, let from, let to, let json):
            let changes = try RecordingInspector.listChanges(videoURL: video, from: from, to: to, indexURL: index)
            if json { return try encode(changes) }
            var lines = ["\(changes.changedFrames.count) changed frames"]
            for frame in changes.changedFrames {
                lines.append("  Frame \(frame.i) at pts \(frame.pts) s")
            }
            lines.append("\(changes.events.count) correlated input events")
            for match in changes.events {
                lines.append("  \(match.event.t) s: \(match.event.summary) → frame \(match.nextChange.i) at \(match.nextChange.pts) s")
            }
            for event in changes.unmatchedEvents {
                lines.append("  \(event.t) s: \(event.summary) (no matching change)")
            }
            if !changes.complete {
                lines.append("Index incomplete (truncated: \(changes.truncated), events dropped: \(changes.eventsDropped))")
            }
            return lines.joined(separator: "\n")
        }
    }

    private static func encode(_ value: some Encodable) throws -> String {
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return String(decoding: try encoder.encode(value), as: UTF8.self)
    }

    private struct FrameReport: Encodable {
        let output: String
        let requestedSeconds: Double
        let actualPts: Double
        let frameIndex: Int
        let changed: Bool?
        let width: Int
        let height: Int

        init(frame: ExtractedFrameResult, requestedSeconds: Double, output: String) {
            self.output = output
            self.requestedSeconds = requestedSeconds
            actualPts = frame.decodedPts
            frameIndex = frame.i
            changed = frame.changed
            width = frame.width
            height = frame.height
        }
    }

    private struct DiffReport: Encodable {
        let from: Double
        let to: Double
        let threshold: UInt8
        let changedPixels: Int
        let percentChanged: Double
        let maxDelta: UInt8
        let bbox: FrameDiffResult.Bounds?
        let output: String?
        let width: Int
        let height: Int

        init(diff: FrameDiffResult, percentChanged: Double) {
            from = diff.from
            to = diff.to
            threshold = diff.threshold
            changedPixels = diff.changedPixels
            self.percentChanged = percentChanged
            maxDelta = diff.maxDelta
            bbox = diff.bbox
            output = diff.path
            width = diff.width
            height = diff.height
        }
    }
}
