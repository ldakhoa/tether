#if os(macOS)
import CoreGraphics
import Foundation
import ImageIO
import TetherCore
import TetherRemoteKit
import UniformTypeIdentifiers

// Between TetherCore's model and the protocol's.

extension RemoteDevice {
    init(_ device: DeviceDescriptor) {
        self.init(
            id: device.id.rawValue,
            name: device.name,
            kind: RemoteDeviceKind(device.kind),
            platform: RemoteDevicePlatform(device.platform),
            osVersion: device.osVersion,
            modelName: device.modelName,
            state: RemoteDeviceState(device.state),
            unavailabilityReason: device.unavailabilityReason,
            canBoot: device.kind != .physical
        )
    }

    /// The device as a client sees it while its start waits for its turn on a Mac that keeps
    /// sessions: starting, with why it waits in the reason (no new message, so every client
    /// version shows it as starting).
    init(_ device: DeviceDescriptor, waiting: StartWait?) {
        guard let waiting, device.state == .shutdown || device.state == .shuttingDown else {
            self.init(device)
            return
        }
        self.init(
            id: device.id.rawValue,
            name: device.name,
            kind: RemoteDeviceKind(device.kind),
            platform: RemoteDevicePlatform(device.platform),
            osVersion: device.osVersion,
            modelName: device.modelName,
            state: .booting,
            unavailabilityReason: SessionWording.startWait(waiting.reason),
            canBoot: device.kind != .physical
        )
    }
}

extension RemoteDeviceAppearance {
    /// What a page needs to draw the device beyond what the list says, or nil when Tether knows no
    /// more than that.
    init?(_ device: DeviceDescriptor) {
        guard device.modelIdentifier != nil || device.enclosureColor != nil else { return nil }
        self.init(
            deviceId: device.id.rawValue, modelIdentifier: device.modelIdentifier,
            enclosureColor: device.enclosureColor
        )
    }
}

extension RemoteDeviceKind {
    init(_ kind: DeviceKind) {
        switch kind {
        case .simulator: self = .simulator
        case .emulator: self = .emulator
        case .physical: self = .physical
        }
    }
}

extension RemoteDevicePlatform {
    init(_ platform: DevicePlatform) {
        switch platform {
        case .iOS: self = .ios
        case .iPadOS: self = .ipadOs
        case .watchOS: self = .watchOs
        case .tvOS: self = .tvOs
        case .visionOS: self = .visionOs
        case .android: self = .android
        }
    }
}

extension RemoteDeviceState {
    init(_ state: DeviceState) {
        switch state {
        case .shutdown: self = .shutdown
        case .booting: self = .booting
        case .booted: self = .booted
        case .shuttingDown: self = .shuttingDown
        case .unavailable: self = .unavailable
        }
    }
}

extension RemoteOrientation {
    init(_ orientation: DeviceOrientation) {
        switch orientation {
        case .portrait: self = .portrait
        case .landscapeLeft: self = .landscapeLeft
        case .portraitUpsideDown: self = .portraitUpsideDown
        case .landscapeRight: self = .landscapeRight
        }
    }

    var deviceOrientation: DeviceOrientation {
        switch self {
        case .portrait: .portrait
        case .landscapeLeft: .landscapeLeft
        case .portraitUpsideDown: .portraitUpsideDown
        case .landscapeRight: .landscapeRight
        }
    }
}

extension RemoteButton {
    var hardwareButton: HardwareButton {
        switch self {
        case .home: .home
        case .lock: .lock
        case .volumeUp: .volumeUp
        case .volumeDown: .volumeDown
        case .siri: .siri
        case .appSwitcher: .appSwitcher
        }
    }
}

extension RemoteTouchPhase {
    var touchPhase: TouchPhase {
        switch self {
        case .began: .began
        case .moved: .moved
        case .ended: .ended
        case .cancelled: .cancelled
        }
    }
}

extension RemoteCapabilities {
    init(_ capabilities: DeviceCapabilities) {
        self.init(
            touch: capabilities.contains(.touch),
            multiTouch: capabilities.contains(.multiTouch),
            keyboard: capabilities.contains(.keyboard),
            buttons: capabilities.contains(.hardwareButtons),
            rotation: capabilities.contains(.rotation)
        )
    }
}

extension RemotePosture {
    init(_ posture: DevicePosture) {
        switch posture {
        case .closed: self = .closed
        case .halfOpen: self = .halfOpen
        case .open: self = .open
        case .unknown: self = .unknown
        }
    }

    var devicePosture: DevicePosture {
        switch self {
        case .closed: .closed
        case .halfOpen: .halfOpen
        case .open: .open
        case .unknown: .unknown
        }
    }
}

extension RemoteFoldableState {
    init(_ state: PostureState, displayRevision: UInt32) {
        self.init(
            posture: RemotePosture(state.posture),
            hingeAngle: state.hingeAngle,
            settable: DevicePosture.presets.filter(state.settable.contains).map(RemotePosture.init),
            angleSettable: state.angleSettable,
            unsupportedReason: state.unsupportedReason,
            displayRevision: displayRevision
        )
    }
}

extension RemoteError {
    init(_ error: any Error) {
        let message = (error as? LocalizedError)?.errorDescription ?? error.localizedDescription
        let code: RemoteErrorCode =
            switch error as? DeviceError {
            case .deviceNotFound?: .deviceNotFound
            case .notBooted?: .notBooted
            case .unsupported?: .unsupported
            default: .failed
            }
        self.init(code: code, message: message)
    }
}

enum ScreenshotEncoding {
    /// The screenshot turned upright for `orientation`, as PNG.
    static func uprightPNG(_ screenshot: Screenshot, orientation: DeviceOrientation) throws -> Data {
        let image = try rotated(screenshot.image, quarterTurns: orientation.quarterTurnsToUpright)
        let data = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil) else {
            throw DeviceError.operationFailed("Could not create a PNG encoder.")
        }
        CGImageDestinationAddImage(destination, image, nil)
        guard CGImageDestinationFinalize(destination) else {
            throw DeviceError.operationFailed("Could not encode the screenshot.")
        }
        return data as Data
    }

    /// Turns `image` clockwise by quarter turns.
    static func rotated(_ image: CGImage, quarterTurns: Int) throws -> CGImage {
        let turns = ((quarterTurns % 4) + 4) % 4
        guard turns != 0 else { return image }
        let width = turns % 2 == 0 ? image.width : image.height
        let height = turns % 2 == 0 ? image.height : image.width
        guard
            let context = CGContext(
                data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                space: image.colorSpace ?? CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            )
        else { throw DeviceError.operationFailed("Could not turn the screenshot.") }
        // Core Graphics has its origin bottom-left, so a clockwise turn on screen is a negative angle.
        context.translateBy(x: CGFloat(width) / 2, y: CGFloat(height) / 2)
        context.rotate(by: -CGFloat(turns) * .pi / 2)
        context.draw(image, in: CGRect(x: -CGFloat(image.width) / 2, y: -CGFloat(image.height) / 2, width: CGFloat(image.width), height: CGFloat(image.height)))
        guard let result = context.makeImage() else { throw DeviceError.operationFailed("Could not turn the screenshot.") }
        return result
    }
}
#endif
