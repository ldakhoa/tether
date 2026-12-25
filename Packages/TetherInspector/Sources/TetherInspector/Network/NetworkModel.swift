import Foundation
import Observation
import TetherCore

/// State and actions behind the Network tab: one device's captured requests, its capture
/// status and the request open in the detail view.
@Observable @MainActor
public final class NetworkModel {
    /// One step of setting up a phone by hand, with how far it has got.
    public struct SetupStep: Identifiable, Hashable, Sendable {
        public enum Kind: String, Sendable, CaseIterable {
            /// Wi-Fi proxy pointed at this Mac.
            case proxy
            /// Tether's certificate downloaded and installed as a profile.
            case installCertificate
            /// Full trust turned on for the certificate.
            case trustCertificate
        }

        public enum State: Hashable, Sendable {
            case done
            /// The first step not done yet.
            case current
            case pending
            /// The phone refused the certificate.
            case warning
        }

        public let kind: Kind
        public let state: State
        public var id: Kind { kind }
    }

    /// A body ready to show.
    public enum BodyContent: Hashable, Sendable {
        case json(String)
        case text(String)
        case image(Data)
        /// Neither text nor an image: its size and media type.
        case binary(Int, String)
    }

    /// Where a body is in loading.
    public enum BodyState: Hashable, Sendable {
        case loading
        /// Nil when the request has no such body.
        case loaded(NetworkBody?)
        case failed(String)
    }

    private struct BodyKey: Hashable {
        let id: NetworkRequest.ID
        let part: NetworkBodyPart
    }

    public let session: any DeviceSession
    public let service: any NetworkCaptureService

    public private(set) var status: NetworkCaptureStatus
    /// Every request recorded, oldest first.
    public private(set) var requests: [NetworkRequest] = []
    public private(set) var isStarting = false
    public private(set) var isStopping = false
    /// Why the last start failed, shown next to the Start button.
    public var startErrorMessage: String?
    public var errorMessage: String?

    /// Text the URL, host, method or status code must contain.
    public var filterText = ""
    /// Shows only failed requests and 4xx and 5xx responses.
    public var showsErrorsOnly = false
    public private(set) var isPaused = false
    /// Whether the view keeps the newest request in sight. The view turns it off when the person
    /// scrolls up, and on again when they scroll back to the bottom.
    public var followsNewRequests = true

    public private(set) var selectedRequestID: NetworkRequest.ID?
    /// The part the detail view shows.
    public var detailPart: NetworkBodyPart = .response

    /// The list as it was when paused; nil while live.
    private var frozenRequests: [NetworkRequest]?
    private var indexByID: [NetworkRequest.ID: Int] = [:]
    private var bodies: [BodyKey: BodyState] = [:]
    /// The person's choice to show or hide the setup guide; nil follows `needsSetup`.
    private var setupGuideChoice: Bool?

    // Network conditions. The draft is what the card shows; `status.conditions` is what applies.

    /// The preset, or custom values, the Conditions card has chosen.
    public internal(set) var conditionsChoice: ConditionsChoice = .preset(.threeG)
    /// The custom values as typed; empty means none (no latency, no limit, no failures).
    public var customLatencyText = ""
    public var customDownloadText = ""
    public var customUploadText = ""
    public var customFailureText = ""
    /// Host patterns, separated by commas or spaces; empty for every host.
    public var conditionsHostsText = ""
    public internal(set) var isApplyingConditions = false
    /// Why the conditions could not be applied, shown under the card.
    public var conditionsErrorMessage: String?

    public init(session: any DeviceSession, service: any NetworkCaptureService) {
        self.session = session
        self.service = service
        status = NetworkCaptureStatus(
            deviceID: session.device.id,
            routing: session is any NetworkRoutingSession ? .automatic : .manual
        )
    }

    public var deviceID: DeviceID { session.device.id }

    // MARK: Lists

