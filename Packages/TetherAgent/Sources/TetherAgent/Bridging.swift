import CoreGraphics
import Foundation
import TetherCore
internal import TetherCoreFFI

// Conversions between TetherCore's types and the generated `Ffi…` records.

extension Duration {
    var timeInterval: TimeInterval {
        let parts = components
        return Double(parts.seconds) + Double(parts.attoseconds) / 1e18
    }
}

extension UUID {
    /// The core's ids are UUID strings, or a paired remote client's 32 hex digits (see
    /// `AgentClient.id(fromCoreID:)`); anything else gets a fresh UUID.
    init(coreID: String) {
        self = AgentClient.id(fromCoreID: coreID) ?? UUID()
    }
}

extension URL {
    var filePath: String { path(percentEncoded: false) }
}

// MARK: Errors

extension FfiDeviceError {
    init(_ error: any Error) {
        switch error {
        case let error as FfiDeviceError:
            self = error
        case let error as DeviceError:
            switch error {
            case .deviceNotFound(let query): self = .DeviceNotFound(query: query)
            case .ambiguousDevice(let query, let matches): self = .AmbiguousDevice(query: query, matches: matches)
            case .noDeviceSelected(let booted): self = .NoDeviceSelected(booted: booted)
            case .notBooted(let name): self = .NotBooted(name: name)
            case .unsupported(let operation): self = .Unsupported(operation: operation)
            case .backendUnavailable(let reason): self = .BackendUnavailable(reason: reason)
            case .timedOut(let operation): self = .TimedOut(operation: operation)
            case .operationFailed(let message): self = .OperationFailed(message: message)
            }
        case is CancellationError:
            self = .Cancelled
        default:
            self = .OperationFailed(message: error.localizedDescription)
        }
    }
}

/// Runs a session call, turning whatever it throws into the error the core understands.
func bridging<T>(_ body: () async throws -> T) async throws -> T {
    do {
        return try await body()
    } catch {
        throw FfiDeviceError(error)
    }
}

/// As `bridging`, for a call that stops a device: an agent's, or the one `reason` names.
func stopping(for reason: DeviceStopReason = .tool, _ body: () async throws -> Void) async throws {
    try await bridging { try await DeviceStopReason.$current.withValue(reason) { try await body() } }
}

// MARK: Devices

extension FfiDevicePlatform {
    init(_ platform: DevicePlatform) {
        self =
            switch platform {
            case .iOS: .ios
            case .iPadOS: .ipadOs
            case .watchOS: .watchOs
            case .tvOS: .tvOs
            case .visionOS: .visionOs
            case .android: .android
            }
    }
}

extension FfiEmulatorConfiguration {
    init(_ configuration: EmulatorConfiguration) {
        self.init(
            name: configuration.name, memoryMb: UInt32(clamping: configuration.memoryMB),
            cores: UInt32(clamping: configuration.cores), storageMb: UInt32(clamping: configuration.storageMB),
            boot: configuration.bootOption == .coldBoot ? .cold : .quick)
    }
}

extension EmulatorConfiguration {
    init(_ configuration: FfiEmulatorConfiguration) {
        self.init(
            name: configuration.name, memoryMB: Int(configuration.memoryMb), cores: Int(configuration.cores),
            storageMB: Int(configuration.storageMb), bootOption: configuration.boot == .cold ? .coldBoot : .quickBoot)
    }
}

extension FfiSimulatorCatalog {
    /// What `create_simulator` can make from `catalogs`: see `CreatableDevices`. Android profiles
    /// and system images are in it when the Mac has an Android SDK, and Android is named as
    /// unavailable when the SDK has no system image this Mac runs.
    init(_ catalogs: [BackendCatalog]) {
        let creatable = CreatableDevices(catalogs)
        self.init(
            models: creatable.models.map {
                FfiSimulatorModel(
                    id: $0.id, name: $0.name, platform: FfiDevicePlatform($0.platform), hardware: $0.hardware,
                    runtimeIds: $0.runtimeIDs)
            },
            runtimes: creatable.runtimes.map {
                FfiSimulatorRuntime(id: $0.id, name: $0.name, platform: FfiDevicePlatform($0.platform), version: $0.version)
            },
            unavailable: creatable.unavailable.map {
                FfiUnavailablePlatform(platform: FfiDevicePlatform($0.platform), reason: $0.reason)
            })
    }
}

