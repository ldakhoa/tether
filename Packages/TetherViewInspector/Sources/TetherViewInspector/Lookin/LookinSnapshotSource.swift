import CoreGraphics
import Foundation
import ImageIO
import Synchronization
public import TetherLookin

/// Snapshots of apps that embed LookinServer, on one device.
///
/// Lists the apps that answer (the window offers a picker when there are several), reads the
/// chosen one's hierarchy and the text of its labels and buttons, then each layer's own image,
/// which arrive after the wireframes are on screen. Details are LookinServer's attributes.
public final class LookinSnapshotSource: ViewSnapshotSource {
    private struct State {
        var apps: [String: LookinApp] = [:]
        /// Per target: each node's layer, which images and attributes are asked for by.
        var layers: [String: [String: LookinViewNode]] = [:]
    }

    private let service: any LookinService
    private let device: LookinDevice
    private let deviceName: String
    private let foregroundBundleIdentifier: (@Sendable () async throws -> String?)?
    private let state = Mutex(State())
    /// How many images are asked for at once.
    private let imageConcurrency: Int
    /// At most this many labels and buttons have their text read, so huge screens stay quick.
    static let textReadLimit = 300

    /// With a foreground lookup, inspect only the app on screen. A failed lookup leaves the
    /// server's own list available, for example when the device cannot report the foreground app.
    public init(
        service: any LookinService, device: LookinDevice, deviceName: String,
        foregroundBundleIdentifier: (@Sendable () async throws -> String?)? = nil, imageConcurrency: Int = 6
    ) {
        self.service = service
        self.device = device
        self.deviceName = deviceName
        self.foregroundBundleIdentifier = foregroundBundleIdentifier
        self.imageConcurrency = imageConcurrency
    }

    public func targets() async throws -> [ViewSnapshotTarget] {
        var apps: [LookinApp]
        do {
            apps = try await service.apps(on: device)
        } catch {
            throw Self.snapshotError(error, deviceName: deviceName)
        }
        if !apps.isEmpty, let foregroundBundleIdentifier {
            do {
                if let bundleID = try await foregroundBundleIdentifier() {
                    apps = apps.filter { $0.bundleIdentifier?.caseInsensitiveCompare(bundleID) == .orderedSame }
                } else {
                    apps = []
                }
            } catch let error as CancellationError {
                throw error
            } catch {
                // If the device can't tell, trust servers that report an active app.
                apps.removeAll(where: \.isInBackground)
            }
        }
        try Task.checkCancellation()
        guard !apps.isEmpty else {
            throw ViewSnapshotError.noTarget(LookinError.noServer(device: deviceName).errorDescription ?? "")
        }
        state.withLock { state in
            for app in apps { state.apps[app.id] = app }
        }
        return apps.map(Self.target)
    }

    static func target(_ app: LookinApp) -> ViewSnapshotTarget {
        let name = app.name ?? app.bundleIdentifier ?? "App on port \(app.port)"
        return ViewSnapshotTarget(
            id: app.id, stableKey: app.bundleIdentifier ?? name, name: name, detail: app.bundleIdentifier,
            isInBackground: app.isInBackground)
    }

    public func snapshot(of target: ViewSnapshotTarget) async throws -> ViewSnapshot {
        guard let app = state.withLock({ $0.apps[target.id] }) else {
            throw ViewSnapshotError.noTarget(LookinError.appNotFound(target.stableKey).errorDescription ?? "")
        }
        if app.isInBackground {
            throw ViewSnapshotError.inBackground(
                appName: target.name, message: LookinError.appInBackground(target.name).errorDescription ?? "")
        }
        do {
            let hierarchy = try await service.hierarchy(of: app)
            let texts = await readTexts(of: hierarchy, in: app)
            let snapshot = Self.snapshot(of: hierarchy, deviceName: deviceName, texts: texts, date: Date())
            var layers: [String: LookinViewNode] = [:]
            for placed in hierarchy.flattened() { layers[String(placed.node.id)] = placed.node }
            state.withLock { $0.layers[target.id] = layers }
            return snapshot
        } catch let error as CancellationError {
            throw error
        } catch {
            throw Self.snapshotError(error, deviceName: deviceName)
        }
    }

    public func images(for snapshot: ViewSnapshot, of target: ViewSnapshotTarget) -> AsyncStream<ViewSnapshotImage> {
        let (app, layers) = state.withLock { ($0.apps[target.id], $0.layers[target.id] ?? [:]) }
        guard let app else { return AsyncStream { $0.finish() } }
        // Visible nodes first, back to front; then hidden ones, in case they are shown.
        let wanted = snapshot.nodes
            .filter { $0.image == nil && $0.screenFrame.width >= 1 && $0.screenFrame.height >= 1 }
            .sorted { ($0.isEffectivelyHidden ? 1 : 0, $0.drawOrder) < ($1.isEffectivelyHidden ? 1 : 0, $1.drawOrder) }
            .compactMap { node -> (String, UInt64)? in
                guard let layer = layers[node.id], layer.canCaptureImage else { return nil }
                return (node.id, layer.layerOID)
            }
        return imageStream(wanted, scope: .layerOnly, in: app)
    }

    /// LookinServer draws a layer with its sublayers itself, so every node it can draw gets one.
    public func groupImages(for nodeIDs: [String], in snapshot: ViewSnapshot, of target: ViewSnapshotTarget)
        -> AsyncStream<ViewSnapshotImage>
    {
        let (app, layers) = state.withLock { ($0.apps[target.id], $0.layers[target.id] ?? [:]) }
        guard let app else { return AsyncStream { $0.finish() } }
        let wanted = nodeIDs.compactMap { id -> (String, UInt64)? in
            guard let node = snapshot.node(id: id), node.screenFrame.width >= 1, node.screenFrame.height >= 1,
                let layer = layers[id], layer.canCaptureImage
            else { return nil }
            return (id, layer.layerOID)
        }
        return imageStream(wanted, scope: .withSublayers, in: app)
    }

