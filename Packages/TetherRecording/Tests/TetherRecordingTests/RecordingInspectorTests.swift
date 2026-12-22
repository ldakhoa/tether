import AVFoundation
import CoreVideo
import Foundation
import ImageIO
import Testing

@testable import TetherRecording

@Suite("Offline recording inspection", .serialized)
struct RecordingInspectorTests {
    @Test("extracts the closest exact sample with or without a complete sidecar")
    func extractFrame() async throws {
        try await withTemporaryDirectory { folder in
            let movie = try await makeInspectionMovie(in: folder)
            let missing = #expect(throws: RecordingIndexError.self) { try RecordingInspector.listChanges(videoURL: movie) }
            #expect(missing?.localizedDescription.contains("missing") == true)

            let fallback = try await RecordingInspector.extractFrame(videoURL: movie, at: 0.5)
            #expect(fallback.i == 1)
            #expect(fallback.pts == 0.25 && fallback.decodedPts == 0.25)
            #expect(fallback.changed == nil)
            let image = try decodeTestImage(#require(fallback.png))
            #expect(image.width == 64 && image.height == 48)

            try writeInspectionIndex(for: movie)
            let output = folder.appending(path: "extract.png")
            let indexed = try await RecordingInspector.extractFrame(videoURL: movie, at: 0.51, outputURL: output)
            #expect(indexed.i == 2)
            #expect(indexed.pts == 0.75 && indexed.decodedPts == 0.75)
            #expect(indexed.changed == true && indexed.path == output.path && indexed.png == nil)
            let pixel = try decodeTestImage(Data(contentsOf: output)).pixel(x: 30, y: 18)
            #expect(pixel.red > 200 && pixel.green > 200 && pixel.blue > 200)

            let end = try await RecordingInspector.extractFrame(videoURL: movie, at: 1.25)
            #expect(end.i == 3 && end.pts == 7.0 / 6 && end.changed == false)
            await #expect(throws: RecordingInspectionError.self) {
                try await RecordingInspector.extractFrame(videoURL: movie, at: 1.26)
            }
            await #expect(throws: RecordingInspectionError.self) {
                try await RecordingInspector.extractFrame(videoURL: movie, at: .nan)
            }

            try FileManager.default.removeItem(at: RecordingIndex.sidecarURL(for: movie))
            try writeInspectionIndex(for: movie, frameLimit: 1)
            let truncated = try await RecordingInspector.extractFrame(videoURL: movie, at: 0.75)
            #expect(truncated.i == 2 && truncated.pts == 0.75 && truncated.changed == nil)
            let changes = try RecordingInspector.listChanges(videoURL: movie)
            #expect(changes.truncated && !changes.complete)
        }
    }

    @Test("a microsecond timestamp in the index seeks to the exact movie sample")
    func indexedMicroseconds() async throws {
        try await withTemporaryDirectory { folder in
            let movie = try await makeInspectionMovie(in: folder, ticks: [0, 100_000, 251_341], timescale: 1_000_000)
            let times = try await inspectMovie(at: movie).presentationTimes
            try #require(times == [0, 0.1, 0.251341])
            try writeInspectionIndex(for: movie, times: times)

            let frame = try await RecordingInspector.extractFrame(videoURL: movie, at: times[2])
            #expect(frame.i == 2 && frame.changed == true)
            #expect(frame.pts == times[2] && frame.decodedPts == times[2])
            let diff = try await RecordingInspector.diffFrames(videoURL: movie, from: times[1], to: times[2])
            #expect(diff.changedPixels == 256)

            // A timestamp between ticks must still fail exact-frame verification.
            try FileManager.default.removeItem(at: RecordingIndex.sidecarURL(for: movie))
            try writeInspectionIndex(for: movie, times: [0, 0.1, 0.2513414])
            await #expect(throws: RecordingInspectionError.self) {
                try await RecordingInspector.extractFrame(videoURL: movie, at: 0.2513414)
            }
        }
    }

    @Test("diff computes RGB changes and a tight top-left bounding box, and paints the PNG")
    func diffFrames() async throws {
        try await withTemporaryDirectory { folder in
            let movie = try await makeInspectionMovie(in: folder)
            let output = folder.appending(path: "diff.png")
            let diff = try await RecordingInspector.diffFrames(videoURL: movie, from: 0.26, to: 0.75, outputURL: output)
            #expect(diff.from == 0.25 && diff.to == 0.75)
            #expect(diff.changedPixels == 256)
            #expect(diff.maxDelta > 190)
            #expect(diff.bbox == .init(x: 24, y: 12, w: 16, h: 16))
            #expect(diff.path == output.path && diff.png == nil)
            let image = try decodeTestImage(Data(contentsOf: output))
            #expect(image.pixel(x: 30, y: 18).isClose(to: Pixel(red: 255, green: 0, blue: 255), tolerance: 2))
            #expect(image.pixel(x: 23, y: 11).isClose(to: Pixel(red: 255, green: 255, blue: 0), tolerance: 2))
            #expect(image.pixel(x: 2, y: 2).red < 15)

            let identical = try await RecordingInspector.diffFrames(videoURL: movie, from: 0, to: 0.24)
            #expect(identical.changedPixels == 0 && identical.maxDelta < 5 && identical.bbox == nil)
            #expect(identical.png != nil)
            let highThreshold = try await RecordingInspector.diffFrames(videoURL: movie, from: 0, to: 1.2, threshold: 255)
            #expect(highThreshold.changedPixels == 0 && highThreshold.maxDelta > 190 && highThreshold.bbox == nil)
            await #expect(throws: RecordingInspectionError.self) {
                try await RecordingInspector.diffFrames(videoURL: movie, from: 1, to: 0)
            }
        }
    }

    @Test("matches sidecar events after their arrival or drag end without opening the movie")
    func listChanges() async throws {
        try await withTemporaryDirectory { folder in
            let movie = folder.appending(path: "Movie.mp4")
            try writeInspectionIndex(for: movie)
            #expect(!FileManager.default.fileExists(atPath: movie.path))
            let changes = try RecordingInspector.listChanges(videoURL: movie, near: 0.35)
            #expect(changes.changedFrames.map(\.i) == [0, 2])
            #expect(changes.events.map(\.event.action) == ["tap", "drag"])
            #expect(changes.events.map(\.nextChange.i) == [2, 2])
            #expect(changes.unmatchedEvents.map(\.action) == ["late"])
            #expect(changes.complete && !changes.truncated && changes.eventsDropped == 0)

            let window = try RecordingInspector.listChanges(videoURL: movie, from: 0.25, to: 0.74, near: 0.35)
            #expect(window.changedFrames.isEmpty && window.events.isEmpty)
            #expect(window.unmatchedEvents.map(\.action) == ["tap"])

            let custom = folder.appending(path: "timeline.jsonl")
            try FileManager.default.moveItem(at: RecordingIndex.sidecarURL(for: movie), to: custom)
            let explicit = try RecordingInspector.listChanges(videoURL: movie, near: 0.125, indexURL: custom)
            #expect(explicit.events.map(\.event.action) == ["drag"])
            #expect(explicit.unmatchedEvents.map(\.action) == ["tap", "late"])
            #expect(throws: RecordingInspectionError.self) { try RecordingInspector.listChanges(videoURL: movie, near: -.infinity) }
        }
    }
}