    /// The requests shown: frozen while paused, filtered, oldest first.
    public var visibleRequests: [NetworkRequest] {
        let source = frozenRequests ?? requests
        let query = filterText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty || showsErrorsOnly else { return source }
        return source.filter { request in
            if showsErrorsOnly && !request.isError { return false }
            return query.isEmpty || Self.matches(request, query)
        }
    }

    /// True when a filter hides some requests.
    public var isFiltering: Bool {
        showsErrorsOnly || !filterText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// Requests recorded since the list was paused.
    public var pendingCount: Int {
        guard let frozenRequests else { return 0 }
        let frozenIDs = Set(frozenRequests.map(\.id))
        return requests.reduce(0) { $0 + (frozenIDs.contains($1.id) ? 0 : 1) }
    }

    public var selectedRequest: NetworkRequest? {
        selectedRequestID.flatMap(request(withID:))
    }

    public func request(withID id: NetworkRequest.ID) -> NetworkRequest? {
        indexByID[id].map { requests[$0] }
    }

    static func matches(_ request: NetworkRequest, _ query: String) -> Bool {
        request.url.localizedStandardContains(query)
            || request.host.localizedStandardContains(query)
            || request.method.localizedCaseInsensitiveCompare(query) == .orderedSame
            || request.status.map { String($0).hasPrefix(query) } ?? false
    }

    // MARK: Setup

    /// True while a phone still has to be put on the proxy or made to trust the certificate.
    public var needsSetup: Bool {
        status.routing == .manual && status.isCapturing
            && !(status.hasSeenTraffic && status.certificateTrust == .trusted)
    }

    public var isSetupGuideVisible: Bool {
        status.routing == .manual && status.isCapturing && (setupGuideChoice ?? needsSetup)
    }

    public func showSetupGuide() { setupGuideChoice = true }
    public func hideSetupGuide() { setupGuideChoice = false }

    public var setupSteps: [SetupStep] { Self.setupSteps(for: status) }

    /// The three setup steps for a phone, from what the proxy has seen.
    public static func setupSteps(for status: NetworkCaptureStatus) -> [SetupStep] {
        let trusted = status.certificateTrust == .trusted
        let done: [SetupStep.Kind: Bool] = [
            .proxy: status.hasSeenTraffic || trusted,
            .installCertificate: trusted || status.hasDownloadedCertificate,
            .trustCertificate: trusted,
        ]
        var foundCurrent = false
        return SetupStep.Kind.allCases.map { kind in
            if done[kind] == true { return SetupStep(kind: kind, state: .done) }
            if kind == .trustCertificate && status.certificateTrust == .rejected {
                foundCurrent = true
                return SetupStep(kind: kind, state: .warning)
            }
            defer { foundCurrent = true }
            return SetupStep(kind: kind, state: foundCurrent ? .pending : .current)
        }
    }

    /// True for a simulator that has not sent anything yet: a relaunch can help with existing connections or fallback routing.
    /// An Android emulator's apps follow the proxy setting without one.
    public var showsRelaunchHint: Bool {
        status.routing == .automatic && status.isCapturing && !status.hasSeenTraffic
            && session.device.platform != .android
    }

    /// The step a person must do on an Android emulator before HTTPS can be read, while it is
    /// still needed: Tether could not trust its certificate there, and nothing has been read yet.
    public var certificateStepToShow: String? {
        guard status.routing == .automatic, status.isCapturing, status.certificateTrust != .trusted else { return nil }
        return status.certificateStep
    }

    // MARK: Running

    /// Follows the device's capture status and requests until the task is cancelled.
    public func run() async {
        let statusUpdates = service.statusUpdates(for: deviceID)
        let events = service.events(for: deviceID)
        let statusTask = Task {
            for await status in statusUpdates { apply(status) }
        }
        await withTaskCancellationHandler {
            for await event in events { apply(event) }
        } onCancel: {
            statusTask.cancel()
        }
        statusTask.cancel()
    }

    public func apply(_ status: NetworkCaptureStatus) {
        if status.isCapturing != self.status.isCapturing { setupGuideChoice = nil }
        if status.conditions != self.status.conditions { syncConditionsDraft(with: status.conditions) }
        self.status = status
    }

    public func apply(_ event: NetworkEvent) {
        switch event {
        case .snapshot(let all):
            requests = all
            rebuildIndex()
            bodies = [:]
            if frozenRequests != nil { frozenRequests = all }
            if let id = selectedRequestID, indexByID[id] == nil { clearSelection() }
        case .request(let request):
            if let index = indexByID[request.id] {
                requests[index] = request
                dropBodies(of: request.id)
            } else {
                indexByID[request.id] = requests.count
                requests.append(request)
            }
        case .removed(let ids):
            let removed = Set(ids)
            requests.removeAll { removed.contains($0.id) }
            frozenRequests?.removeAll { removed.contains($0.id) }
            rebuildIndex()
            for id in removed { dropBodies(of: id) }
            if let id = selectedRequestID, removed.contains(id) { clearSelection() }
        }
    }

    private func rebuildIndex() {
        indexByID = Dictionary(uniqueKeysWithValues: requests.enumerated().map { ($1.id, $0) })
    }

    // MARK: Capture

    public func startCapture() async {
        guard !isStarting else { return }
        isStarting = true
        startErrorMessage = nil
        defer { isStarting = false }
        do {
            apply(try await service.startCapture(on: session))
        } catch is CancellationError {
        } catch {
            startErrorMessage = describe(error)
        }
    }

    public func stopCapture() async {
        guard !isStopping else { return }
        isStopping = true
        defer { isStopping = false }
        do {
            try await service.stopCapture(deviceID: deviceID)
            var stopped = status
            stopped.isCapturing = false
            apply(stopped)
        } catch is CancellationError {
        } catch {
            errorMessage = describe(error)
        }
    }

    public func pause() {
        guard !isPaused else { return }
        isPaused = true
        frozenRequests = requests
    }

    /// Shows everything recorded while paused.
    public func resume() {
        isPaused = false
        frozenRequests = nil
    }

    /// Forgets every request recorded for the device.
    public func clear() async {
        requests = []
        indexByID = [:]
        bodies = [:]
        if frozenRequests != nil { frozenRequests = [] }
        clearSelection()
        await service.clear(deviceID: deviceID)
    }

    // MARK: Detail

    public func select(_ id: NetworkRequest.ID?) {
        selectedRequestID = id
        detailPart = .response
    }

    public func clearSelection() {
        selectedRequestID = nil
    }

    public func bodyState(_ part: NetworkBodyPart, of id: NetworkRequest.ID) -> BodyState? {
        bodies[BodyKey(id: id, part: part)]
    }

    /// Fetches a body once; later calls reuse it until the request changes.
    public func loadBody(_ part: NetworkBodyPart, of id: NetworkRequest.ID) async {
        let key = BodyKey(id: id, part: part)
        switch bodies[key] {
        case .loading, .loaded: return
        case .failed, nil: break
        }
        bodies[key] = .loading
        do {
            let body = try await service.body(part, of: id)
            if bodies[key] == .loading { bodies[key] = .loaded(body) }
        } catch is CancellationError {
            if bodies[key] == .loading { bodies[key] = nil }
        } catch {
            if bodies[key] == .loading { bodies[key] = .failed(describe(error)) }
        }
    }

    private func dropBodies(of id: NetworkRequest.ID) {
        for part in NetworkBodyPart.allCases { bodies[BodyKey(id: id, part: part)] = nil }
    }

    // MARK: Actions

    /// A `curl` command for the request, or nil with `errorMessage` set.
    public func curlCommand(for id: NetworkRequest.ID) async -> String? {
        do {
            return try await service.curlCommand(for: id)
        } catch {
            errorMessage = describe(error)
            return nil
        }
    }

    /// Saves the shown requests as a HAR file: all of them, or only those the filter lets through.
    /// A file at `url` stays as it was until the new one is complete, unless its folder takes no
    /// new file: then it is written in place.
    public func exportHAR(to url: URL) async {
        let ids = isFiltering ? visibleRequests.map(\.id) : nil
        let target = url.resolvingSymlinksInPath()
        do {
            guard let partial = try Self.partialFile(beside: target) else {
                try await service.exportHAR(deviceID: deviceID, requestIDs: ids, to: target)
                return
            }
            defer { try? FileManager.default.removeItem(at: partial) }
            try await service.exportHAR(deviceID: deviceID, requestIDs: ids, to: partial)
            let (from, to) = (partial.path(percentEncoded: false), target.path(percentEncoded: false))
            if let mode = Self.permissions(of: target) { chmod(from, mode) }
            guard rename(from, to) == 0 else { throw Self.lastError }
        } catch let error as POSIXError {
            errorMessage = describe(Self.savingError(error, url))
        } catch {
            errorMessage = describe(error)
        }
    }

    /// Creates an empty file to fill before it replaces `target`; nil when Tether may not create
    /// one there, which can be so although it may write `target` itself.
    private static func partialFile(beside target: URL) throws -> URL? {
        let partial = target.deletingLastPathComponent().appending(path: ".tether-\(UUID().uuidString).partial")
        // No more open to others than the file it replaces, and writable until it is complete.
        let mode = permissions(of: target).map { $0 | S_IWUSR } ?? 0o666
        let descriptor = open(partial.path(percentEncoded: false), O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, mode)
        guard descriptor >= 0 else {
            let error = lastError
            if error.code == .EACCES || error.code == .EPERM { return nil }
            throw error
        }
        close(descriptor)
        return partial
    }

    private static func permissions(of file: URL) -> mode_t? {
        let attributes = try? FileManager.default.attributesOfItem(atPath: file.path(percentEncoded: false))
        return (attributes?[.posixPermissions] as? NSNumber)?.uint16Value
    }

    private static var lastError: POSIXError { POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO) }

