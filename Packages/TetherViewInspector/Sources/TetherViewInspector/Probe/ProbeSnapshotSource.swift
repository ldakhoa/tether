import CoreGraphics
import Foundation
import ImageIO
import Synchronization
public import TetherViewProbe

/// Snapshots of apps Tether launched with its view probe on an iOS simulator: the app needs no
/// SDK, since the probe is inserted when Tether launches it (see `ProbeRelauncher`).
///
/// Lists the probed apps that are in front (when it can tell which app is), reads the chosen
/// one's hierarchy, then each layer's own image, which arrive after the wireframes are on screen.
/// Group images are the probe's layer images with their sublayers; an app whose probe predates
/// them gets none, and the canvas composes its own. Details are the probe's property groups, then
/// the view's Auto Layout state and constraints.
public final class ProbeSnapshotSource: ViewSnapshotSource {
    /// The bundle id of the app in front; nil when no app is (the Home Screen). Throws when it
    /// cannot be told, and then every probed app is offered.
    public typealias ForegroundBundleIdentifier = @Sendable () async throws -> String?

    private struct State {
        var apps: [String: ViewProbeApp] = [:]
        /// Per target: each node's layer id and superview, by node id.
        var nodes: [String: [String: ProbeNodeInfo]] = [:]
        /// Per app (one process): whether its probe draws layers with their sublayers, once known.
        /// A probe from before the `sublayers` flag answers with the layer alone.
        var drawsGroups: [String: Bool] = [:]
    }

    struct ProbeNodeInfo: Sendable {
        var id: UInt64
        var layerID: UInt64
        var parentID: UInt64?
    }

    private let service: any ViewProbeService
    private let device: ViewProbeDevice
    private let deviceName: String
    private let foregroundBundleIdentifier: ForegroundBundleIdentifier?
    private let imageConcurrency: Int
    private let state = Mutex(State())

    public init(
        service: any ViewProbeService, device: ViewProbeDevice, deviceName: String,
        foregroundBundleIdentifier: ForegroundBundleIdentifier? = nil, imageConcurrency: Int = 6
    ) {
        self.service = service
        self.device = device
        self.deviceName = deviceName
        self.foregroundBundleIdentifier = foregroundBundleIdentifier
        self.imageConcurrency = imageConcurrency
    }

    public func targets() async throws -> [ViewSnapshotTarget] {
        var apps: [ViewProbeApp]
        do {
            apps = try await service.apps(on: device)
        } catch let error as CancellationError {
            throw error
        } catch {
            // Nothing to list (no probe has ever run on this device, say): let the next
            // source show what it can, with the probe's reason.
            throw ViewSnapshotError.noTarget((error as? LocalizedError)?.errorDescription ?? error.localizedDescription)
        }
        // Outer nil: the app in front could not be told; inner nil: no app is in front.
        var front: String??
        if let foregroundBundleIdentifier {
            do {
                front = .some(try await foregroundBundleIdentifier())
            } catch let error as CancellationError {
                throw error
            } catch {
                front = nil
            }
        }
        if let front {
            // Only the app in front: another app's probe answering from the background would
            // hide what is on the screen.
            guard let bundleID = front else {
                throw ViewSnapshotError.noTarget("No app is in front on \(deviceName).")
            }
            apps = apps.filter { $0.bundleIdentifier.caseInsensitiveCompare(bundleID) == .orderedSame }
            guard !apps.isEmpty else {
                throw ViewSnapshotError.noTarget(ViewProbeError.notLaunchedWithProbe(bundleID).errorDescription ?? "")
            }
        }
        guard !apps.isEmpty else {
            throw ViewSnapshotError.noTarget("No app on \(deviceName) was launched by Tether with its view probe.")
        }
        // The newest process of each app.
        var newest: [String: ViewProbeApp] = [:]
        for app in apps {
            let key = app.bundleIdentifier.lowercased()
            if let other = newest[key], (other.startedAt ?? .distantPast) >= (app.startedAt ?? .distantPast) { continue }
            newest[key] = app
        }
        let chosen = newest.values.sorted { ($0.startedAt ?? .distantPast) > ($1.startedAt ?? .distantPast) }
        state.withLock { state in
            for app in chosen { state.apps[app.id] = app }
        }
        return chosen.map(Self.target)
    }

    static func target(_ app: ViewProbeApp) -> ViewSnapshotTarget {
        ViewSnapshotTarget(
            id: app.id, stableKey: app.bundleIdentifier, name: app.displayName, detail: app.bundleIdentifier,
            isInBackground: isAsleep(app))
    }

    /// In the background, or not answering (suspended by iOS or paused in a debugger).
    static func isAsleep(_ app: ViewProbeApp) -> Bool {
        app.state == .background || app.state == .notResponding
    }