extension FfiDevice {
    init(_ device: DeviceDescriptor) {
        let kind: FfiDeviceKind =
            switch device.kind {
            case .simulator: .simulator
            case .emulator: .emulator
            case .physical: .physical
            }
        let platform = FfiDevicePlatform(device.platform)
        let state: FfiDeviceState =
            switch device.state {
            case .shutdown: .shutdown
            case .booting: .booting
            case .booted: .booted
            case .shuttingDown: .shuttingDown
            case .unavailable: .unavailable
            }
        self.init(
            id: device.id.rawValue, name: device.name, kind: kind, platform: platform, osVersion: device.osVersion,
            modelName: device.modelName, modelIdentifier: device.modelIdentifier, state: state,
            backendId: device.backendID, unavailabilityReason: device.unavailabilityReason,
            isSlim: device.isSlim, canStartSlim: device.slimOffered, serviceTier: device.serviceTier?.name.rawValue,
            keptFeatures: device.serviceTier?.keep.map(\.rawValue).sorted() ?? [],
            sharedCache: device.sharedCache.map(FfiSharedCacheStatus.init), runtimeId: device.runtimeID,
            sharedCacheBuilding: device.sharedCacheBuilding
        )
    }
}

extension FfiSharedCacheStatus {
    init(_ status: SharedCacheStatus) {
        self =
            switch status {
            case .present: .present
            case .missing: .missing
            case .restartNeeded: .restartNeeded
            }
    }
}

extension FfiSimulatorRuntimeCache {
    init(_ runtime: SimulatorRuntimeCache) {
        self.init(
            id: runtime.runtimeID, name: runtime.name, platform: FfiDevicePlatform(runtime.platform), version: runtime.version,
            build: runtime.build, status: runtime.status.map(FfiSharedCacheStatus.init), building: runtime.isBuilding)
    }
}

extension FfiOrientation {
    init(_ orientation: DeviceOrientation) {
        self =
            switch orientation {
            case .portrait: .portrait
            case .landscapeLeft: .landscapeLeft
            case .portraitUpsideDown: .portraitUpsideDown
            case .landscapeRight: .landscapeRight
            }
    }
}

extension DeviceOrientation {
    init(_ orientation: FfiOrientation) {
        self =
            switch orientation {
            case .portrait: .portrait
            case .landscapeLeft: .landscapeLeft
            case .portraitUpsideDown: .portraitUpsideDown
            case .landscapeRight: .landscapeRight
            }
    }
}

// MARK: Input

extension CGPoint {
    init(_ point: FfiPoint) {
        self.init(x: point.x, y: point.y)
    }
}

extension TouchPhase {
    init(_ phase: FfiTouchPhase) {
        self =
            switch phase {
            case .began: .began
            case .moved: .moved
            case .ended: .ended
            case .cancelled: .cancelled
            }
    }
}

extension HardwareButton {
    init(_ button: FfiHardwareButton) {
        self =
            switch button {
            case .home: .home
            case .lock: .lock
            case .volumeUp: .volumeUp
            case .volumeDown: .volumeDown
            case .siri: .siri
            case .appSwitcher: .appSwitcher
            case .side: .side
            case .action: .action
            }
    }
}

extension DevicePosture {
    init(_ posture: FfiDevicePosture) {
        self =
            switch posture {
            case .closed: .closed
            case .halfOpen: .halfOpen
            case .open: .open
            case .unknown: .unknown
            }
    }
}

extension FfiDevicePosture {
    init(_ posture: DevicePosture) {
        self =
            switch posture {
            case .closed: .closed
            case .halfOpen: .halfOpen
            case .open: .open
            case .unknown: .unknown
            }
    }
}

extension FfiPostureState {
    /// `settable` is sorted so the agent reads the same order every time.
    init(_ state: PostureState, display: ActiveDisplay?) {
        self.init(
            posture: FfiDevicePosture(state.posture),
            settable: DevicePosture.allCases.filter(state.settable.contains).map(FfiDevicePosture.init),
            unsupportedReason: state.unsupportedReason,
            display: display.map { display in
                FfiActiveDisplay(
                    id: Int64(display.id),
                    name: display.name,
                    info: FfiDisplayInfo(pixelWidth: display.info.pixelSize.width, pixelHeight: display.info.pixelSize.height, scale: display.info.scale)
                )
            },
            hingeAngle: state.hingeAngle,
            angleSettable: state.angleSettable
        )
    }
}

