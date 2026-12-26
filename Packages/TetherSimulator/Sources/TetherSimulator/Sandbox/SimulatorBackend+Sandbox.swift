import Foundation
import TetherCore
import TetherSimulatorBridge
import TetherViewProbe

extension SimulatorBackend {
    /// Tether's programs and libraries that run on a simulator. An app may read them.
    var sandboxTools: [URL] {
        // A new worker has no routing folder yet. Mark it for creation before resolving its path.
        let routing = networkRouteDirectory ?? NetworkRouteLibrary.defaultDirectory
        return [
            SimulatorUtilityHelper.cacheDirectory, SimulatorAccessibilityHelper.cacheDirectory,
            URL(filePath: routing.path, directoryHint: .isDirectory),
        ] + [SimulatorCameraLibrary.locate(), ViewProbeLibrary.locate(), FoldableAngleWatcher.binaryURL()].compactMap { $0 }
    }

    /// Checks a device that has just started and notes that it passed. A device that did not is
    /// shut down before the error is thrown, so that nobody finds it running.
    func confirmSandbox(of device: TSBDevice, environment: [String: String], simctl: Simctl) async throws {
        guard let sandbox else { return }
        let info = device.info()
        do {
            try await sandbox.confirmBoot(udid: info.udid, current: {
                let current = device.info()
                guard current.udid == info.udid, SimulatorMapping.state(raw: current.state) == .booted,
                    let time = SimulatorBootState.bootTime(dataPath: current.dataPath),
                    let launcher = SimulatorBootState.Launcher.current(current.udid)
                else { return nil }
                return .init(time: time, launcher: launcher)
            }) {
                let check = try sandboxCheck(info)
                try await runBlocking(on: .global(qos: .userInitiated)) { try check.requireAllInside() }
                try await SimulatorSandboxTest.run(udid: info.udid, sandbox: sandbox, environment: environment, simctl: simctl)
            }
        } catch {
            await stopAfterSandboxFailure(info.udid)
            throw error
        }
    }

    /// Looks at the processes of a running device again, and says why it is not in its sandbox any
    /// more. The caller takes the device away from its user and shuts it down.
    public func sandboxFailure(of id: DeviceID) async -> SimulatorSandboxFailure? {
        guard sandbox != nil else { return nil }
        guard let (_, device) = try? await bridgeDevice(id) else { return .noProcess }
        do {
            guard SimulatorMapping.state(raw: device.info().state) == .booted else { return nil }
            try await requireRunningSandbox(device)
            return nil
        } catch {
            // A device that is stopping has no processes any more, and that is no failure.
            guard SimulatorMapping.state(raw: device.info().state) == .booted else { return nil }
            return error as? SimulatorSandboxFailure ?? .noProcess
        }
    }

    /// Use the device being opened. A missing device or a different boot cannot inherit
    /// the result of a check that began before a shutdown.
    func requireRunningSandbox(_ device: TSBDevice) async throws {
        guard let sandbox else { return }
        let info = device.info()
        guard SimulatorMapping.state(raw: info.state) == .booted, let boot = Self.bootRecord(info)
        else { throw SimulatorSandboxFailure.testNotRun }
        try sandbox.requireVerifiedBoot(boot)
        let check = try sandboxCheck(info)
        try await runBlocking(on: .global(qos: .utility)) { try check.requireAllInside() }
        let current = device.info()
        guard SimulatorMapping.state(raw: current.state) == .booted, let verified = Self.bootRecord(current),
            verified.bootTime == boot.bootTime, verified.checkedLauncher == boot.checkedLauncher
        else { throw SimulatorSandboxFailure.noProcess }
        try sandbox.requireVerifiedBoot(verified)
    }

    private func sandboxCheck(_ info: TSBDeviceInfo) throws(SimulatorSandboxFailure) -> SimulatorSandboxCheck {
        guard let data = info.dataPath, let runtime = info.runtimeRoot, let dataPath = try? SimulatorSandbox.realFolder(data),
            let runtimePath = try? SimulatorSandbox.realPath(runtime)
        else { throw .unusableFolder }
        return SimulatorSandboxCheck(udid: info.udid, dataPath: dataPath, runtimePath: runtimePath)
    }

    private func stopAfterSandboxFailure(_ udid: String) async {
        SimulatorBootState.shared.forget(udid)
        // Not cancelled with the boot: a device outside its sandbox must not stay on.
        await Task { try? await self.shutdown(DeviceID(udid)) }.value
    }
}

extension SimulatorSandbox {
    struct Boot: Equatable, Sendable {
        let time: String
        let launcher: SimulatorBootState.Launcher
    }

    /// Only the boot observed on both sides of the check can receive its result.
    func confirmBoot(
        udid: String, state: SimulatorBootState = .shared, current: () -> Boot?, check: () async throws -> Void
    ) async throws {
        guard let boot = current() else { throw SimulatorSandboxFailure.noProcess }
        try await check()
        try Task.checkCancellation()
        guard current() == boot else { throw SimulatorSandboxFailure.noProcess }
        state.update(udid: udid, bootTime: boot.time) {
            $0.sandboxPorts = ports
            $0.checkedLauncher = boot.launcher
        }
        try requireVerifiedBoot(state.record(udid: udid, bootTime: boot.time))
    }

    /// A running simulator keeps the profile from its start, even if the worker's settings
    /// have changed. A new set of ports requires a new boot.
    func requireVerifiedBoot(_ record: SimulatorBootState.Record?) throws(SimulatorSandboxFailure) {
        guard record?.checkedLauncher != nil, let checked = record?.sandboxPorts, checked == ports else { throw .testNotRun }
    }

    /// What a device can do in the sandbox: `sandboxed` in addition, and without what the sandbox
    /// refuses (`docs/fleet-disposable-workers.md` has the table).
    static func capabilities(_ capabilities: DeviceCapabilities) -> DeviceCapabilities {
        capabilities.union(.sandboxed).subtracting(.logs)
    }

    static func offer(_ device: DeviceDescriptor) -> DeviceDescriptor {
        guard device.state == .shutdown else { return device }
        var device = device
        device.inventoryCapabilities = capabilities(device.inventoryCapabilities ?? [])
        return device
    }

    static func offer(_ blueprint: DeviceBlueprint) -> DeviceBlueprint {
        var blueprint = blueprint
        blueprint.capabilities = capabilities(blueprint.capabilities)
        return blueprint
    }
}
