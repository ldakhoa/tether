import Foundation
import Testing

@testable import TetherRecording
@testable import TetherRecordingInspect

struct RecordingInspectCommandTests {
    @Test(arguments: [
        [],
        ["unknown"],
        ["frame", "--at", "0"],
        ["frame", "movie.mp4", "--output", "frame.png"],
        ["frame", "movie.mp4", "--at", "0"],
        ["frame", "movie.mp4", "--at", "NaN", "--output", "frame.png"],
        ["frame", "movie.mp4", "--at", "-1", "--output", "frame.png"],
        ["frame", "movie.mp4", "--at", "0", "--output", "--json"],
        ["diff", "movie.mp4", "--from", "1", "--to", "0"],
        ["diff", "movie.mp4", "--from", "0", "--to", "inf"],
        ["diff", "movie.mp4", "--from", "0", "--to", "1", "--threshold", "256"],
        ["diff", "movie.mp4", "--from", "0", "--to", "1", "--threshold", "1.5"],
        ["diff", "movie.mp4", "--from", "0", "--to", "1", "--index", "timeline.jsonl"],
        ["changes", "movie.mp4", "--to", "bad"],
        ["changes", "movie.mp4", "--json", "--json"],
        ["changes", "movie.mp4", "--from", "0", "--from", "1"],
        ["changes", "movie.mp4", "extra"],
    ] as [[String]])
    func usageErrors(arguments: [String]) async {
        #expect(throws: (any Error).self) { try RecordingInspectCommand.parse(arguments) }
        let result = await RecordingInspectCommand.run(arguments)
        #expect(result.status == 2)
        #expect(result.stdout.isEmpty)
        #expect(result.stderr.contains("Usage:"))
        #expect(!result.stderr.hasPrefix("Usage:"))
    }

    @Test(arguments: [["--help"], ["-h"], ["frame", "--help"], ["diff", "-h"], ["changes", "--help"]])
    func help(arguments: [String]) async {
        let result = await RecordingInspectCommand.run(arguments)
        #expect(result.status == 0 && result.stderr.isEmpty)
        #expect(result.stdout.contains("tether-recording-inspect"))
    }

    @Test func parsesSignedChangesRangeAndExplicitSidecar() throws {
        let operation = try RecordingInspectCommand.parse([
            "changes", "movie.mp4", "--json", "--from", "-0.5", "--index", "timeline.jsonl",
        ])
        guard case let .changes(video, index, from, to, json) = operation else {
            Issue.record("Expected the changes operation.")
            return
        }
        #expect(video.lastPathComponent == "movie.mp4")
        #expect(index?.lastPathComponent == "timeline.jsonl")
        #expect(from == -0.5 && to == nil && json)
    }

