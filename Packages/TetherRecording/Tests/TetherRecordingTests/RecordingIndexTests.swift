import Foundation
import TetherCore
import Testing

@testable import TetherRecording

@Suite("Recording indexes")
struct RecordingIndexTests {
    @Test("JSON Lines preserve timing, repeat frames, drag coordinates and row limits")
    func roundTrip() async throws {
        try await withTemporaryDirectory { folder in
            let movie = folder.appending(path: "Sample.mp4")
            let header = indexHeader(for: movie)
            let writer = try RecordingIndexWriter(videoURL: movie, frameLimit: 2, eventLimit: 1)
            try writer.begin(header)
            try writer.appendFrame(pts: 0, uptime: 100, changed: true)
            try writer.recordEvent(.init(
                timestamp: Date(timeIntervalSince1970: 1100.125), kind: .drag, action: "pan", summary: "First\nstep",
                x: 0.25, y: 0.4, endTimestamp: Date(timeIntervalSince1970: 1100.5), endX: 0.8, endY: 0.9
            ))
            try writer.appendFrame(pts: 0.5, uptime: 100.5, changed: false)
            try writer.appendFrame(pts: 0.75, uptime: 100.75, changed: true)
            try writer.recordEvent(.init(kind: .tap, action: "tap", summary: "Dropped"))
            #expect(!FileManager.default.fileExists(atPath: writer.url.path))
            let url = try writer.finish(durationSec: 1)
            #expect(url.lastPathComponent == "Sample.index.jsonl")

            let lines = try String(contentsOf: url, encoding: .utf8).split(separator: "\n")
            #expect(lines.count == 5)
            let tags = try lines.map {
                try #require((JSONSerialization.jsonObject(with: Data($0.utf8)) as? [String: Any])?["type"] as? String)
            }
            #expect(tags == ["header", "frame", "event", "frame", "footer"])

            let index = try RecordingIndexReader.read(from: url)
            #expect(index.header == header)
            #expect(index.frames.map(\.i) == [0, 1])
            #expect(index.frames.map(\.pts) == [0, 0.5])
            #expect(index.frames.map(\.uptime) == [100, 100.5])
            #expect(index.frames.map(\.changed) == [true, false])
            let drag = try #require(index.events.first)
            #expect(drag.t == 0.125)
            #expect(drag.tEnd == 0.5)
            #expect(drag.kind == .drag)
            #expect(drag.action == "pan")
            #expect(drag.summary == "First\nstep")
            #expect(drag.x == 0.25 && drag.y == 0.4 && drag.endX == 0.8 && drag.endY == 0.9)
            #expect(index.footer == .init(frames: 2, changedFrames: 1, durationSec: 1, events: 1, eventsDropped: 1, truncated: true))

            let prefix = folder.appending(path: "prefix.jsonl")
            try lines.dropLast().joined(separator: "\n").write(to: prefix, atomically: true, encoding: .utf8)
            let partial = try RecordingIndexReader.read(from: prefix)
            #expect(partial.frames == index.frames)
            #expect(partial.footer == nil)

            try (lines.dropLast().joined(separator: "\n") + "\n{}\n").write(to: prefix, atomically: true, encoding: .utf8)
            #expect(throws: RecordingIndexError.self) { _ = try RecordingIndexReader.read(from: prefix) }
        }
    }

    @Test("the writer caps events separately and accounts for invalid input")
    func droppedEvents() async throws {
        try await withTemporaryDirectory { folder in
            let movie = folder.appending(path: "Sample.mp4")
            let writer = try RecordingIndexWriter(videoURL: movie, header: indexHeader(for: movie))
            try writer.recordEvent(.init(kind: .tap, action: "tap", summary: "Bad coordinate", x: .nan))
            try writer.recordEvent(.init(kind: .key, action: "key", summary: String(repeating: "a", count: 4097)))
            try writer.recordEvent(.init(timestamp: Date(timeIntervalSince1970: 1099.5), kind: .key, action: "key", summary: "Early"))
            try writer.appendFrame(pts: 0, uptime: 100, changed: true)
            #expect(throws: RecordingIndexError.self) { try writer.appendFrame(pts: 0, uptime: 100, changed: false) }
            let index = try RecordingIndexReader.read(from: writer.finish(durationSec: 0.5))
            #expect(index.events.map(\.t) == [-0.5])
            #expect(index.footer?.eventsDropped == 2)
            #expect(index.footer?.truncated == false)
        }
    }

