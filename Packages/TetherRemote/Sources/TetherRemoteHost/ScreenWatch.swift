#if os(macOS)
import CoreGraphics
import Foundation
import TetherCore
import TetherRemoteKit

/// Where a `StreamPipeline` sends its stream: a client's connection, or a `ScreenReceiver`.
protocol StreamOutput: Sendable {
    /// Bytes taken that have not left yet, for an encoder that slows down.
    var queuedBytes: Int { get }
    func send(_ message: HostMessage)
}

extension HostLink: StreamOutput {}

/// How the pictures of a watched screen look from here on.
public struct ScreenFormat: Sendable, Equatable {
    /// The picture as sent, in pixels.
    public let pixelWidth: Int
    public let pixelHeight: Int
    /// The screen's own size, and its pixels in one point.
    public let pointSize: CGSize
    public let scale: Double
    public let orientation: DeviceOrientation
}

/// Why a watched screen sends no more pictures.
public enum ScreenEnding: Sendable, Equatable {
    /// The device does not run.
    case notBooted
    /// The Mac's owner lets nobody watch its devices.
    case watchingOff
    /// The screen went away, as when the device restarts, or could not be encoded.
    case lost
}

/// What takes the pictures of a watched screen. It is called from several threads, one call at a
/// time for the pictures, and no call may wait.
public protocol ScreenReceiver: Sendable {
    /// Comes before the first picture, and again before the first one that looks different.
    func format(_ format: ScreenFormat)
    func turned(to orientation: DeviceOrientation)
    /// One picture: H.264 in Annex B form, a key picture with its parameter sets first, or a JPEG
    /// file. `micros` is a clock that only runs forward.
    func picture(_ data: Data, keyframe: Bool, micros: UInt64)
    /// The first call counts, and nothing after it does.
    func ended(_ ending: ScreenEnding)
    /// The bytes that wait for the reader.
    var queuedBytes: Int { get }
}

/// The pictures of one device on their way to a `ScreenReceiver`, until `stop()`.
public final class ScreenWatch: Sendable {
    /// The longest side of a picture unless this Mac's settings ask for less: what a browser gets
    /// over a fleet hub on the same network.
    static let longSide = 1280

    private let keyframes: AsyncStream<Void>.Continuation
    private let task: Task<Void, Never>

    fileprivate init(show: @escaping @Sendable (_ keyframes: AsyncStream<Void>) async -> Void) {
        // Requests that wait together are one.
        let (requests, continuation) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
        keyframes = continuation
        task = Task { await show(requests) }
    }

    deinit { stop() }

    /// The next picture is to be a key picture. Answers at once.
    public func requestKeyframe() { keyframes.yield() }

    /// No more pictures are wanted. Answers at once.
    public func stop() {
        task.cancel()
        keyframes.finish()
    }
}

extension RemoteControlServer {
    /// Sends the screen of `device`, as `registry` knows it, to `receiver`, with the encoder, the
    /// limits and the back-pressure of a browser's stream over a fleet hub: H.264, or JPEG pictures
    /// at `jpegFPS` a second. Answers at once; whatever goes wrong ends the receiver.
    ///
    /// The caller decides who may watch. This only keeps what holds for everyone: a Mac that
    /// allows no live view sends none.
    public func watchScreen(
        of device: DeviceID, in registry: DeviceRegistry, jpegFPS: Int? = nil, receiver: any ScreenReceiver
    ) -> ScreenWatch {
        let allowed = allowsLiveView
        let settings = browserVideo.forFleet()
        let statisticsLog = logsStreamStatistics ? log : nil
        let liveCounts = self.liveCounts
        return ScreenWatch { keyframes in
            guard allowed else { return receiver.ended(.watchingOff) }
            // Listened to before the session is asked for, so that no closing of it is missed.
            let closings = registry.sessionClosings()
            guard let session = try? await registry.session(for: device), let display = session.display,
                  let isCurrent = await registry.registrationCheck(for: session)
            else {
                if !Task.isCancelled { receiver.ended(.notBooted) }
                return
            }
            let output = ScreenOutput(receiver: receiver, sendsJPEG: jpegFPS != nil) { session.display?.info.scale ?? display.info.scale }
            let pipeline = StreamPipeline(
                streamID: 0, deviceID: device.rawValue, session: session, display: display, link: output,
                maxFPS: jpegFPS ?? 60, maxLongSide: ScreenWatch.longSide,
                preferredCodec: jpegFPS == nil ? .h264 : .mjpeg, allowsMjpeg: jpegFPS != nil,
                videoSettings: settings, statisticsLog: statisticsLog, liveCounts: liveCounts
            )
            if let format = try? await pipeline.prepare(), isCurrent(), !Task.isCancelled {
                output.send(.streamFormat(format))
                await pipeline.run()
                await withTaskGroup(of: Void.self) { group in
                    group.addTask {
                        for await closed in closings where closed == device && !isCurrent() { return }
                    }
                    group.addTask {
                        for await _ in keyframes { await pipeline.requestKeyframe() }
                    }
                    _ = await group.next()
                    group.cancelAll()
                }
            }
            await pipeline.stop()
            if !Task.isCancelled { receiver.ended(.lost) }
        }
    }
}

/// Turns the messages of a stream into what a `ScreenReceiver` takes.
private struct ScreenOutput: StreamOutput {
    let receiver: any ScreenReceiver
    let sendsJPEG: Bool
    let scale: @Sendable () -> Double

    var queuedBytes: Int { receiver.queuedBytes }

    func send(_ message: HostMessage) {
        switch message {
        case .streamFormat(let info):
            receiver.format(ScreenFormat(
                pixelWidth: Int(info.width), pixelHeight: Int(info.height),
                pointSize: CGSize(width: Double(info.pointWidth), height: Double(info.pointHeight)),
                scale: scale(), orientation: info.orientation.deviceOrientation
            ))
        case .orientationChanged(_, let orientation):
            receiver.turned(to: orientation.deviceOrientation)
        case .videoFrame(let frame):
            guard let data = sendsJPEG ? frame.data : AnnexB.picture(of: frame) else { return }
            receiver.picture(data, keyframe: frame.keyframe, micros: frame.captureTimeUs)
        case .streamEnded:
            receiver.ended(.lost)
        default:
            break
        }
    }
}

/// H.264 as a file or a pipe has it: every part after a start code, the parameter sets first.
enum AnnexB {
    private static let startCode: [UInt8] = [0, 0, 0, 1]

    /// The picture with a start code in place of the length before each of its parts; nil when the
    /// lengths do not add up.
    static func picture(of frame: VideoFrame) -> Data? {
        var picture = Data(capacity: frame.data.count + frame.parameterSets.reduce(0) { $0 + $1.count + startCode.count })
        for set in frame.parameterSets {
            picture.append(contentsOf: startCode)
            picture.append(set)
        }
        var rest = frame.data[...]
        while !rest.isEmpty {
            guard rest.count >= 4 else { return nil }
            let length = rest.prefix(4).reduce(0) { $0 << 8 | Int($1) }
            rest = rest.dropFirst(4)
            guard length <= rest.count else { return nil }
            picture.append(contentsOf: startCode)
            picture.append(rest.prefix(length))
            rest = rest.dropFirst(length)
        }
        return picture
    }
}
#endif