func decodeTestImage(_ data: Data) throws -> UprightImage {
    let source = try #require(CGImageSourceCreateWithData(data as CFData, nil))
    let image = try #require(CGImageSourceCreateImageAtIndex(source, 0, nil))
    return try UprightImage(image)
}

func writeInspectionIndex(
    for movie: URL, frameLimit: Int = RecordingIndexWriter.frameLimit, times: [Double] = [0, 0.25, 0.75, 7.0 / 6]
) throws {
    let writer = try RecordingIndexWriter(videoURL: movie, frameLimit: frameLimit)
    try writer.begin(indexHeader(for: movie, height: 48))
    for (i, time) in times.enumerated() {
        try writer.appendFrame(pts: time, uptime: 100 + time, changed: i.isMultiple(of: 2))
    }
    try writer.recordEvent(.init(timestamp: Date(timeIntervalSince1970: 1100.5), kind: .tap, action: "tap", summary: "Tap"))
    try writer.recordEvent(.init(
        timestamp: Date(timeIntervalSince1970: 1100.125), kind: .drag, action: "drag", summary: "Drag",
        endTimestamp: Date(timeIntervalSince1970: 1100.625)
    ))
    try writer.recordEvent(.init(timestamp: Date(timeIntervalSince1970: 1100.875), kind: .tap, action: "late", summary: "Late tap"))
    try writer.finish(durationSec: 1.25)
}

func makeInspectionMovie(
    in folder: URL, ticks: [Int64] = [0, 3, 9, 14], timescale: CMTimeScale? = nil
) async throws -> URL {
    let url = folder.appending(path: "Movie.mp4")
    let writer = try AVAssetWriter(outputURL: url, fileType: .mp4)
    let input = AVAssetWriterInput(mediaType: .video, outputSettings: [
        AVVideoCodecKey: AVVideoCodecType.h264, AVVideoWidthKey: 64, AVVideoHeightKey: 48,
        AVVideoCompressionPropertiesKey: [AVVideoAllowFrameReorderingKey: false, AVVideoAverageBitRateKey: 1_000_000],
    ])
    if let timescale {
        input.mediaTimeScale = timescale
        writer.movieTimeScale = timescale
    }
    let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: nil)
    writer.add(input)
    try #require(writer.startWriting())
    writer.startSession(atSourceTime: .zero)
    for (i, tick) in ticks.enumerated() {
        let buffer = try inspectionPixels(square: i >= 2)
        for _ in 0..<100 {
            if input.isReadyForMoreMediaData { break }
            try await Task.sleep(for: .milliseconds(10))
        }
        try #require(adaptor.append(buffer, withPresentationTime: CMTime(value: tick, timescale: timescale ?? 12)))
    }
    input.markAsFinished()
    writer.endSession(atSourceTime: CMTime(value: 5, timescale: 4))
    await withCheckedContinuation { continuation in
        writer.finishWriting { continuation.resume() }
    }
    try #require(writer.status == .completed)
    return url
}

private func inspectionPixels(square: Bool) throws -> CVPixelBuffer {
    var pixels: CVPixelBuffer?
    try #require(CVPixelBufferCreate(nil, 64, 48, kCVPixelFormatType_32BGRA, nil, &pixels) == kCVReturnSuccess)
    let buffer = try #require(pixels)
    CVPixelBufferLockBaseAddress(buffer, [])
    defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
    let base = try #require(CVPixelBufferGetBaseAddress(buffer))
    for y in 0..<48 {
        let row = (base + y * CVPixelBufferGetBytesPerRow(buffer)).assumingMemoryBound(to: UInt8.self)
        for x in 0..<64 {
            let value: UInt8 = square && (24..<40).contains(x) && (12..<28).contains(y) ? 232 : 24
            row[x * 4] = value
            row[x * 4 + 1] = value
            row[x * 4 + 2] = value
            row[x * 4 + 3] = 255
        }
    }
    return buffer
}
