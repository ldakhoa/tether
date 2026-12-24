import CoreGraphics
import Foundation
import Synchronization
import TetherCore

/// Real Android phones, tablets and foldables connected over USB or Wireless Debugging (ADB).
///
/// Communicates directly with the local ADB host server (`127.0.0.1:5037`) via `host:track-devices-l`
/// so devices appear and disappear immediately without fighting Android Studio over USB interfaces.
/// Emulators (`emulator-*`) are ignored here because `AndroidBackend` manages them with full AVD,
/// console and gRPC support.
public final class AndroidPhysicalBackend: DeviceBackend {
    public static let backendID = "android-physical"

    public let id = AndroidPhysicalBackend.backendID
    public let displayName = "Android Devices"

    struct ProbedDevice: Sendable {
        var modelName: String
        var modelIdentifier: String?
        var osVersion: String
        var apiLevel: Int
        var serialNumber: String?
        var formFactor: DeviceFormFactor
        var foldableSpec: AndroidFoldableSpec?
    }

    private struct State {
        var cache: [String: ProbedDevice] = [:]
        var trackTask: Task<Void, Never>?
        var relistTask: Task<Void, Never>?
        var last: [DeviceDescriptor]?
    }

    private let server: AdbServerClient
    /// When set, only the devices with these serials are listed, probed or opened; every other
    /// device is left alone, not even asked for its properties. Read at every listing.
    private let onlySerials: (@Sendable () -> Set<String>)?
    private let state = Mutex(State())
    private let changes = Broadcaster<[DeviceDescriptor]>(delivery: .latestOnly, replaysLatest: true)

    /// - Parameter onlySerials: the serials of the only devices to list (a Mac that offers its
    ///   enrolled lab phones); nil lists every real device.
    /// - Parameter serverRefused: called when what listens on adb's port is no adb server: once,
    ///   and again only after a real one answered in between.
    /// - Parameter serverAccepted: called when a real one answers after that.
    public init(
        port: Int? = nil, onlySerials: (@Sendable () -> Set<String>)? = nil,
        serverRefused: @escaping @Sendable () -> Void = {}, serverAccepted: @escaping @Sendable () -> Void = {}
    ) {
        self.server = AdbServerClient(
            port: port ?? AdbServerClient.defaultPort(), refused: serverRefused, accepted: serverAccepted
        )
        self.onlySerials = onlySerials
    }

    init(server: AdbServerClient, onlySerials: (@Sendable () -> Set<String>)? = nil) {
        self.server = server
        self.onlySerials = onlySerials
    }

    deinit {
        let tasks = state.withLock { [$0.trackTask, $0.relistTask] }
        for task in tasks { task?.cancel() }
        changes.finish()
    }

    /// The real devices this backend may see: never an emulator, and only the listed serials
    /// when the list is limited. Applied before anything is asked of a device.
    private func listed(_ tracked: [AdbTrackedDevice]) -> [AdbTrackedDevice] {
        let physical = tracked.filter { !$0.isEmulator }
        guard let onlySerials else { return physical }
        let only = onlySerials()
        return physical.filter { only.contains($0.serial) }
    }

    /// Sends `current` unless it is the list sent last.
    private func publish(_ current: [DeviceDescriptor]) {
        let changed = state.withLock { state in
            guard state.last != current else { return false }
            state.last = current
            return true
        }
        if changed { changes.send(current) }
    }

    // MARK: DeviceBackend

    public func availability() async -> BackendAvailability {
        if server.isAvailable {
            return .available
        }
        if let problem = AndroidSDK.namedAdbProblem() {
            return .unavailable(reason: problem.reason, recovery: problem.recovery)
        }
        return .unavailable(
            reason: "Android platform-tools (adb) is not installed, so real Android devices are not available.",
            recovery: "Install Android Platform-Tools from Android Studio's SDK Manager or Homebrew."
        )
    }

    public func devices() async throws -> [DeviceDescriptor] {
        guard server.isAvailable else { return [] }
        let tracked = listed(try await server.devices())
        return await descriptors(for: tracked)
    }

    public func deviceChanges() -> AsyncStream<[DeviceDescriptor]> {
        let stream = changes.stream()
        startTrackingIfNeeded()
        return stream
    }