    @Test("recording writes an index only when enabled and joins it to the actual movie samples")
    func optIn() async throws {
        try await withTemporaryDirectory { folder in
            let display = ScriptedDisplay(width: 64, height: 96)
            let session = StubSession(display: display)
            let off = makeRecorder(in: folder)
            try await off.startRecording(of: session, to: folder.appending(path: "Off.mp4"))
            await off.recordEvent(.init(kind: .tap, action: "tap", summary: "Ignored"))
            try await Task.sleep(for: .milliseconds(40))
            let offMovie = try await off.stopRecording(deviceID: session.device.id)
            #expect(!FileManager.default.fileExists(atPath: RecordingIndex.sidecarURL(for: offMovie).path))

            let recorder = SurfaceRecorder(options: { RecordingOptions(directory: folder, writeIndex: true) })
            let recording = try await recorder.startRecording(of: session, to: folder.appending(path: "On.mp4"))
            let repeated = try #require(display.latestFrame)
            try await Task.sleep(for: .milliseconds(100))
            display.sendExtra(DisplayFrame(surface: repeated.surface, sequence: 50))
            try await Task.sleep(for: .milliseconds(100))
            let tap = RecordingInputEvent(kind: .tap, action: "tap", summary: "Change picture", x: 0.3, y: 0.4)
            await recorder.recordEvent(tap, deviceID: session.device.id)
            try await Task.sleep(for: .milliseconds(25))
            display.show(blue: 0xD0)
            try await Task.sleep(for: .milliseconds(100))
            try await recorder.stopRecording(deviceID: session.device.id)

            let movie = try await inspectMovie(at: recording.url)
            let index = try RecordingIndexReader.read(from: RecordingIndex.sidecarURL(for: recording.url))
            #expect(index.header.file == "On.mp4")
            #expect(index.header.fps == 60)
            #expect(index.header.codec == "h264")
            #expect(index.header.width == 64 && index.header.height == 96 && index.header.rotation == 0)
            #expect(index.frames.map(\.pts) == movie.presentationTimes)
            #expect(index.frames.map(\.changed) == [true, false, true])
            #expect(index.footer?.durationSec == movie.duration)
            let event = try #require(index.events.first)
            #expect(abs(event.t - index.header.clock.mediaTime(for: tap.timestamp)) < 0.000001)
            try #require(movie.presentationTimes.count == 3)
            let repeatTime = movie.presentationTimes[1]
            let changeTime = movie.presentationTimes[2]
            try #require(event.t > repeatTime && event.t < changeTime)

            // A delayed picture can put the tap closer to the repeated frame.
            // Check the tap and both sides of the gap using the movie's sample times.
            let nearest = event.t - repeatTime <= changeTime - event.t ? 1 : 2
            let quarter = (changeTime - repeatTime) / 4
            for (time, expected) in [(event.t, nearest), (repeatTime + quarter, 1), (changeTime - quarter, 2)] {
                let result = try await RecordingInspector.extractFrame(videoURL: recording.url, at: time)
                #expect(result.i == expected)
                #expect(result.pts == movie.presentationTimes[expected])
                #expect(result.decodedPts == result.pts)
                #expect(result.changed == (expected == 2))
            }

            let collision = await #expect(throws: DeviceError.self) {
                try await recorder.startRecording(of: session, to: folder.appending(path: "On.mov"))
            }
            #expect(collision?.localizedDescription.contains("On.index.jsonl") == true)
        }
    }

    @Test("inputs before the first picture are kept, and a recording with no pictures leaves no sidecar")
    func lateFirstPicture() async throws {
        try await withTemporaryDirectory { folder in
            let recorder = SurfaceRecorder(options: { RecordingOptions(directory: folder, writeIndex: true) })
            let display = ScriptedDisplay(width: 64, height: 64, showsPictureAtStart: false)
            let session = StubSession(display: display)
            let empty = folder.appending(path: "Empty.mp4")
            try await recorder.startRecording(of: session, to: empty)
            await recorder.recordEvent(.init(kind: .key, action: "key", summary: "Wake"))
            await #expect(throws: DeviceError.self) { try await recorder.stopRecording(deviceID: session.device.id) }
            #expect(try FileManager.default.contentsOfDirectory(atPath: folder.path).isEmpty)

            let movie = folder.appending(path: "Late.mp4")
            try await recorder.startRecording(of: session, to: movie)
            await recorder.recordEvent(.init(kind: .key, action: "key", summary: "Wake"))
            try await Task.sleep(for: .milliseconds(30))
            display.show(blue: 80)
            try await Task.sleep(for: .milliseconds(80))
            try await recorder.stopRecording(deviceID: session.device.id)
            let index = try RecordingIndexReader.read(from: RecordingIndex.sidecarURL(for: movie))
            #expect(index.frames.map(\.pts) == [0])
            #expect(try #require(index.events.first).t < 0)
            #expect(index.footer?.frames == 1)
        }
    }
}

func indexHeader(for movie: URL, width: Int = 64, height: Int = 64) -> RecordingIndex.Header {
    .init(file: movie.lastPathComponent, fps: 4, codec: "h264", width: width, height: height, rotation: 0,
          clock: .init(wallMinusUptimeSec: 1000, originUptimeSec: 100))
}
