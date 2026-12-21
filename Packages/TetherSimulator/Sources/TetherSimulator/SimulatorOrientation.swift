import CoreGraphics
import Foundation
import Synchronization
import TetherCore
import TetherSimulatorBridge

/// Orientation names on the wire and the geometry that keeps everything in native space.
enum SimulatorOrientation {
    /// dthidd speaks UIDeviceOrientation names. UIDeviceOrientation.landscapeLeft is "home button
    /// on the right": the top edge points left, which is the contract's `landscapeLeft`. Flat and
    /// unknown positions have no interface orientation and map to nil.
    static func orientation(fromWire name: String) -> DeviceOrientation? {
        switch name {
        case "portrait": .portrait
        case "portraitUpsideDown": .portraitUpsideDown
        case "landscapeLeft": .landscapeLeft
        case "landscapeRight": .landscapeRight
        default: nil
        }
    }

    static func wireName(for orientation: DeviceOrientation) -> String {
        switch orientation {
        case .portrait: "portrait"
        case .portraitUpsideDown: "portraitUpsideDown"
        case .landscapeLeft: "landscapeLeft"
        case .landscapeRight: "landscapeRight"
        }
    }

    /// The enum value Xcode's V68 Device Hub plugin sends in `orientation-picker-control`
    /// vendor-defined HID reports to drive a foldable simulator's virtual orientation sensor.
    static func pickerValue(for orientation: DeviceOrientation) -> String {
        switch orientation {
        case .portrait: "portrait"
        case .portraitUpsideDown: "pud"
        case .landscapeLeft: "landscape-left"
        case .landscapeRight: "landscape-right"
        }
    }

    /// The orientation the frontmost app's interface is in, which is what its accessibility
    /// frames are relative to. Apps that do not rotate (the iPhone Home Screen, portrait-only
    /// apps) stay portrait while the device turns; their application frame keeps a portrait
    /// shape. iPhones without a home button never show an interface upside down.
    static func interfaceOrientation(device: DeviceOrientation, applicationFrame: CGRect, platform: DevicePlatform) -> DeviceOrientation {
        let isWide = applicationFrame.width > applicationFrame.height
        if device.isLandscape {
            return isWide ? device : .portrait
        }
        if isWide { return .landscapeLeft }  // the device turned back while the app has not yet
        if device == .portraitUpsideDown && platform == .iOS { return .portrait }
        return device
    }

    /// Where the simulator hit-tests a point that is upright for an interface of `interfaceSize`
    /// while the device is in `device`: hit tests take the display's own space.
    static func hitTestPoint(_ point: CGPoint, interfaceSize: CGSize, device: DeviceOrientation, nativeSize: CGSize, platform: DevicePlatform) -> CGPoint {
        let interface = interfaceOrientation(device: device, applicationFrame: CGRect(origin: .zero, size: interfaceSize), platform: platform)
        return interface.nativePoint(for: point, in: nativeSize)
    }

    /// The native rectangle that appears as `uprightRect` in an interface in `orientation`.
    static func nativeRect(fromUpright uprightRect: CGRect, orientation: DeviceOrientation, nativeSize: CGSize) -> CGRect {
        guard orientation != .portrait else { return uprightRect }
        let a = orientation.nativePoint(for: CGPoint(x: uprightRect.minX, y: uprightRect.minY), in: nativeSize)
        let b = orientation.nativePoint(for: CGPoint(x: uprightRect.maxX, y: uprightRect.maxY), in: nativeSize)
        return CGRect(x: min(a.x, b.x), y: min(a.y, b.y), width: abs(a.x - b.x), height: abs(a.y - b.y))
    }

    /// Whether anything below the root lies outside a display of `nativeSize`, which frames in
    /// native space never do: the sign that a tree is laid out for a turned picture.
    static func reaches(_ root: UIElement, beyond nativeSize: CGSize) -> Bool {
        root.children.contains { child in
            child.frame.maxX > nativeSize.width + 1 || child.frame.maxY > nativeSize.height + 1 || reaches(child, beyond: nativeSize)
        }
    }