    private func startTrackingIfNeeded() {
        state.withLock { state in
            guard state.trackTask == nil else { return }
            state.trackTask = Task { [weak self] in
                while !Task.isCancelled {
                    guard let self else { return }
                    guard self.server.isAvailable else {
                        self.publish([])
                        try? await Task.sleep(for: .seconds(5))
                        continue
                    }
                    do {
                        for try await tracked in self.server.trackDevices() {
                            guard !Task.isCancelled else { return }
                            let current = await self.descriptors(for: self.listed(tracked))
                            self.publish(current)
                        }
                    } catch {
                        // ADB server restarted or closed; wait briefly and reconnect.
                        if self.state.withLock({ $0.last != nil }) { self.publish([]) }
                        try? await Task.sleep(for: .seconds(2))
                    }
                }
            }
            // A limited list can change without any device coming or going (a phone enrolled
            // or unenrolled): list again now and then.
            guard onlySerials != nil else { return }
            state.relistTask = Task { [weak self] in
                while !Task.isCancelled {
                    try? await Task.sleep(for: .seconds(10))
                    guard let self, !Task.isCancelled else { return }
                    if let current = try? await self.devices() { self.publish(current) }
                }
            }
        }
    }

    public func boot(_ id: DeviceID) async throws {
        throw DeviceError.unsupported("booting a real Android device")
    }

    public func shutdown(_ id: DeviceID) async throws {
        throw DeviceError.unsupported("shutting down a real Android device")
    }

    public func openSession(for id: DeviceID) async throws -> any DeviceSession {
        try await openAndroidSession(for: id)
    }

    /// Opens a live session on a connected physical Android device.
    public func openAndroidSession(for id: DeviceID) async throws -> AndroidSession {
        let list = try await devices()
        guard let descriptor = list.first(where: { $0.id == id }) else {
            throw DeviceError.deviceNotFound(id.rawValue)
        }
        guard descriptor.state == .booted else {
            throw DeviceError.operationFailed(
                descriptor.unavailabilityReason ?? "\(descriptor.name) is not ready for ADB."
            )
        }
        let foldableSpec = state.withLock { $0.cache[id.rawValue]?.foldableSpec }
        return try await AndroidSession.openPhysical(
            device: descriptor,
            serial: id.rawValue,
            server: server,
            foldableSpec: foldableSpec
        )
    }

    // MARK: Probing

    private func descriptors(for tracked: [AdbTrackedDevice]) async -> [DeviceDescriptor] {
        let liveSerials = Set(tracked.map(\.serial))
        // Evict cached probes for unplugged or newly unauthorized devices.
        state.withLock { state in
            for serial in state.cache.keys where !liveSerials.contains(serial) {
                state.cache.removeValue(forKey: serial)
            }
            for item in tracked where item.state != .device {
                state.cache.removeValue(forKey: item.serial)
            }
        }

        let needProbe = tracked.filter { item in
            item.state == .device && state.withLock { $0.cache[item.serial] == nil }
        }
        if !needProbe.isEmpty {
            await withTaskGroup(of: (String, ProbedDevice?).self) { group in
                for item in needProbe {
                    group.addTask { [server] in
                        let probed = await Self.probe(serial: item.serial, server: server)
                        return (item.serial, probed)
                    }
                }
                for await (serial, probed) in group {
                    if let probed {
                        state.withLock { $0.cache[serial] = probed }
                    }
                }
            }
        }

        return tracked.map { item in
            let cached = state.withLock { $0.cache[item.serial] }
            return Self.descriptor(for: item, probed: cached)
        }
    }

    static func descriptor(for tracked: AdbTrackedDevice, probed: ProbedDevice?) -> DeviceDescriptor {
        let fallbackModel = tracked.model?
            .replacingOccurrences(of: "_", with: " ")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let modelName = probed?.modelName ?? (fallbackModel?.isEmpty == false ? fallbackModel! : "Android Device")
        let modelID = probed?.modelIdentifier ?? tracked.deviceCodeName
        let osVersion = probed?.osVersion ?? ""

        let state: DeviceState
        let reason: String?
        switch tracked.state {
        case .device:
            state = .booted
            reason = nil
        case .unauthorized, .authorising:
            state = .unavailable
            reason = "USB debugging is not authorized: unlock the device and tap Allow."
        case .offline:
            state = .unavailable
            reason = "The device is offline: reconnect the cable or toggle USB debugging."
        case .recovery:
            state = .unavailable
            reason = "The device is in recovery mode."
        case .sideload:
            state = .unavailable
            reason = "The device is in ADB sideload mode."
        case .bootloader:
            state = .unavailable
            reason = "The device is in bootloader mode."
        case .unknown:
            state = .unavailable
            reason = "The device is not ready for ADB."
        }

        return DeviceDescriptor(
            id: DeviceID(tracked.serial),
            name: modelName,
            kind: .physical,
            platform: .android,
            osVersion: osVersion,
            modelName: modelName,
            modelIdentifier: modelID,
            state: state,
            backendID: backendID,
            unavailabilityReason: reason,
            connection: tracked.connection,
            serialNumber: probed?.serialNumber ?? (tracked.connection == .usb ? tracked.serial : nil),
            formFactor: probed?.formFactor
        )
    }

