import CoreDevice
import CoreDeviceClientSupport
import Foundation
import ImageIO
import ObjectiveC
import zlib

@main struct Preview {
    static func shortTermReferences(_ offer: Data) -> Data {
        let key = "avcMediaStreamNegotiatorMediaBlob"
        guard var settings = try? PropertyListSerialization.propertyList(from: offer, format: nil) as? [String: Any],
              let blob = settings[key] as? Data else { return offer }
        var bytes = [UInt8](repeating: 0, count: 16384)
        var size = uLong(bytes.count)
        let result = blob.withUnsafeBytes { buffer in
            uncompress(&bytes, &size, buffer.bindMemory(to: UInt8.self).baseAddress, uLong(buffer.count))
        }
        guard result == Z_OK, size > 14, bytes.starts(with: [8, 1, 16, 1, 42]) else { return offer }
        var videoEnd = 6 + Int(bytes[5] & 127)
        if bytes[5] >= 128 {
            guard bytes[6] < 128 else { return offer }
            videoEnd += 1 + (Int(bytes[6]) << 7)
        }
        let referenceSettings: [UInt8] = [0x38, 1, 0x40, 0xff, 1, 0x60, 1]
        guard videoEnd <= size, videoEnd >= 7 + referenceSettings.count,
              bytes[..<videoEnd].suffix(referenceSettings.count).elementsEqual(referenceSettings) else { return offer }
        bytes[videoEnd - referenceSettings.count + 1] = 0
        var length = compressBound(size)
        var encoded = [UInt8](repeating: 0, count: Int(length))
        guard compress2(&encoded, &length, bytes, size, Z_BEST_COMPRESSION) == Z_OK else { return offer }
        settings[key] = Data(encoded.prefix(Int(length)))
        return (try? PropertyListSerialization.data(fromPropertyList: settings, format: .binary, options: 0)) ?? offer
    }

    /// The profiles a stream can ask for, by the name Tether uses for them.
    static let modes = ["standard": 5, "remote-desktop": 7]

    /// An offer for `mode`. The standard profile's comes from CoreDevice, as Xcode makes it; the
    /// Remote Desktop profile's from AVConference's negotiator, which CoreDevice uses underneath.
    static func offer(mode: Int, features: UInt64, options: [String: Any]) throws -> Data {
        guard mode != 5 else {
            return shortTermReferences(try VideoStreamOfferNegotiator().getOffer(supportedFeatures: features, options: options))
        }
        guard dlopen("/System/Library/PrivateFrameworks/AVConference.framework/AVConference", RTLD_NOW) != nil,
              let negotiator = NSClassFromString("AVCMediaStreamNegotiator") as? NSObject.Type else { throw StreamError("no negotiator") }
        typealias Initializer = @convention(c) (AnyObject, Selector, Int64, NSDictionary, UnsafeMutablePointer<NSError?>?) -> Unmanaged<AnyObject>?
        let selector = NSSelectorFromString("initWithMode:options:error:")
        guard let method = class_getInstanceMethod(negotiator, selector),
              let allocated = (negotiator as AnyObject).perform(NSSelectorFromString("alloc"))?.takeUnretainedValue() else {
            throw StreamError("no negotiator")
        }
        let initialize = unsafeBitCast(method_getImplementation(method), to: Initializer.self)
        var error: NSError?
        guard let made = initialize(allocated, selector, Int64(mode), options as NSDictionary, &error)?.takeUnretainedValue(),
              let offer = made.value(forKey: "offer") as? Data else {
            throw StreamError(error?.localizedDescription ?? "mode \(mode) refused")
        }
        return offer
    }

    struct StreamError: Error {
        let message: String
        init(_ message: String) { self.message = message }
    }

    /// The state of the device's stream server, with the streams it runs when it names them all.
    static func state(_ device: RemoteDevice) async throws -> StreamLedger.ServerState {
        let status = try await device.mediaStreamServerStatus
        let streams = status.sessions?.map { $0.connection?.streamConfig.RemoteSSRC }
        return .init(running: status.running, streams: streams.flatMap { $0.contains(nil) ? nil : $0.compactMap { $0 } })
    }

    /// Stops what earlier helpers left running, and says what the server is doing then.
    static func reclaim(_ device: RemoteDevice, ledger: StreamLedger?) async throws -> (state: StreamLedger.ServerState, stopped: [UInt32]) {
        guard let ledger else { return (try await state(device), []) }
        return try await ledger.reclaim(status: { try await state(device) }, stop: { identifiers in
            try await device.stopMediaStream(with: .init(stopAll: false, identifiers: identifiers)).stoppedStreams ?? []
        })
    }

