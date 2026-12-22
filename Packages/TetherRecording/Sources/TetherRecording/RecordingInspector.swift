import AVFoundation
import CoreGraphics
import CoreMedia
import Foundation
import TetherCore

public struct ExtractedFrameResult: Codable, Sendable, Equatable {
    public let i: Int
    public let pts: Double
    public let decodedPts: Double
    public let changed: Bool?
    public let path: String?
    public let width: Int
    public let height: Int
    /// Set when no output file was requested.
    public let png: Data?
}

public struct FrameDiffResult: Codable, Sendable, Equatable {
    public struct Bounds: Codable, Sendable, Equatable {
        public let x: Int
        public let y: Int
        public let w: Int
        public let h: Int
    }

    public let from: Double
    public let to: Double
    public let threshold: UInt8
    public let changedPixels: Int
    public let maxDelta: UInt8
    /// Pixel bounds in the upright image, with the origin at the top left.
    public let bbox: Bounds?
    public let path: String?
    public let width: Int
    public let height: Int
    public let png: Data?
}

public struct RecordingChangesResult: Codable, Sendable, Equatable {
    public struct Match: Codable, Sendable, Equatable {
        public let event: RecordingIndex.Event
        public let nextChange: RecordingIndex.Frame
    }

    public let changedFrames: [RecordingIndex.Frame]
    public let events: [Match]
    public let unmatchedEvents: [RecordingIndex.Event]
    /// The index has a footer and neither frames nor events were dropped from it.
    public let complete: Bool
    public let truncated: Bool
    public let eventsDropped: Int
}

public enum RecordingInspectionError: LocalizedError, Sendable {
    case invalidDuration
    case invalidTime(Double, duration: Double)
    case invalidRange
    case invalidNear
    case wrongIndex(String)
    case noVideoSamples
    case readingSamples
    case decodedWrongFrame(expected: Double, actual: Double)
    case differentImageSizes
    case imageRendering

    public var errorDescription: String? {
        switch self {
        case .invalidDuration: "The movie does not have a finite duration."
        case .invalidTime(let time, let duration): "Time \(time) is outside the movie's range of 0 to \(duration) seconds."
        case .invalidRange: "The time range must be finite and start at or before its end."
        case .invalidNear: "The event matching interval must be finite and nonnegative."
        case .wrongIndex(let file): "The recording index belongs to \(file)."
        case .noVideoSamples: "The movie contains no video samples."
        case .readingSamples: "The movie's video sample times could not be read."
        case .decodedWrongFrame(let expected, let actual): "Expected a picture at \(expected) seconds, but decoded \(actual) seconds."
        case .differentImageSizes: "The two pictures have different dimensions."
        case .imageRendering: "Could not render the video picture."
        }
    }
}

/// Inspects movies on disk with AVFoundation.
public enum RecordingInspector {
    /// Extracts the nearest sample. At the midpoint of two samples, the earlier one wins.
    public static func extractFrame(
        videoURL: URL, at seconds: Double, outputURL: URL? = nil, indexURL: URL? = nil
    ) async throws -> ExtractedFrameResult {
        let movie = try await Movie(videoURL)
        try validate(seconds, duration: movie.duration)
        let samples = try await movie.samples(indexURL: indexURL)
        let sample = nearest(to: seconds, in: samples)
        let (image, decodedTime) = try await decode(sample, using: movie.generator())
        let output = try save(image, to: outputURL)
        return ExtractedFrameResult(
            i: sample.i, pts: sample.pts, decodedPts: decodedTime.seconds, changed: sample.changed,
            path: output.path, width: image.width, height: image.height, png: output.png
        )
    }

    /// Compares upright, sRGB pixels. A pixel changes when any RGB channel differs by more
    /// than the threshold. The reported maximum covers every pixel.
    public static func diffFrames(
        videoURL: URL, from: Double, to: Double, threshold: UInt8 = 40,
        outputURL: URL? = nil, indexURL: URL? = nil
    ) async throws -> FrameDiffResult {
        try validateRange(from: from, to: to)
        let movie = try await Movie(videoURL)
        try validate(from, duration: movie.duration)
        try validate(to, duration: movie.duration)
        let samples = try await movie.samples(indexURL: indexURL)
        let earlier = nearest(to: from, in: samples)
        let later = nearest(to: to, in: samples)
        let generator = movie.generator()
        let (before, _) = try await decode(earlier, using: generator)
        let after: CGImage
        if earlier.i == later.i {
            after = before
        } else {
            (after, _) = try await decode(later, using: generator)
        }
        let diff = try RecordingFrameDiff(before: before, after: after, threshold: threshold)
        let output = try save(diff.image, to: outputURL)
        return FrameDiffResult(
            from: earlier.pts, to: later.pts, threshold: threshold, changedPixels: diff.changedPixels,
            maxDelta: diff.maxDelta, bbox: diff.bounds, path: output.path, width: after.width, height: after.height, png: output.png
        )
    }

    /// Lists changes and inputs with start times in the inclusive range. Matches each event to
    /// the first listed change at or after the input (or drag end), within `near` seconds.
    public static func listChanges(
        videoURL: URL, from: Double? = nil, to: Double? = nil, near: Double = 0.5, indexURL: URL? = nil
    ) throws -> RecordingChangesResult {
        try validateRange(from: from, to: to)
        guard near.isFinite, near >= 0 else { throw RecordingInspectionError.invalidNear }
        let index = try readIndex(videoURL: videoURL, indexURL: indexURL)
        let lower = from ?? -.infinity
        let upper = to ?? .infinity
        let frames = index.frames.filter { $0.changed && (lower...upper).contains($0.pts) }
        var matches: [RecordingChangesResult.Match] = []
        var unmatched: [RecordingIndex.Event] = []
        for event in index.events where (lower...upper).contains(event.t) {
            let end = event.tEnd ?? event.t
            let next = frames.lowerBound { $0.pts >= end }
            if next < frames.count, frames[next].pts - end <= near {
                matches.append(.init(event: event, nextChange: frames[next]))
            } else {
                unmatched.append(event)
            }
        }
        let truncated = index.footer?.truncated ?? false
        let eventsDropped = index.footer?.eventsDropped ?? 0
        return RecordingChangesResult(
            changedFrames: frames, events: matches, unmatchedEvents: unmatched,
            complete: index.footer != nil && !truncated && eventsDropped == 0,
            truncated: truncated, eventsDropped: eventsDropped
        )
    }