    private static func probe(serial: String, server: AdbServerClient) async -> ProbedDevice? {
        let transport = AdbServerDeviceTransport(serial: serial, server: server)
        defer { transport.close() }
        let script = [
            "echo mfr=$(getprop ro.product.manufacturer)",
            "echo model=$(getprop ro.product.model)",
            "echo dev=$(getprop ro.product.device)",
            "echo rel=$(getprop ro.build.version.release)",
            "echo sdk=$(getprop ro.build.version.sdk)",
            "echo ser=$(getprop ro.serialno)",
            "echo char=$(getprop ro.build.characteristics)",
            "echo hinge=$(pm has-feature android.hardware.sensor.hinge_angle 2>/dev/null)",
            "wm size 2>/dev/null",
            "wm density 2>/dev/null",
            "cmd device_state print-states 2>/dev/null",
        ].joined(separator: "; ")

        guard let result = try? await transport.shell(script, timeout: .seconds(8)) else { return nil }
        return parseProbeOutput(result.output)
    }

    static func parseProbeOutput(_ output: String) -> ProbedDevice {
        func field(_ prefix: String) -> String {
            for line in output.split(whereSeparator: \.isNewline) where line.hasPrefix(prefix) {
                return String(line.dropFirst(prefix.count)).trimmingCharacters(in: .whitespacesAndNewlines)
            }
            return ""
        }
        let manufacturer = field("mfr=")
        let rawModel = field("model=")
        let deviceCode = field("dev=")
        let release = field("rel=")
        let apiLevel = Int(field("sdk=")) ?? 0
        let serialNo = field("ser=")
        let characteristics = field("char=")
        let hasHinge = field("hinge=").lowercased().contains("true")

        let modelName: String
        if !rawModel.isEmpty {
            if !manufacturer.isEmpty,
               !rawModel.localizedCaseInsensitiveContains(manufacturer),
               manufacturer.lowercased() != "unknown"
            {
                modelName = "\(manufacturer) \(rawModel)"
            } else {
                modelName = rawModel
            }
        } else {
            modelName = "Android Device"
        }

        let screenSize = AndroidParsing.screenSize(output)
        let density = AndroidParsing.density(output)
        let supportedStates = AndroidFoldableSpec.parseSupportedDeviceStates(output)
        let formFactor = AndroidFoldableSpec.inferFormFactor(
            modelName: modelName,
            deviceCodeName: deviceCode.isEmpty ? nil : deviceCode,
            characteristics: characteristics.isEmpty ? nil : characteristics,
            screenPixels: screenSize,
            density: density,
            supportedDeviceStates: supportedStates,
            hasHingeSensor: hasHinge
        )

        let foldableSpec: AndroidFoldableSpec?
        if formFactor == .foldable || formFactor == .flip {
            foldableSpec = AndroidFoldableSpec(
                axis: formFactor == .flip ? .horizontal : .vertical,
                layout: .dynamicPhysical,
                deviceStateIDs: supportedStates
            )
        } else {
            foldableSpec = nil
        }

        return ProbedDevice(
            modelName: modelName,
            modelIdentifier: deviceCode.isEmpty ? nil : deviceCode,
            osVersion: release.isEmpty ? (apiLevel > 0 ? AndroidParsing.androidVersion(apiLevel: apiLevel) : "") : release,
            apiLevel: apiLevel,
            serialNumber: serialNo.isEmpty ? nil : serialNo,
            formFactor: formFactor,
            foldableSpec: foldableSpec
        )
    }
}