    /// The error Foundation gives when it cannot save a file, whose text names the file.
    private static func savingError(_ error: POSIXError, _ url: URL) -> CocoaError {
        let code: CocoaError.Code =
            switch error.code {
            case .EACCES, .EPERM: .fileWriteNoPermission
            case .ENOSPC, .EDQUOT: .fileWriteOutOfSpace
            case .EROFS: .fileWriteVolumeReadOnly
            case .ENOENT: .fileNoSuchFile
            default: .fileWriteUnknown
            }
        var details: [String: Any] = [
            NSFilePathErrorKey: url.path(percentEncoded: false), NSUnderlyingErrorKey: error,
        ]
        // As Foundation words it when the folder to save in is missing.
        if code == .fileNoSuchFile { details["NSUserStringVariant"] = ["Folder"] }
        return CocoaError(code, userInfo: details)
    }

    /// Writes a body to `url`, fetching it when it is not loaded yet.
    public func saveBody(_ part: NetworkBodyPart, of id: NetworkRequest.ID, to url: URL) async {
        do {
            let body: NetworkBody?
            if case .loaded(let loaded) = bodyState(part, of: id) {
                body = loaded
            } else {
                body = try await service.body(part, of: id)
            }
            guard let body else {
                errorMessage = "The request has no \(part.rawValue) body."
                return
            }
            try body.data.write(to: url, options: .atomic)
        } catch {
            errorMessage = describe(error)
        }
    }

    /// "response.json": a file name for a body, from its media type.
    public static func suggestedFileName(for part: NetworkBodyPart, contentType: String?) -> String {
        let ext = NetworkFormat.mediaType(contentType).flatMap(NetworkFormat.fileExtension(forMediaType:)) ?? "bin"
        return "\(part.rawValue).\(ext)"
    }
}