    /// Every frame of the tree moved from the interface's upright space to native space.
    static func nativeTree(_ element: UIElement, orientation: DeviceOrientation, nativeSize: CGSize) -> UIElement {
        guard orientation != .portrait else { return element }
        var element = element
        element.frame = nativeRect(fromUpright: element.frame, orientation: orientation, nativeSize: nativeSize)
        element.children = element.children.map { nativeTree($0, orientation: orientation, nativeSize: nativeSize) }
        return element
    }
}

/// Keeps the device orientation current while anyone listens.
///
/// dthidd has no change notification the host can receive: CoreSimulator's Darwin notification
/// observer never delivers on Xcode 27.2 (tested with a name posted in the guest), so this asks
/// dthidd once a second, only while `orientationUpdates()` has subscribers.
final class OrientationMonitor: Sendable {
    static let pollInterval: Duration = .seconds(1)

    let broadcaster = Broadcaster<DeviceOrientation>(delivery: .latestOnly, replaysLatest: true, initial: .portrait)
    private let client: TSBOrientationClient
    private let polling = Mutex<(subscribers: Int, task: Task<Void, Never>?)>((0, nil))

    init(client: TSBOrientationClient) {
        self.client = client
    }

    var current: DeviceOrientation { broadcaster.latest ?? .portrait }

    /// Asks the device and publishes a change.
    @discardableResult
    func refresh() async throws -> DeviceOrientation {
        let name = try await request { client, completion in
            client.currentOrientation(withTimeout: 3, completion: completion)
        }
        return publish(name)
    }

    func set(_ orientation: DeviceOrientation) async throws -> DeviceOrientation {
        let name = try await request { client, completion in
            client.setOrientation(SimulatorOrientation.wireName(for: orientation), timeout: 3, completion: completion)
        }
        return publish(name)
    }

    private func publish(_ name: String) -> DeviceOrientation {
        guard let orientation = SimulatorOrientation.orientation(fromWire: name) else { return current }
        if orientation != broadcaster.latest { broadcaster.send(orientation) }
        return orientation
    }

    private func request(_ body: @escaping @Sendable (TSBOrientationClient, @escaping @Sendable (String?, (any Error)?) -> Void) -> Void) async throws -> String {
        let client = self.client
        return try await awaitBridge(timeout: .seconds(5), operation: "the device orientation") { resume in
            body(client) { name, error in
                if let name {
                    resume(.success(name))
                } else {
                    resume(.failure(DeviceError.from(error ?? DeviceError.operationFailed("No orientation."), operation: "reading the orientation")))
                }
            }
        }
    }

    func updates() -> AsyncStream<DeviceOrientation> {
        let source = broadcaster.stream()
        startPolling()
        let (stream, continuation) = AsyncStream<DeviceOrientation>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let forward = Task {
            for await orientation in source { continuation.yield(orientation) }
            continuation.finish()
        }
        continuation.onTermination = { [weak self] _ in
            forward.cancel()
            self?.stopPolling()
        }
        return stream
    }

    private func startPolling() {
        polling.withLock { state in
            state.subscribers += 1
            guard state.task == nil else { return }
            state.task = Task { [weak self] in
                while !Task.isCancelled {
                    guard let self else { return }
                    _ = try? await self.refresh()
                    try? await Task.sleep(for: Self.pollInterval)
                }
            }
        }
    }

    private func stopPolling() {
        let task = polling.withLock { state -> Task<Void, Never>? in
            state.subscribers = max(state.subscribers - 1, 0)
            guard state.subscribers == 0 else { return nil }
            defer { state.task = nil }
            return state.task
        }
        task?.cancel()
    }

    func invalidate() {
        let task = polling.withLock { state -> Task<Void, Never>? in
            defer { state.task = nil }
            return state.task
        }
        task?.cancel()
        broadcaster.finish()
        client.invalidate()
    }
}
