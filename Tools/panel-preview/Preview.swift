import CoreDevice
import CoreDeviceClientSupport
import Foundation
import ImageIO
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

    static func stream(_ device: RemoteDevice, panel: Int, address: String, port: UInt16) async throws {
        guard try await !device.mediaStreamServerStatus.running else { exit(2) }
        let options: [String: Any] = [
            "AVCMediaStreamNegotiatorAccessNetworkType": 1, "AVCMediaStreamNegotiatorTransportProtocolType": 2,
            "CoreDeviceVideoDisplayMode": "DisplayByID", "VideoStreamForDisplayID": panel,
            "avcMediaStreamOptionClientSessionID": UUID()
        ]
        let features: UInt64 = 140
        let offer = try VideoStreamOfferNegotiator().getOffer(supportedFeatures: features, options: options)
        let answer = try await device.startMediaStream(with: .init(
            timeout: 6, type: .video, direction: .output, negotiatorOffer: shortTermReferences(offer), clientSupportedFeatures: features,
            receiverIP: address, receiverPort: port, options: options.compactMapValues { CodableValue($0) }
        ))
        let config = answer.connection.streamConfig
        signal(SIGPIPE, SIG_IGN)
        let response = "\(config.SourcePort) \(config.LocalSSRC) \(config.RemoteSSRC)\n"
        if (try? FileHandle.standardOutput.write(contentsOf: Data(response.utf8))) != nil { _ = readLine() }
        _ = try await device.stopMediaStream(with: .init(stopAll: false, identifiers: [config.RemoteSSRC]))
    }

    static func main() async {
        let arguments = CommandLine.arguments
        let streaming = arguments.count == 6 && arguments[1] == "--stream"
        guard arguments.count == 3 || streaming else { exit(1) }
        let openViewer = arguments[1] == "--view-screen"
        guard let identifier = UUID(uuidString: arguments[openViewer || streaming ? 2 : 1]) else { exit(1) }
        let manager = DeviceManager.shared
        await manager.awaitFullInitialization()
        guard let device = manager.devices[identifier] else { exit(1) }
        do {
            if streaming {
                guard let panel = Int(arguments[3]), let port = UInt16(arguments[5]) else { exit(1) }
                try await stream(device, panel: panel, address: arguments[4], port: port)
                return
            }
            if openViewer {
                _ = try await device.viewScreen()
                return
            }
            let capability = CapabilityStaticMember<CaptureScreenshotCapability>.captureScreenshot
            let capture = try await device.getImplementation(for: capability)
            let image = try await capture.captureScreenshot(displayUniqueID: arguments[2]).image
            let data = NSMutableData()
            guard let encoder = CGImageDestinationCreateWithData(data, "public.jpeg" as CFString, 1, nil) else { exit(1) }
            CGImageDestinationAddImage(encoder, image, [kCGImageDestinationLossyCompressionQuality: 0.9] as CFDictionary)
            guard CGImageDestinationFinalize(encoder) else { exit(1) }
            try FileHandle.standardOutput.write(contentsOf: data as Data)
        } catch {
            exit(1)
        }
    }
}
