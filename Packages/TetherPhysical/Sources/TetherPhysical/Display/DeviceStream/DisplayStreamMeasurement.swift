import Foundation
import TetherCore

extension PhysicalDeviceBackend {
    /// Streams a device's main display over the CoreDevice display stream without a session or a
    /// window, and reports what was negotiated and measured every second. Behind
    /// `tether-physical stream`, for trying the stream on a device by itself.
    ///
    /// The stream stops when `seconds` have passed, when the task is cancelled, and — through the
    /// helper — when this process ends for any reason.
    public func measureDisplayStream(
        of id: DeviceID, profile: DeviceStreamProfile, seconds: Double, timings: FileHandle? = nil, record: FileHandle? = nil,
        report: @escaping @Sendable (_ answer: DeviceStreamAnswer?, _ statistics: DeviceStreamStatistics?) -> Void
    ) async throws -> Bool {
        guard let helper = deviceCtl.panelPreview else {
            throw DeviceError.operationFailed("tether-panel-preview is not next to this executable.")
        }
        let devices = try await deviceCtl.run(["list", "devices"], as: DeviceListResult.self, operation: "locate the video tunnel",
                                              timeout: .seconds(10))
        guard let listed = devices.devices.first(where: { $0.identifier == id.rawValue }) else { throw DeviceError.deviceNotFound(id.rawValue) }
        guard PhysicalMapping.offersDisplayStream(features: listed.featureIdentifiers) else {
            throw DeviceError.unsupported("The CoreDevice display stream (the device does not list startmediastream)")
        }
        guard let address = PhysicalMapping.tunnelAddress(of: listed) else {
            throw DeviceError.operationFailed("The device has no CoreDevice tunnel address; connect it and try again.")
        }
        let displays = try await deviceCtl.run(["device", "info", "displays", "--device", id.rawValue], as: DisplaysResult.self,
                                               operation: "read the display", timeout: .seconds(30))
        guard let display = displays.primary?.displayId else { throw DeviceError.operationFailed("The device listed no display.") }
        let info = PhysicalMapping.displayInfo(displays)
        let ledger = Tether.identity.cachesDirectory().appending(path: "DisplayStreams/\(id.rawValue)")
        let starter = HelperStreamStarter(helper: helper, arguments: ["--stream", id.rawValue, "display=\(display)"],
                                          options: ["--profile", profile.rawValue, "--ledger", ledger.path])
        let monitor = DeviceStreamMonitor(timings: timings, record: record)
        let connection = DeviceStreamConnection(
            address: address, starter: starter,
            screen: info.map { PanelResolution(width: Int($0.pixelSize.width), height: Int($0.pixelSize.height)) }, monitor: monitor)
        let deadline = HostClock.now + seconds
        let reporter = Task {
            while !Task.isCancelled {
                do { try await Task.sleep(for: .seconds(1)) } catch { return }
                report(monitor.answer, monitor.statistics)
            }
        }
        defer { reporter.cancel() }
        let shown = await connection.run(attached: { HostClock.now < deadline }) { _ in true }
        report(monitor.answer, monitor.statistics)
        return shown
    }
}
