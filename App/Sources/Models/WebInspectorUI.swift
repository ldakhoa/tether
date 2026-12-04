import AppKit
import Foundation
import Observation
import TetherAgent
import TetherCore
import TetherWebInspector
import TetherWebInspectorWindows

/// Inspect Web Views… and `open_web_inspector`: the Web Views and Web Inspector windows for
/// simulator web views, over the same inspector service the agent's web view tools use (a page
/// takes one inspector connection, which the service shares). Also says which mirrors show the
/// picking pointer, while a page's inspect mode is on.
@Observable
@MainActor
final class WebInspectorUI {
    @ObservationIgnored let service: any WebInspectorService
    @ObservationIgnored private let registry: DeviceRegistry
    @ObservationIgnored private var madeWindows: WebInspectorWindows?
    /// The devices whose page has inspect mode on (the front end's picker, or ⇧⌘C).
    private(set) var pickingDevices: Set<DeviceID> = []
    /// The mirror's element picker per device, while its page is in inspect mode.
    @ObservationIgnored private var pickers: [DeviceID: WebElementPickerTool] = [:]

    init(service: any WebInspectorService, registry: DeviceRegistry) {
        self.service = service
        self.registry = registry
    }

    /// The windows, made the first time they are needed.
    var windows: WebInspectorWindows {
        if let madeWindows { return madeWindows }
        let windows = WebInspectorWindows(service: service)
        windows.onInspectModeChange = { [weak self] device, enabled in
            let id = DeviceID(device.udid)
            if enabled {
                self?.pickingDevices.insert(id)
            } else {
                self?.pickingDevices.remove(id)
                self?.pickers[id] = nil
            }
        }
        madeWindows = windows
        return windows
    }

    /// Whether the mirror of `device` shows the picking pointer.
    func isPicking(on device: DeviceID) -> Bool {
        pickingDevices.contains(device)
    }

    /// The pointer tool the device's mirror takes while its page is in inspect mode: it highlights
    /// the element under the pointer on the device and draws its box on the mirror, and a click
    /// picks it. Nil while not picking.
    func picker(for device: DeviceID) -> (any CanvasPointerTool)? {
        guard pickingDevices.contains(device) else { return nil }
        if let picker = pickers[device] { return picker }
        let inspected = WebInspectorDevice(simulator: device.rawValue)
        let picker = WebElementPickerTool(
            highlight: { [weak self] point in
                guard let self else { return nil }
                return await self.windows.highlight(at: point, on: inspected, contentFrame: self.contentFrame(of: device))?
                    .screenRect
            },
            pick: { [weak self] point in
                guard let self else { return }
                if !(await self.windows.pick(at: point, on: inspected, contentFrame: self.contentFrame(of: device))) {
                    NSSound.beep()
                }
            })
        pickers[device] = picker
        return picker
    }

    /// Finds where the page's web view is on the device's screen from its accessibility tree, as
    /// the web view tools do.
    private func contentFrame(of device: DeviceID) -> WebInspectorWindows.ContentFrameLookup {
        let registry = registry
        return { page, viewport in
            guard let session = try? await registry.session(for: device), session.capabilities.contains(.uiTree),
                let tree = try? await session.uiTree()
            else { return nil }
            return await WebViewScreenFrame.frame(in: tree, viewport: viewport, page: page)
        }
    }

    /// Whether Tether can inspect the device's web views: a booted iPhone or iPad simulator.
    static func canInspect(_ device: DeviceDescriptor) -> Bool {
        isSupported(device) && device.isBooted
    }

    /// Whether the device is one whose web views Tether can inspect when it runs.
    static func isSupported(_ device: DeviceDescriptor) -> Bool {
        device.kind == .simulator && (device.platform == .iOS || device.platform == .iPadOS)
    }

    /// Opens the device's Web Views window, or brings it forward.
    func showWebViews(of device: DeviceDescriptor) {
        windows.showWebViews(
            device: WebInspectorDevice(simulator: device.id.rawValue), deviceName: device.name,
            isRunning: device.isBooted)
    }

    /// A device started or shut down; an open Web Views window follows.
    func deviceChanged(_ device: DeviceDescriptor) {
        guard Self.isSupported(device), let madeWindows else { return }
        madeWindows.deviceChanged(WebInspectorDevice(simulator: device.id.rawValue), isRunning: device.isBooted)
    }

    /// `open_web_inspector`: opens the inspector window for the page `query` names and returns
    /// its title. Errors are sentences for the agent.
    func open(_ query: String?, on device: DeviceDescriptor) async throws -> String {
        guard Self.isSupported(device) else {
            throw WebInspectorUIRefusal(
                "\(device.name) is not an iPhone or iPad simulator; the Web Inspector window works on simulators for now.")
        }
        guard device.isBooted else {
            throw WebInspectorUIRefusal("\(device.name) is not running; boot_device starts it.")
        }
        let listing = try await service.listing(on: WebInspectorDevice(simulator: device.id.rawValue))
        let page = try WebPageQuery.page(query, in: listing)
        return try await windows.inspect(page, deviceName: device.name)
    }
}

/// Why the Web Inspector window could not open, as a sentence.
struct WebInspectorUIRefusal: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}