    /// The images of `wanted` (node id, layer) as they arrive, `imageConcurrency` at a time,
    /// leaving out the ones that fail. Finishes when all have been tried; stops asking when the
    /// stream is no longer read.
    private func imageStream(_ wanted: [(String, UInt64)], scope: LookinImageScope, in app: LookinApp)
        -> AsyncStream<ViewSnapshotImage>
    {
        let service = service
        let concurrency = max(1, imageConcurrency)
        return AsyncStream { continuation in
            let task = Task {
                await withTaskGroup(of: ViewSnapshotImage?.self) { group in
                    var iterator = wanted.makeIterator()
                    func add(_ item: (String, UInt64)) {
                        group.addTask {
                            guard let image = try? await service.image(of: app, layerOID: item.1, scope: scope),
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

    public func details(for node: ViewSnapshotNode, of target: ViewSnapshotTarget) async throws -> [ViewDetailSection] {
        let (app, layer) = state.withLock { ($0.apps[target.id], $0.layers[target.id]?[node.id]) }
        guard let app, let layer else {
            throw ViewSnapshotError.failed(LookinError.objectNotFound(UInt64(node.id) ?? 0).errorDescription ?? "")
        }
        do {
            let groups = try await service.attributes(of: app, layerOID: layer.layerOID)
            return LookinAttributeFormatter.sections(groups)
        } catch let error as CancellationError {
            throw error
        } catch {
            throw Self.snapshotError(error, deviceName: deviceName)
        }
    }

    // MARK: Converting

    /// The text labels, text fields and text views show, and buttons' titles, by node id.
    private func readTexts(of hierarchy: LookinHierarchy, in app: LookinApp) async -> [UInt64: String] {
        var requests: [(UInt64, LookinPropertyRequest)] = []
        for placed in hierarchy.flattened() {
            guard requests.count < Self.textReadLimit, let viewOID = placed.node.viewOID else { continue }
            switch ViewNodeKind.uiKit(classChain: placed.node.classChain) {
            case .label, .textField, .textView:
                requests.append((placed.node.id, LookinPropertyRequest(oid: viewOID, property: .text)))
            case .button:
                requests.append((placed.node.id, LookinPropertyRequest(oid: viewOID, property: .currentTitle)))
            default:
                break
            }
        }
        guard !requests.isEmpty, let values = try? await service.read(requests.map(\.1), in: app) else { return [:] }
        var texts: [UInt64: String] = [:]
        for (request, value) in zip(requests, values) {
            if let value, !value.isEmpty { texts[request.0] = value }
        }
        return texts
    }

    /// A snapshot of `hierarchy`, without images. `texts` are labels' and buttons' text by node id.
    static func snapshot(of hierarchy: LookinHierarchy, deviceName: String, texts: [UInt64: String], date: Date)
        -> ViewSnapshot
    {
        func convert(_ node: LookinViewNode) -> ViewSnapshotNode {
            var kind = ViewNodeKind.uiKit(classChain: node.classChain)
            if kind == .view, node.viewController != nil { kind = .controllerView }
            // LookinServer's tree says nothing of clipping, so only the screen clips its nodes.
            let draws = ViewSnapshotNode.likelyDrawsContent(
                kind: kind, className: node.className, backgroundAlpha: node.backgroundColor?.alpha,
                hasText: !(texts[node.id] ?? "").isEmpty)
            return ViewSnapshotNode(
                id: String(node.id), className: node.className, subtitle: subtitle(of: node, text: texts[node.id]),
                kind: kind, address: String(node.id), frame: node.frame,
                boundsOrigin: node.bounds.origin, isHidden: node.isHidden, alpha: node.alpha, drawsContent: draws,
                children: node.children.map(convert))
        }
        let app = hierarchy.app
        let roots = hierarchy.windows.map(convert)
        let size =
            app.screenSize
            ?? hierarchy.windows.reduce(CGRect.null) { $0.union($1.frame) }.size
        return ViewSnapshot(
            appName: app.name ?? app.bundleIdentifier ?? "App", deviceDescription: deviceName,
            screenSize: size.width > 0 ? size : CGSize(width: 390, height: 844), scale: app.screenScale ?? 3,
            captureDate: date, roots: roots)
    }

    /// The second line in the outline: what the app titled it, its text, the view controller it
    /// belongs to, or how its owner holds it.
    static func subtitle(of node: LookinViewNode, text: String?) -> String? {
        if let title = node.customTitle { return title }
        if let text { return text.replacingOccurrences(of: "\n", with: " ") }
        if let controller = node.viewController { return controller.className }
        if let ivar = node.ivarNames.first { return ivar.split(separator: ".").last.map(String.init) ?? ivar }
        return node.specialTrace
    }

    static func cgImage(png: Data) -> CGImage? {
        guard let source = CGImageSourceCreateWithData(png as CFData, nil) else { return nil }
        return CGImageSourceCreateImageAtIndex(source, 0, nil)
    }

    static func snapshotError(_ error: any Error, deviceName: String) -> any Error {
        if error is CancellationError || error is ViewSnapshotError { return error }
        guard let lookin = error as? LookinError else { return ViewSnapshotError.failed(error.localizedDescription) }
        let message = lookin.errorDescription ?? "\(lookin)"
        switch lookin {
        case .noServer, .appNotFound: return ViewSnapshotError.noTarget(message)
        case .appInBackground(let name): return ViewSnapshotError.inBackground(appName: name, message: message)
        default: return ViewSnapshotError.failed(message)
        }
    }
}