    @Test func inspectsMovieAndSidecar() async throws {
        try await withTemporaryDirectory { folder in
            let movie = try await makeInspectionMovie(in: folder)
            try writeInspectionIndex(for: movie)

            let framePath = folder.appending(path: "frame.png")
            let frame = await RecordingInspectCommand.run(["frame", movie.path, "--at", "0.51", "--output", framePath.path])
            #expect(frame.status == 0 && frame.stderr.isEmpty)
            #expect(frame.stdout.contains(framePath.path))
            #expect(frame.stdout.contains("Frame 2 at pts 0.75 s (64 × 48)"))
            let image = try decodeTestImage(Data(contentsOf: framePath))
            #expect(image.pixel(x: 30, y: 18).red > 200)

            let customIndex = folder.appending(path: "timeline.jsonl")
            try FileManager.default.copyItem(at: RecordingIndex.sidecarURL(for: movie), to: customIndex)
            let jsonFramePath = folder.appending(path: "frame-json.png")
            let jsonFrame = try await json([
                "frame", movie.path, "--at", "0.51", "--output", jsonFramePath.path, "--index", customIndex.path, "--json",
            ])
            #expect(jsonFrame["output"] as? String == jsonFramePath.path)
            #expect(jsonFrame["requested_seconds"] as? Double == 0.51)
            #expect(jsonFrame["actual_pts"] as? Double == 0.75)
            #expect(jsonFrame["frame_index"] as? Int == 2)
            #expect(jsonFrame["changed"] as? Bool == true)
            #expect(jsonFrame["width"] as? Int == 64 && jsonFrame["height"] as? Int == 48)

            let diffPath = folder.appending(path: "diff.png")
            let diff = await RecordingInspectCommand.run([
                "diff", movie.path, "--from", "0.25", "--to", "0.75", "--output", diffPath.path,
            ])
            #expect(diff.status == 0 && diff.stderr.isEmpty)
            #expect(diff.stdout.contains("256 changed pixels (8.33%)"))
            #expect(diff.stdout.contains("Bounding box: x=24, y=12, 16 × 16"))
            #expect(diff.stdout.contains("Max delta:"))
            #expect(diff.stdout.contains(diffPath.path))
            let highlight = try decodeTestImage(Data(contentsOf: diffPath))
            #expect(highlight.pixel(x: 30, y: 18).isClose(to: Pixel(red: 255, green: 0, blue: 255), tolerance: 2))

            let originalFiles = try FileManager.default.contentsOfDirectory(atPath: folder.path)
            let jsonDiff = try await json([
                "diff", movie.path, "--from", "0.25", "--to", "0.75", "--threshold", "20", "--json",
            ])
            #expect(jsonDiff["changed_pixels"] as? Int == 256)
            #expect(jsonDiff["percent_changed"] as? Double == 100.0 / 12.0)
            #expect(jsonDiff["threshold"] as? Int == 20)
            #expect(jsonDiff["bbox"] as? [String: Int] == ["x": 24, "y": 12, "w": 16, "h": 16])
            #expect(jsonDiff["output"] == nil && jsonDiff["png"] == nil)
            let currentFiles = try FileManager.default.contentsOfDirectory(atPath: folder.path)
            #expect(Set(currentFiles) == Set(originalFiles))

            try FileManager.default.removeItem(at: movie)
            let changes = await RecordingInspectCommand.run(["changes", movie.path])
            #expect(changes.status == 0 && changes.stderr.isEmpty)
            #expect(changes.stdout.contains("2 changed frames"))
            #expect(changes.stdout.contains("2 correlated input events"))
            #expect(changes.stdout.contains("Drag → frame 2 at 0.75 s"))
            #expect(changes.stdout.contains("Late tap (no matching change)"))

            let jsonChanges = try await json([
                "changes", movie.path, "--from", "0.25", "--to", "0.75", "--index", customIndex.path, "--json",
            ])
            #expect(jsonChanges["complete"] as? Bool == true)
            let frames = try #require(jsonChanges["changed_frames"] as? [[String: Any]])
            #expect(frames.compactMap { $0["i"] as? Int } == [2])
            let matches = try #require(jsonChanges["events"] as? [[String: Any]])
            #expect(matches.count == 1)
            let match = try #require(matches.first)
            #expect((match["event"] as? [String: Any])?["action"] as? String == "tap")
            #expect((match["next_change"] as? [String: Any])?["i"] as? Int == 2)

            let missing = await RecordingInspectCommand.run(["frame", movie.path, "--at", "0", "--output", framePath.path])
            #expect(missing.status == 1 && missing.stdout.isEmpty && !missing.stderr.isEmpty)
            let missingIndex = folder.appending(path: "missing.jsonl")
            let missingChanges = await RecordingInspectCommand.run(["changes", movie.path, "--index", missingIndex.path, "--json"])
            #expect(missingChanges.status == 1 && missingChanges.stdout.isEmpty)
            #expect(missingChanges.stderr.contains(missingIndex.path))
        }
    }

    private func json(_ arguments: [String]) async throws -> [String: Any] {
        let result = await RecordingInspectCommand.run(arguments)
        try #require(result.status == 0, Comment(rawValue: result.stderr))
        #expect(result.stderr.isEmpty)
        return try #require(JSONSerialization.jsonObject(with: Data(result.stdout.utf8)) as? [String: Any])
    }
}