extension FoldRequest {
    init(_ request: FfiFoldRequest) {
        self =
            switch request {
            case .posture(let posture): .posture(DevicePosture(posture))
            case .hingeAngle(let degrees): .hingeAngle(degrees)
            }
    }
}

extension SystemAction {
    init(_ action: FfiSystemAction) {
        self =
            switch action {
            case .controlCenter: .controlCenter
            case .notificationCenter: .notificationCenter
            case .spotlight: .spotlight
            case .shake: .shake
            case .toggleMute: .toggleMute
            }
    }
}

extension EmulatorEvent {
    init(_ event: FfiEmulatorEvent) {
        self =
            switch event {
            case .incomingCall(let number): .incomingCall(number: number)
            case .endCall(let number): .endCall(number: number)
            case .fingerprintTouch(let finger): .fingerprintTouch(finger: Int(finger))
            case .incomingSms(let number, let text): .incomingSMS(number: number, text: text)
            }
    }
}

// MARK: Inspection, apps and diagnostics

extension FfiUiNode {
    /// The tree depth-first, parents before children, as the core rebuilds it.
    static func flatten(_ root: UIElement) -> [FfiUiNode] {
        var nodes: [FfiUiNode] = []
        func visit(_ element: UIElement, parent: UInt32?) {
            let index = UInt32(nodes.count)
            let frame = element.frame
            nodes.append(
                FfiUiNode(
                    parent: parent, role: element.role, label: element.label, value: element.value,
                    identifier: element.identifier, hint: element.hint,
                    frame: FfiRect(x: frame.minX, y: frame.minY, width: frame.width, height: frame.height),
                    isEnabled: element.isEnabled, traits: element.traits
                )
            )
            for child in element.children { visit(child, parent: index) }
        }
        visit(root, parent: nil)
        return nodes
    }
}

extension FfiApp {
    init(_ app: AppInfo) {
        self.init(
            bundleId: app.bundleID, name: app.name, version: app.version, isSystemApp: app.isSystemApp,
            isDeveloperApp: app.isDeveloperApp, isRemovable: app.isRemovable, processId: app.processID
        )
    }
}

extension FfiReport {
    init(_ report: DiagnosticReport) {
        let kind: FfiReportKind =
            switch report.kind {
            case .crash: .crash
            case .hang: .hang
            case .diagnostic: .diagnostic
            }
        self.init(
            id: report.id, kind: kind, name: report.name, processName: report.processName, bundleId: report.bundleID,
            dateIsEstimated: report.dateIsEstimated == true, date: report.date
        )
    }
}

extension LogLevel {
    init(_ level: FfiLogLevel) {
        self =
            switch level {
            case .debug: .debug
            case .info: .info
            case .notice: .notice
            case .error: .error
            case .fault: .fault
            }
    }
}

extension FfiLogLevel {
    init(_ level: LogLevel) {
        self =
            switch level {
            case .debug: .debug
            case .info: .info
            case .notice: .notice
            case .error: .error
            case .fault: .fault
            }
    }
}

extension FfiLogEntry {
    init(_ entry: LogEntry) {
        self.init(
            dateIsEstimated: entry.dateIsEstimated == true, date: entry.date, level: FfiLogLevel(entry.level), process: entry.process, processId: entry.processID,
            subsystem: entry.subsystem, category: entry.category, message: entry.message
        )
    }
}

// MARK: Agents

extension AgentClient {
    init(_ client: FfiAgentClient) {
        self.init(id: UUID(coreID: client.id), name: client.name, version: client.version)
    }
}

extension AgentServerStatus {
    init(_ status: FfiServerStatus) {
        self =
            switch status {
            case .stopped: .stopped
            case .running(let count): .running(clientCount: Int(count))
            case .failed(let message): .failed(message)
            }
    }
}

extension AgentActivity {
    init(_ activity: FfiActivity) {
        let outcome: Outcome =
            switch activity.outcome {
            case .running: .running
            case .succeeded: .succeeded
            case .failed(let message): .failed(message)
            case .denied: .denied
            }
        self.init(
            id: UUID(coreID: activity.id), client: AgentClient(activity.client), tool: activity.tool,
            summary: activity.summary, deviceID: activity.deviceId.map { DeviceID($0) }, startedAt: activity.startedAt,
            finishedAt: activity.finishedAt, outcome: outcome
        )
    }
}