    static func printLine(_ object: [String: Any]) {
        guard let data = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]) else { return }
        _ = try? FileHandle.standardOutput.write(contentsOf: data + Data("\n".utf8))
    }

    static func fourCharacters(_ code: UInt32) -> String {
        String(decoding: [24, 16, 8, 0].map { UInt8(truncatingIfNeeded: code >> $0) }, as: UTF8.self)
    }

    /// What the device agreed to, in the shape `DeviceStreamAnswer` (TetherPhysical) reads.
    static func answer(_ config: DeviceMediaStream.MediaStreamConfig) -> [String: Any] {
        let features = config.TxCodecFeatureListString.isEmpty ? config.RxCodecFeatureListString : config.TxCodecFeatureListString
        var answer: [String: Any] = [
            "port": config.SourcePort, "sender": config.LocalSSRC, "receiver": config.RemoteSSRC,
            "mode": config.VideoStreamMode, "tiles": config.TilesPerFrame, "features": features,
            "pixelFormat": fourCharacters(config.PixelFormat), "framesPerSecond": config.Framerate,
            "minimumBitrate": config.TXMinBitrate, "maximumBitrate": config.TXMaxBitrate,
        ]
        if config.CustomWidth > 0, config.CustomHeight > 0 {
            answer["width"] = config.CustomWidth
            answer["height"] = config.CustomHeight
        }
        let details: [String: Any] = [
            "destinationPort": config.DestPort, "videoResolution": config.VideoResolution,
            "accessNetworkType": config.AccessNetworkType, "transportProtocolType": config.TransportProtocolType,
            "receiveMinimumBitrate": config.RXMinBitrate, "receiveMaximumBitrate": config.RXMaxBitrate,
            "receiveFeatures": config.RxCodecFeatureListString, "sendFeatures": config.TxCodecFeatureListString,
            "displayID": config.DisplayID, "keyFrameInterval": config.KeyFrameInterval, "recommendedMTU": config.RecommendedMTU,
            "hdrMode": config.HDRMode, "rtcpSendInterval": config.RTCPSendInterval,
            "rtcpTimeout": config.RTCPTimeoutEnabled ? config.RTCPTimeoutInterval : 0,
            "rateAdaptation": config.RateAdaptationEnabled, "longTermReferences": config.IsltrpEnabled,
        ]
        answer["details"] = details.mapValues { String(describing: $0) }
        return answer
    }

    /// Starts a stream of display `display` to `address`:`port`, prints the answer as one JSON
    /// line, and stops the stream when `stop` was asked for or the stream server ended it itself.
    /// Asked to stop while the stream is starting, it lets the start finish first: only then does
    /// the stream have an identifier to stop it by. Exit status 2: the device's stream server is
    /// busy with someone else's stream; 3: the device refused the stream (the reason is printed as
    /// {"error": …}).
    static func stream(_ device: RemoteDevice, display: Int, address: String, port: UInt16, mode: Int, accessNetwork: Int,
                       ledger: StreamLedger?, until stop: StopRequest) async throws -> Int32 {
        guard !stop.isMade else { return 0 }
        guard try await !reclaim(device, ledger: ledger).state.running else {
            printLine(["error": "The device is already streaming its screen to another viewer.", "busy": true])
            return 2
        }
        let options: [String: Any] = [
            "AVCMediaStreamNegotiatorAccessNetworkType": accessNetwork, "AVCMediaStreamNegotiatorTransportProtocolType": 2,
            "CoreDeviceVideoDisplayMode": "DisplayByID", "VideoStreamForDisplayID": display,
            "avcMediaStreamOptionClientSessionID": UUID()
        ]
        let features: UInt64 = 140
        let started: DeviceMediaStream.StartResponse
        do {
            let offer = try Self.offer(mode: mode, features: features, options: options)
            guard !stop.isMade else { return 0 }
            started = try await device.startMediaStream(with: .init(
                timeout: 6, type: .video, direction: .output, negotiatorOffer: offer, clientSupportedFeatures: features,
                receiverIP: address, receiverPort: port, options: options.compactMapValues { CodableValue($0) }
            ))
        } catch {
            printLine(["error": (error as? StreamError)?.message ?? String(describing: error), "mode": mode])
            return 3
        }
        let config = started.connection.streamConfig
        let identifier = config.RemoteSSRC
        let entry = ledger?.claim(identifier)
        printLine(answer(config))
        // The stream server ends streams on its own too (an RTCP timeout, the screen locking).
        let watcher = Task {
            while !stop.isMade {
                try? await Task.sleep(for: .seconds(2))
                guard let state = try? await state(device) else { continue }
                if !state.mayRun(identifier) { stop.make() }
            }
        }
        await stop.wait()
        watcher.cancel()
        await StreamLedger.end(identifier, entry: entry, status: { try await state(device) }, stop: { identifiers in
            try await device.stopMediaStream(with: .init(stopAll: false, identifiers: identifiers)).stoppedStreams ?? []
        })
        return 0
    }

    /// The request to stop a stream. It is made when standard input closes, which whoever started
    /// the helper holds open for as long as it wants the stream (the pipe closes however that
    /// process ends), or by SIGTERM, SIGINT or SIGHUP. From then on the process has `patience`
    /// seconds: a dead connection to the device can hold up every call to it, and the stream's
    /// entry in the ledger lets the next helper stop it.
    final class StopRequest: @unchecked Sendable {
        static let patience = 15.0
        private let lock = NSLock()
        private var made = false
        private var waiting: CheckedContinuation<Void, Never>?
        private var sources: [any DispatchSourceSignal] = []

        /// Listens from now on.
        init() {
            Thread {
                while readLine() != nil {}
                self.make()
            }.start()
            for number in [SIGTERM, SIGINT, SIGHUP] {
                signal(number, SIG_IGN)
                let source = DispatchSource.makeSignalSource(signal: number, queue: .global())
                source.setEventHandler { self.make() }
                source.resume()
                sources.append(source)
            }
        }

        var isMade: Bool { lock.withLock { made } }

        func make() {
            let (first, waiter) = lock.withLock { () -> (Bool, CheckedContinuation<Void, Never>?) in
                defer {
                    made = true
                    waiting = nil
                }
                return (!made, waiting)
            }
            guard first else { return }
            // A thread of its own: the ones that run tasks may all be stuck.
            Thread {
                Thread.sleep(forTimeInterval: Self.patience)
                _exit(4)
            }.start()
            waiter?.resume()
        }

        func wait() async {
            await withCheckedContinuation { continuation in
                let already = lock.withLock { () -> Bool in
                    if !made { waiting = continuation }
                    return made
                }
                if already { continuation.resume() }
            }
        }
    }

    static func support(_ device: RemoteDevice) async throws {
        let info = try await device.mediaStreamSupportInfo.device
        printLine([
            "supportedFeatures": info.supportedFeatures, "description": info.supportedFeaturesDescription,
            "avcFrameworkVersion": info.avcFrameworkVersion ?? "", "coreDeviceVersion": info.coreDeviceVersion ?? "",
        ])
    }

    static func stop(_ device: RemoteDevice, ledger: StreamLedger?) async throws {
        printLine(["stopped": try await reclaim(device, ledger: ledger).stopped])
    }

    /// Usage:
    ///   tether-panel-preview <device> <display-unique-id>      JPEG screenshot of one display
    ///   tether-panel-preview --view-screen <device>            open the device's screen in Xcode
    ///   tether-panel-preview --stream <device> <display-id> <host> <port>
    ///       [--profile standard|remote-desktop] [--access-network N] [--ledger <folder>]
    ///   tether-panel-preview --support <device>                what the device's stream server offers
    ///   tether-panel-preview --stop <device> --ledger <folder> stop streams that earlier helpers left
    static func main() async {
        var arguments = Array(CommandLine.arguments.dropFirst())
        func option(_ name: String) -> String? {
            guard let index = arguments.firstIndex(of: name), index + 1 < arguments.count else { return nil }
            defer { arguments.removeSubrange(index...(index + 1)) }
            return arguments[index + 1]
        }
        let profile = option("--profile") ?? "standard"
        let accessNetwork = option("--access-network").flatMap { Int($0) } ?? 1
        let ledger = option("--ledger").map { StreamLedger(folder: URL(filePath: $0)) }
        guard let mode = modes[profile], let command = arguments.first else { exit(1) }
        let identified = command.hasPrefix("--") ? 1 : 0
        guard arguments.count > identified, let identifier = UUID(uuidString: arguments[identified]) else { exit(1) }
        // Whoever started the helper may be gone when it prints its answer.
        signal(SIGPIPE, SIG_IGN)
        // Finding the device and starting a stream take seconds, in which it can be asked to stop.
        let stopRequest = command == "--stream" ? StopRequest() : nil
        let manager = DeviceManager.shared
        await manager.awaitFullInitialization()
        guard let device = manager.devices[identifier] else { exit(1) }
        do {
            switch command {
            case "--stream":
                let target = arguments.count == 5 ? arguments[2].replacingOccurrences(of: "display=", with: "") : ""
                guard let stopRequest, let display = Int(target), let port = UInt16(arguments[4]) else { exit(1) }
                exit(try await stream(device, display: display, address: arguments[3], port: port, mode: mode,
                                      accessNetwork: accessNetwork, ledger: ledger, until: stopRequest))
            case "--support":
                try await support(device)
            case "--stop":
                try await stop(device, ledger: ledger)
            case "--view-screen":
                _ = try await device.viewScreen()
            default:
                guard arguments.count == 2 else { exit(1) }
                let capability = CapabilityStaticMember<CaptureScreenshotCapability>.captureScreenshot
                let capture = try await device.getImplementation(for: capability)
                let image = try await capture.captureScreenshot(displayUniqueID: arguments[1]).image
                let data = NSMutableData()
                guard let encoder = CGImageDestinationCreateWithData(data, "public.jpeg" as CFString, 1, nil) else { exit(1) }
                CGImageDestinationAddImage(encoder, image, [kCGImageDestinationLossyCompressionQuality: 0.9] as CFDictionary)
                guard CGImageDestinationFinalize(encoder) else { exit(1) }
                try FileHandle.standardOutput.write(contentsOf: data as Data)
            }
        } catch {
            exit(1)
        }
    }
}