    public func snapshot(of target: ViewSnapshotTarget) async throws -> ViewSnapshot {
        guard let app = state.withLock({ $0.apps[target.id] }) else {
            throw ViewSnapshotError.noTarget(ViewProbeError.notLaunchedWithProbe(target.stableKey).errorDescription ?? "")
        }
        if Self.isAsleep(app) {
            throw ViewSnapshotError.inBackground(
                appName: app.displayName, message: ViewProbeError.appNotResponding(app.displayName).errorDescription ?? "")
        }
        do {
            let hierarchy = try await service.hierarchy(of: app)
            let snapshot = Self.snapshot(of: hierarchy, deviceName: deviceName, date: Date())
            var nodes: [String: ProbeNodeInfo] = [:]
            for placed in hierarchy.flattened() {
                nodes[String(placed.node.id)] = ProbeNodeInfo(
                    id: placed.node.id, layerID: placed.node.layerID, parentID: placed.parentID)
            }
            state.withLock { $0.nodes[target.id] = nodes }
            return snapshot
        } catch let error as CancellationError {
            throw error
        } catch {
            throw Self.snapshotError(error)
        }
    }

    public func images(for snapshot: ViewSnapshot, of target: ViewSnapshotTarget) -> AsyncStream<ViewSnapshotImage> {
        let (app, nodes) = state.withLock { ($0.apps[target.id], $0.nodes[target.id] ?? [:]) }
        guard let app else { return AsyncStream { $0.finish() } }
        // Visible nodes first, back to front; then hidden ones, in case they are shown.
        let wanted = snapshot.nodes
            .filter { $0.image == nil && $0.screenFrame.width >= 1 && $0.screenFrame.height >= 1 }
            .sorted { ($0.isEffectivelyHidden ? 1 : 0, $0.drawOrder) < ($1.isEffectivelyHidden ? 1 : 0, $1.drawOrder) }
            .compactMap { node -> (String, UInt64)? in nodes[node.id].map { (node.id, $0.layerID) } }
        let service = service
        let concurrency = max(1, imageConcurrency)
        return AsyncStream { continuation in
            let task = Task {
                await withTaskGroup(of: ViewSnapshotImage?.self) { group in
                    var iterator = wanted.makeIterator()
                    func add(_ item: (String, UInt64)) {
                        group.addTask {
                            guard let image = try? await service.layerImage(of: app, layerID: item.1),
                                let decoded = Self.cgImage(png: image.png)
                            else { return nil }
                            return ViewSnapshotImage(nodeID: item.0, image: decoded)
                        }
                    }
                    for _ in 0..<concurrency { if let item = iterator.next() { add(item) } }
                    for await image in group {
                        if Task.isCancelled { break }
                        if let image { continuation.yield(image) }
                        if let item = iterator.next() { add(item) }
                    }
                    group.cancelAll()
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    /// Each node's layer drawn by the probe with its sublayers. The first answer tells whether the
    /// app's probe can (an older one draws the layer alone and does not say it drew sublayers):
    /// until it is known, one node is asked alone; when it cannot, the stream finishes without
    /// an image and the app is not asked again.
    public func groupImages(for nodeIDs: [String], in snapshot: ViewSnapshot, of target: ViewSnapshotTarget)
        -> AsyncStream<ViewSnapshotImage>
    {
        let (app, nodes, drawsGroups) = state.withLock { state in
            (state.apps[target.id], state.nodes[target.id] ?? [:], state.apps[target.id].flatMap { state.drawsGroups[$0.id] })
        }
        guard let app, drawsGroups != false else { return AsyncStream { $0.finish() } }
        let wanted = nodeIDs.compactMap { id -> (String, UInt64)? in
            guard let node = snapshot.node(id: id), node.screenFrame.width >= 1, node.screenFrame.height >= 1,
                let info = nodes[id]
            else { return nil }
            return (id, info.layerID)
        }
        guard !wanted.isEmpty else { return AsyncStream { $0.finish() } }
        let service = service
        let concurrency = max(1, imageConcurrency)

        /// The node's group image; nil when drawing failed or the probe drew the layer alone,
        /// which it then remembers.
        @Sendable func draw(_ item: (String, UInt64)) async -> ViewSnapshotImage? {
            guard let image = try? await service.layerImage(of: app, layerID: item.1, sublayers: true) else { return nil }
            self.state.withLock { $0.drawsGroups[app.id] = image.includesSublayers }
            guard image.includesSublayers, let decoded = Self.cgImage(png: image.png) else { return nil }
            return ViewSnapshotImage(nodeID: item.0, image: decoded)
        }

        return AsyncStream { continuation in
            let task = Task {
                var remaining = wanted[...]
                // Until the probe has answered once, ask one node alone, so an older probe is
                // asked only once.
                while self.state.withLock({ $0.drawsGroups[app.id] }) == nil, let item = remaining.popFirst() {
                    if Task.isCancelled { break }
                    if let image = await draw(item) { continuation.yield(image) }
                }
                guard !Task.isCancelled, self.state.withLock({ $0.drawsGroups[app.id] }) == true else {
                    continuation.finish()
                    return
                }
                await withTaskGroup(of: ViewSnapshotImage?.self) { group in
                    var iterator = remaining.makeIterator()
                    func add(_ item: (String, UInt64)) { group.addTask { await draw(item) } }
                    for _ in 0..<concurrency { if let item = iterator.next() { add(item) } }
                    for await image in group {
                        if Task.isCancelled { break }
                        if let image { continuation.yield(image) }
                        if let item = iterator.next() { add(item) }
                    }
                    group.cancelAll()
                }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    public func details(for node: ViewSnapshotNode, of target: ViewSnapshotTarget) async throws -> [ViewDetailSection] {
        let (app, nodes) = state.withLock { ($0.apps[target.id], $0.nodes[target.id] ?? [:]) }
        guard let app, let info = nodes[node.id] else {
            throw ViewSnapshotError.failed(ViewProbeError.objectNotFound(UInt64(node.id) ?? 0).errorDescription ?? "")
        }
        do {
            let details = try await service.details(of: app, id: info.id)
            let known = Set(nodes.keys)
            return ProbeDetailFormatter.sections(details) { id in
                let key = String(id)
                return known.contains(key) ? key : nil
            }
        } catch let error as CancellationError {
            throw error
        } catch {
            throw Self.snapshotError(error)
        }
    }

    // MARK: Converting

    /// A snapshot of `hierarchy`, without images.
    static func snapshot(of hierarchy: ViewProbeHierarchy, deviceName: String, date: Date) -> ViewSnapshot {
        func convert(_ node: ViewProbeNode) -> ViewSnapshotNode {
            let kind = kind(of: node)
            let draws = ViewSnapshotNode.likelyDrawsContent(
                kind: kind, className: node.className, backgroundAlpha: node.backgroundColor?.alpha,
                hasText: !(node.text ?? "").isEmpty)
            return ViewSnapshotNode(
                id: String(node.id), className: node.name, subtitle: subtitle(of: node), kind: kind,
                address: String(node.id), frame: node.frame, boundsOrigin: node.bounds.origin, isHidden: node.isHidden,
                alpha: node.alpha, clipsToBounds: node.clipsToBounds, drawsContent: draws,
                children: node.children.map(convert))
        }
        let app = hierarchy.app
        let roots = hierarchy.windows.map(convert)
        let size = app.screenSize ?? hierarchy.windows.reduce(CGRect.null) { $0.union($1.frame) }.size
        return ViewSnapshot(
            appName: app.displayName, deviceDescription: deviceName,
            screenSize: size.width > 0 ? size : CGSize(width: 390, height: 844), scale: app.screenScale ?? 3,
            captureDate: date, roots: roots)
    }

    /// SwiftUI's hosting views and what it draws with get their own symbol; everything else is
    /// known by its UIKit class or superclass.
    static func kind(of node: ViewProbeNode) -> ViewNodeKind {
        if node.swiftUIRole == .hostingView || node.swiftUIRole == .content { return .swiftUI }
        if node.kind == .layer { return .layer }
        var kind = ViewNodeKind.uiKit(classChain: node.classChain)
        if kind == .view, node.viewController != nil { kind = .controllerView }
        return kind
    }

    /// The second line in the outline: the node's text, what accessibility calls it, its
    /// placeholder, the view controller it belongs to, or its accessibility identifier.
    static func subtitle(of node: ViewProbeNode) -> String? {
        let candidates: [String?] = [
            node.text, node.accessibilityLabel, node.placeholder, node.viewController?.name, node.accessibilityIdentifier,
        ]
        guard let text = candidates.compactMap({ $0 }).first(where: { !$0.isEmpty }) else { return nil }
        return text.replacingOccurrences(of: "\n", with: " ")
    }

    static func cgImage(png: Data) -> CGImage? {
        guard let source = CGImageSourceCreateWithData(png as CFData, nil) else { return nil }
        return CGImageSourceCreateImageAtIndex(source, 0, nil)
    }

    /// The probe's errors as the window's states, with the probe's sentences.
    static func snapshotError(_ error: any Error) -> any Error {
        if error is CancellationError || error is ViewSnapshotError { return error }
        guard let probe = error as? ViewProbeError else { return ViewSnapshotError.failed(error.localizedDescription) }
        let message = probe.errorDescription ?? "\(probe)"
        switch probe {
        case .notLaunchedWithProbe, .appNotRunning: return ViewSnapshotError.noTarget(message)
        case .appNotResponding(let name): return ViewSnapshotError.inBackground(appName: name, message: message)
        default: return ViewSnapshotError.failed(message)
        }
    }
}
