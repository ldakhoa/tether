import AVFoundation
import CoreVideo
import Foundation
import Synchronization
import TetherRemoteHost

/// The demo host's screen recordings: `start_recording` notes the time, and `stop_recording`
/// writes a short made-up movie (coloured frames, no device behind it) into a folder of its own in
/// the temporary folder, and answers as the core answers a browser: the sentence and the file,
/// which the host hands to the browser that made the recording.
final class DemoRecording: Sendable {
    /// Device id to when its recording started.
    private let started = Mutex<[String: Date]>([:])
    let folder = FileManager.default.temporaryDirectory.appending(path: "TetherDemoRecordings-\(ProcessInfo.processInfo.processIdentifier)", directoryHint: .isDirectory)

    static let size = (width: 390, height: 844)
    static let framesPerSecond: Int32 = 15
    /// The longest made-up movie, whatever the recording's length.
    static let maxSeconds = 10.0

    func start(deviceID: String, deviceName: String) -> RemoteToolOutput {
        let fresh = started.withLock { started -> Bool in
            guard started[deviceID] == nil else { return false }
            started[deviceID] = Date()
            return true
        }
        return fresh ? RemoteToolOutput(text: "Recording \(deviceName).") : RemoteToolOutput(text: "\(deviceName) is already recording.", isError: true)
    }

    func stop(deviceID: String, deviceName: String) async -> RemoteToolOutput {
        guard let start = started.withLock({ $0.removeValue(forKey: deviceID) }) else {
            return RemoteToolOutput(text: "\(deviceName) is not recording.", isError: true)
        }
        let seconds = min(max(Date().timeIntervalSince(start), 1), Self.maxSeconds)
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd 'at' HH.mm.ss"
        let name = deviceName.replacingOccurrences(of: "/", with: " ")
        let file = folder.appending(path: "\(name) \(formatter.string(from: Date())).mp4", directoryHint: .notDirectory)
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try await Self.writeMovie(to: file, seconds: seconds)
        } catch {
            return RemoteToolOutput(text: "stop_recording: the demo could not write its movie: \(error.localizedDescription)", isError: true)
        }
        let answer: [String: String] = ["message": "Saved the recording of \(deviceName).", "file": file.path]
        let data = (try? JSONSerialization.data(withJSONObject: answer, options: [.sortedKeys, .withoutEscapingSlashes])) ?? Data()
        return RemoteToolOutput(text: String(decoding: data, as: UTF8.self))
    }

    /// Removes the movies this run wrote.
    func removeMovies() {
        try? FileManager.default.removeItem(at: folder)
    }

    /// An H.264 movie of `seconds`, its colour turning through the hues.
    static func writeMovie(to file: URL, seconds: Double) async throws {
        let writer = try AVAssetWriter(outputURL: file, fileType: .mp4)
        let input = AVAssetWriterInput(mediaType: .video, outputSettings: [
            AVVideoCodecKey: AVVideoCodecType.h264,
            AVVideoWidthKey: size.width,
            AVVideoHeightKey: size.height,
        ])
        input.expectsMediaDataInRealTime = false
        let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
            kCVPixelBufferWidthKey as String: size.width,
            kCVPixelBufferHeightKey as String: size.height,
        ])
        writer.add(input)
        guard writer.startWriting() else { throw writer.error ?? CocoaError(.fileWriteUnknown) }
        writer.startSession(atSourceTime: .zero)
        let frames = Int(seconds * Double(framesPerSecond))
        for index in 0...frames {
            while !input.isReadyForMoreMediaData { try await Task.sleep(for: .milliseconds(5)) }
            guard let pool = adaptor.pixelBufferPool else { throw writer.error ?? CocoaError(.fileWriteUnknown) }
            var buffer: CVPixelBuffer?
            CVPixelBufferPoolCreatePixelBuffer(nil, pool, &buffer)
            guard let buffer else { throw CocoaError(.fileWriteUnknown) }
            fill(buffer, hue: Double(index) / Double(max(frames, 1)))
            adaptor.append(buffer, withPresentationTime: CMTime(value: CMTimeValue(index), timescale: framesPerSecond))
        }
        input.markAsFinished()
        await writer.finishWriting()
        if writer.status != .completed { throw writer.error ?? CocoaError(.fileWriteUnknown) }
    }

    private static func fill(_ buffer: CVPixelBuffer, hue: Double) {
        CVPixelBufferLockBaseAddress(buffer, [])
        defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
        guard let base = CVPixelBufferGetBaseAddress(buffer) else { return }
        let rowBytes = CVPixelBufferGetBytesPerRow(buffer)
        let height = CVPixelBufferGetHeight(buffer)
        let width = CVPixelBufferGetWidth(buffer)
        // A hue from red round to red, at full saturation, and a band that moves down the screen.
        func channel(_ offset: Double) -> UInt8 {
            let value = abs((hue * 6 + offset).truncatingRemainder(dividingBy: 6) - 3) - 1
            return UInt8(max(0, min(1, value)) * 220 + 20)
        }
        let (red, green, blue) = (channel(0), channel(4), channel(2))
        let band = Int(hue * Double(height - 40))
        for y in 0..<height {
            let row = base.advanced(by: y * rowBytes).assumingMemoryBound(to: UInt8.self)
            let light = (band..<(band + 40)).contains(y)
            for x in 0..<width {
                row[x * 4] = light ? 255 : blue
                row[x * 4 + 1] = light ? 255 : green
                row[x * 4 + 2] = light ? 255 : red
                row[x * 4 + 3] = 255
            }
        }
    }
}
