import Foundation
import Observation
public import TetherWebInspector

/// The Web Views window's list: a device's inspectable pages grouped by app, refreshed while the
/// window is open, with what each row's button does.
@Observable @MainActor
public final class WebViewsModel {
    /// The pages of one app (Safari, or an app with inspectable web views).
    public struct AppGroup: Identifiable, Equatable, Sendable {
        public var id: String
        public var name: String
        public var pages: [WebInspectorPage]
    }

    public enum Content: Equatable, Sendable {
        /// The first listing has not come back yet.
        case loading
        case list([AppGroup])
        /// Nothing to inspect, and why.
        case empty(String)
        /// The simulator is shut down.
        case notRunning
        /// The simulator's web inspector service did not answer.
        case unavailable(String)
    }

    public let device: WebInspectorDevice
    public var deviceName: String
    public private(set) var content: Content = .loading
    /// Pages whose Web Inspector window is open: their button reads Show.
    public var openPageIDs: Set<String> = []
    /// Why the last Inspect did not open a window (the page is held by another inspector…).
    public var inspectError: String?

    /// Opens or shows the page's Web Inspector window; throws when it cannot.
    @ObservationIgnored public var inspect: (WebInspectorPage) async throws -> Void = { _ in }

    @ObservationIgnored private let service: any WebInspectorService
    @ObservationIgnored private let interval: Duration
    @ObservationIgnored private var refresher: Task<Void, Never>?
    public private(set) var isDeviceRunning: Bool

    public init(
        service: any WebInspectorService, device: WebInspectorDevice, deviceName: String, isDeviceRunning: Bool,
        refreshInterval: Duration = .seconds(2)
    ) {
        self.service = service
        self.device = device
        self.deviceName = deviceName
        self.isDeviceRunning = isDeviceRunning
        interval = refreshInterval
        if !isDeviceRunning { content = .notRunning }
    }

    /// The button on a page's row.
    public func buttonTitle(for page: WebInspectorPage) -> String {
        openPageIDs.contains(page.id) ? "Show" : "Inspect"
    }

    /// Whether another inspector (not one of Tether's windows) has the page.
    public func isHeldElsewhere(_ page: WebInspectorPage) -> Bool {
        page.isInUse && !openPageIDs.contains(page.id)
    }

    public func choose(_ page: WebInspectorPage) async {
        do {
            inspectError = nil
            try await inspect(page)
        } catch {
            inspectError = error.localizedDescription
        }
    }

    /// The device started or shut down.
    public func setDeviceRunning(_ running: Bool) {
        guard running != isDeviceRunning else { return }
        isDeviceRunning = running
        if running {
            content = .loading
            if refresher != nil { restart() }
        } else {
            content = .notRunning
        }
    }

    /// Lists the pages now.
    public func refresh() async {
        guard isDeviceRunning else {
            content = .notRunning
            return
        }
        do {
            let listing = try await service.listing(on: device)
            guard isDeviceRunning else { return }
            content = Self.content(of: listing)
        } catch is CancellationError {
        } catch WebInspectorError.serviceUnavailable(let reason) {
            content = .unavailable(reason)
        } catch {
            content = .unavailable(error.localizedDescription)
        }
    }

    /// Refreshes every `refreshInterval` until `stop()`: while the window is open.
    public func start() {
        guard refresher == nil else { return }
        restart()
    }

    public func stop() {
        refresher?.cancel()
        refresher = nil
    }

    private func restart() {
        refresher?.cancel()
        let interval = interval
        refresher = Task { [weak self] in
            while !Task.isCancelled {
                await self?.refresh()
                try? await Task.sleep(for: interval)
            }
        }
    }

    // MARK: Grouping

    static func content(of listing: WebInspectorListing) -> Content {
        let pages = listing.webViews
        guard !pages.isEmpty else { return .empty(emptyMessage) }
        var groups: [AppGroup] = []
        for page in pages {
            let key = page.bundleIdentifier ?? page.applicationIdentifier
            if let index = groups.firstIndex(where: { $0.id == key }) {
                groups[index].pages.append(page)
            } else {
                let name = page.isSafari ? "Safari" : (page.applicationName ?? page.bundleIdentifier ?? "App")
                groups.append(AppGroup(id: key, name: name, pages: [page]))
            }
        }
        // Safari first, then apps by name; pages in the order the device lists them.
        return .list(
            groups.sorted { a, b in
                let safari = (a.id == "com.apple.mobilesafari", b.id == "com.apple.mobilesafari")
                if safari.0 != safari.1 { return safari.0 }
                return a.name.localizedStandardCompare(b.name) == .orderedAscending
            })
    }

    /// The empty state's line, with what makes an app's web view show up.
    public static let emptyMessage =
        "Open a page in Safari, or an app with a web view. An app's web views appear only when it sets isInspectable."
}