    private struct Sample {
        let i: Int
        let time: CMTime
        var index: RecordingIndex.Frame?

        var pts: Double { index?.pts ?? time.seconds }
        var changed: Bool? { index?.changed }
    }

    private struct Movie {
        let asset: AVURLAsset
        let duration: Double

        init(_ url: URL) async throws {
            let asset = AVURLAsset(url: url, options: [AVURLAssetPreferPreciseDurationAndTimingKey: true])
            self.asset = asset
            duration = try await asset.load(.duration).seconds
            guard duration.isFinite, duration >= 0 else { throw RecordingInspectionError.invalidDuration }
        }

        func samples(indexURL: URL?) async throws -> [Sample] {
            guard let track = try await asset.loadTracks(withMediaType: .video).first else {
                throw RecordingInspectionError.noVideoSamples
            }
            do {
                let index = try readIndex(videoURL: asset.url, indexURL: indexURL)
                if index.footer?.truncated == false, !index.frames.isEmpty {
                    let timescale = try await track.load(.naturalTimeScale)
                    return try index.frames.map { frame in
                        // The index stores seconds as a Double. Recover the original track tick
                        // before seeking, since 0.251341 * 1_000_000 falls just below 251341.
                        guard let tick = CMTimeValue(exactly: (frame.pts * Double(timescale)).rounded()) else {
                            throw RecordingInspectionError.readingSamples
                        }
                        return Sample(i: frame.i, time: CMTime(value: tick, timescale: timescale), index: frame)
                    }
                }
            } catch RecordingIndexError.missing {
                // Older movies can be inspected using the sample table.
            } catch RecordingInspectionError.wrongIndex where indexURL == nil {
                // Movies in different containers can share a stem.
            }
            let reader = try AVAssetReader(asset: asset)
            let output = AVAssetReaderTrackOutput(track: track, outputSettings: nil)
            output.alwaysCopiesSampleData = false
            guard reader.canAdd(output) else { throw RecordingInspectionError.readingSamples }
            reader.add(output)
            guard reader.startReading() else { throw reader.error ?? RecordingInspectionError.readingSamples }
            var times: [CMTime] = []
            while let sample = output.copyNextSampleBuffer() {
                try Task.checkCancellation()
                // The reader also yields empty markers at the start and end of the track.
                let time = sample.presentationTimeStamp
                if sample.numSamples > 0, time.isNumeric, time.seconds >= 0 {
                    times.append(time)
                }
            }
            guard reader.status == .completed else { throw reader.error ?? RecordingInspectionError.readingSamples }
            guard !times.isEmpty else { throw RecordingInspectionError.noVideoSamples }
            return times.sorted().enumerated().map { Sample(i: $0.offset, time: $0.element) }
        }

        func generator() -> AVAssetImageGenerator {
            let generator = AVAssetImageGenerator(asset: asset)
            generator.appliesPreferredTrackTransform = true
            generator.requestedTimeToleranceBefore = .zero
            generator.requestedTimeToleranceAfter = .zero
            return generator
        }
    }

    private static func readIndex(videoURL: URL, indexURL: URL?) throws -> RecordingIndex {
        let index = try RecordingIndexReader.read(from: indexURL ?? RecordingIndex.sidecarURL(for: videoURL))
        if indexURL == nil, index.header.file != videoURL.lastPathComponent {
            throw RecordingInspectionError.wrongIndex(index.header.file)
        }
        return index
    }

    private static func validate(_ time: Double, duration: Double) throws {
        guard time.isFinite, (0...duration).contains(time) else {
            throw RecordingInspectionError.invalidTime(time, duration: duration)
        }
    }

    private static func validateRange(from: Double?, to: Double?) throws {
        guard from?.isFinite ?? true, to?.isFinite ?? true, (from ?? -.infinity) <= (to ?? .infinity) else {
            throw RecordingInspectionError.invalidRange
        }
    }

    private static func nearest(to seconds: Double, in samples: [Sample]) -> Sample {
        let next = samples.lowerBound { $0.pts >= seconds }
        if next == samples.startIndex { return samples[next] }
        if next == samples.endIndex { return samples[next - 1] }
        let before = samples[next - 1]
        let after = samples[next]
        return seconds - before.pts <= after.pts - seconds ? before : after
    }

    private static func decode(_ sample: Sample, using generator: AVAssetImageGenerator) async throws -> (CGImage, CMTime) {
        let (image, actual) = try await generator.image(at: sample.time)
        guard CMTimeCompare(sample.time, actual) == 0, sample.pts == actual.seconds else {
            throw RecordingInspectionError.decodedWrongFrame(expected: sample.pts, actual: actual.seconds)
        }
        return (image, actual)
    }

    private static func save(_ image: CGImage, to url: URL?) throws -> (path: String?, png: Data?) {
        let png = try Screenshot(image: image, scale: 1).encoded(.png)
        guard let url else { return (nil, png) }
        try png.write(to: url, options: .withoutOverwriting)
        return (url.path, nil)
    }
}
