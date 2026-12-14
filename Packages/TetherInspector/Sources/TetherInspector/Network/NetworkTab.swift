import SwiftUI
import TetherCore

/// The Network tab: app metrics on iOS simulators and HTTP and HTTPS capture through the proxy.
///
/// To show only the proxy, pass an existing model with `init(model:)`. When creating the tab
/// with `init(session:service:)`, put `.id(session.device.id)` on the view.
public struct NetworkTab: View {
    private enum Mode: String, CaseIterable {
        case metrics = "App Metrics"
        case proxy = "Proxy"
    }

    @State private var proxy: NetworkModel?
    @State private var metrics: NetworkMetricsModel?
    @State private var mode: Mode

    public init(model: NetworkModel) {
        _proxy = State(initialValue: model)
        _metrics = State(initialValue: nil)
        _mode = State(initialValue: .proxy)
    }

    /// `startsOnProxy` opens on the proxy's requests where the tab offers app metrics too.
    public init(session: any DeviceSession, service: (any NetworkCaptureService)?, startsOnProxy: Bool = false) {
        let supportsMetrics = session.device.kind == .simulator && session.device.platform == .iOS
            && session.capabilities.contains(.logs)
        _proxy = State(initialValue: service.map { NetworkModel(session: session, service: $0) })
        _metrics = State(initialValue: supportsMetrics ? NetworkMetricsModel(session: session) : nil)
        _mode = State(initialValue: supportsMetrics && !(startsOnProxy && service != nil) ? .metrics : .proxy)
    }

    public var body: some View {
        let captureID = metrics?.captureID
        VStack(spacing: 0) {
            if metrics != nil, proxy != nil {
                Picker("Capture Mode", selection: $mode) {
                    ForEach(Mode.allCases, id: \.self) { option in
                        Text(option.rawValue).tag(option)
                    }
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .padding(.horizontal, 10)
                .padding(.vertical, 8)
                Divider()
            }
            switch mode {
            case .metrics:
                if let metrics { NetworkMetricsView(model: metrics) }
            case .proxy:
                if let proxy {
                    NetworkContent(model: proxy)
                } else {
                    ContentUnavailableView("Network Capture Unavailable", systemImage: "network")
                }
            }
        }
        .task(id: captureID) {
            if let captureID { await metrics?.run(captureID) }
        }
    }
}

private struct NetworkContent: View {
    @Bindable var model: NetworkModel

    var body: some View {
        VStack(spacing: 0) {
            if let request = model.selectedRequest {
                NetworkRequestDetail(model: model, request: request)
            } else if model.isSetupGuideVisible {
                NetworkSetupGuide(model: model)
                Divider()
                NetworkStatusBar(model: model)
            } else if !model.status.isCapturing && model.requests.isEmpty {
                NotCapturingView(model: model)
            } else {
                NetworkRequestList(model: model)
            }
        }
        .task { await model.run() }
    }
}

// MARK: - Not capturing

private struct NotCapturingView: View {
    let model: NetworkModel

    var body: some View {
        ContentUnavailableView {
            Label("Network Capture", systemImage: "network")
        } description: {
            Text(description)
        } actions: {
            VStack(spacing: 10) {
                Button {
                    Task { await model.startCapture() }
                } label: {
                    if model.isStarting {
                        ProgressView().controlSize(.small)
                    } else {
                        Text("Start Capture")
                    }
                }
                .buttonStyle(.borderedProminent)
                .disabled(model.isStarting)
                if let message = model.startErrorMessage {
                    Label(message, systemImage: "exclamationmark.triangle.fill")
                        .font(.callout)
                        .foregroundStyle(.orange)
                        .multilineTextAlignment(.leading)
                        .textSelection(.enabled)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var description: String {
        if model.status.routing == .automatic && model.session.device.platform == .android {
            if model.session.device.kind == .physical {
                return "Records the HTTP and HTTPS requests apps on \(model.session.device.kindPhrase) make, tunneled over ADB reverse to a proxy on this Mac while capturing. Tether copies its certificate to Downloads so you can trust it as a user CA."
            }
            return "Records the HTTP and HTTPS requests apps on \(model.session.device.kindPhrase) make, through a proxy on this Mac that Android’s proxy setting points to while capturing. Tether adds its certificate to the emulator’s system certificates when the system image allows it, so HTTPS is read in apps that trust them."
        }
        if model.status.routing == .automatic {
            return "Records the HTTP and HTTPS requests apps on \(model.session.device.kindPhrase) make, through a proxy on this Mac."
        }
        return "Records the HTTP and HTTPS requests apps on \(model.session.device.kindPhrase) make, once you point its Wi-Fi at a proxy on this Mac."
    }
}

// MARK: - Request list

private struct NetworkRequestList: View {
    @Bindable var model: NetworkModel
    @State private var isAtBottom = true

    var body: some View {
        VStack(spacing: 0) {
            NetworkToolbar(model: model)
            Divider()
            if let message = model.startErrorMessage {
                ErrorBanner(message: message) { model.startErrorMessage = nil }
            }
            if let message = model.errorMessage {
                ErrorBanner(message: message) { model.errorMessage = nil }
            }
            if model.showsRelaunchHint {
                RelaunchHint()
            }
            if let step = model.certificateStepToShow {
                CertificateStepHint(step: step)
            }
            if model.status.isCapturing {
                NetworkConditionsCard(model: model)
                Divider()
            }
            list
            Divider()
            NetworkStatusBar(model: model)
        }
    }

    @ViewBuilder
    private var list: some View {
        let requests = model.visibleRequests
        if requests.isEmpty {
            emptyState
        } else {
            ScrollViewReader { proxy in
                List(requests) { request in
                    NetworkRequestRow(request: request)
                        .id(request.id)
                        .contentShape(.rect)
                        .onTapGesture { model.select(request.id) }
                        .accessibilityAddTraits(.isButton)
                        .accessibilityAction { model.select(request.id) }
                        .contextMenu { RequestCopyActions(model: model, request: request) }
                        .listRowInsets(EdgeInsets(top: 3, leading: 8, bottom: 3, trailing: 8))
                }
                .listStyle(.plain)
                .onScrollGeometryChange(for: Bool.self) { geometry in
                    geometry.contentOffset.y + geometry.containerSize.height >= geometry.contentSize.height - 24
                } action: { _, atBottom in
                    isAtBottom = atBottom
                }
                .onScrollPhaseChange { _, phase in
                    // Only the person's own scrolling changes following, not requests arriving.
                    if phase == .interacting || phase == .decelerating {
                        if !isAtBottom { model.followsNewRequests = false }
                    } else if phase == .idle, isAtBottom, !model.followsNewRequests {
                        model.followsNewRequests = true
                    }
                }
                .onChange(of: requests.last?.id) { _, id in
                    if let id, model.followsNewRequests { proxy.scrollTo(id, anchor: .bottom) }
                }
                .onAppear {
                    if let id = requests.last?.id { proxy.scrollTo(id, anchor: .bottom) }
                }
            }
        }
    }

    @ViewBuilder
    private var emptyState: some View {
        Group {
            if model.isFiltering {
                ContentUnavailableView(
                    "No Results",
                    systemImage: "magnifyingglass",
                    description: Text(model.showsErrorsOnly && model.filterText.isEmpty
                        ? "No request failed."
                        : "No request matches the filter.")
                )
            } else if model.status.isCapturing {
                ContentUnavailableView(
                    "Waiting for Requests",
                    systemImage: "network",
                    description: Text(model.isPaused
                        ? "The list is paused."
                        : "Requests appear here as \(model.session.device.name) makes them.")
                )
            } else {
                ContentUnavailableView("No Requests", systemImage: "network")
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

private struct NetworkToolbar: View {
    @Bindable var model: NetworkModel

    var body: some View {
        HStack(spacing: 6) {
            InspectorFilterField(text: $model.filterText)
            Group {
                Toggle("Errors Only", systemImage: "exclamationmark.triangle", isOn: $model.showsErrorsOnly)
                    .toggleStyle(.button)
                    .inspectorToggleTint(isOn: model.showsErrorsOnly)
                    .help("Show only failed requests and error responses")
                if model.isPaused {
                    Button("Resume", systemImage: "play.fill") { model.resume() }
                        .help("Resume the list")
                } else {
                    Button("Pause", systemImage: "pause.fill") { model.pause() }
                        .help("Pause the list")
                }
                Button("Clear", systemImage: "trash") {
                    Task { await model.clear() }
                }
                .help("Forget the requests recorded so far")
                .disabled(model.requests.isEmpty)
                Button("Export HAR…", systemImage: "square.and.arrow.up") { exportHAR() }
                    .help(model.isFiltering ? "Save the requests shown as a HAR file" : "Save the requests as a HAR file")
                    .disabled(model.visibleRequests.isEmpty)
                if model.status.routing == .manual && model.status.isCapturing {
                    Button(
                        "Phone Setup",
                        systemImage: model.session.device.platform == .android ? "smartphone" : "iphone.gen3"
                    ) { model.showSetupGuide() }
                        .help("Show how to set up the device")
                }
                CaptureButton(model: model)
            }
            .inspectorIconButtons()
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 10)
    }

    private func exportHAR() {
        let name = "\(model.session.device.name).har"
        guard let url = Files.chooseSaveLocation(suggestedName: name) else { return }
        Task { await model.exportHAR(to: url) }
    }
}

/// Stop while capturing, Start otherwise.
struct CaptureButton: View {
    let model: NetworkModel

    var body: some View {
        if model.status.isCapturing {
            Button("Stop Capture", systemImage: "stop.fill") {
                Task { await model.stopCapture() }
            }
            .help("Stop capturing; what was recorded stays")
            .disabled(model.isStopping)
        } else {
            Button("Start Capture", systemImage: "record.circle") {
                Task { await model.startCapture() }
            }
            .help("Start capturing")
            .disabled(model.isStarting)
        }
    }
}

/// What a person must do on an Android emulator whose system image does not let Tether trust
/// its certificate, in the sentence the session wrote.
private struct CertificateStepHint: View {
    let step: String

    var body: some View {
        Label {
            Text(step)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)
        } icon: {
            Image(systemName: "lock.trianglebadge.exclamationmark")
                .foregroundStyle(.orange)
        }
        .font(.caption)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background(.orange.opacity(0.1))
        .accessibilityElement(children: .combine)
    }
}

private struct RelaunchHint: View {
    var body: some View {
        Label("If an app’s traffic is missing, try relaunching it.", systemImage: "info.circle")
            .font(.caption)
            .foregroundStyle(.secondary)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
    }
}

/// "Capturing" or "Paused · 3 new", and how many requests are shown.
struct NetworkStatusBar: View {
    let model: NetworkModel

    var body: some View {
        HStack(spacing: 6) {
            Circle()
                .fill(model.isPaused ? Color.orange : model.status.isCapturing ? Color.green : Color.secondary)
                .frame(width: 6, height: 6)
                .accessibilityHidden(true)
            Text(statusText)
                .lineLimit(1)
            Spacer(minLength: 4)
            Text(countText)
                .monospacedDigit()
                .lineLimit(1)
        }
        .font(.caption)
        .foregroundStyle(.secondary)
        .padding(.horizontal, 10)
        .padding(.vertical, 5)
    }

    private var statusText: String {
        if model.isPaused {
            let pending = model.pendingCount
            return pending == 0 ? "Paused" : "Paused · \(pending.formatted()) new"
        }
        guard model.status.isCapturing else { return "Not capturing" }
        return model.status.conditions.map { "Capturing · \($0.label)" } ?? "Capturing"
    }

    private var countText: String {
        let total = model.requests.count
        let noun = total == 1 ? "request" : "requests"
        guard model.isFiltering || model.isPaused else { return "\(total.formatted()) \(noun)" }
        return "\(model.visibleRequests.count.formatted()) of \(total.formatted())"
    }
}

// MARK: - Row

struct NetworkRequestRow: View {
    let request: NetworkRequest

    var body: some View {
        HStack(alignment: .top, spacing: 6) {
            NetworkStatusBadge(request: request)
                .frame(width: 30, alignment: .leading)
            VStack(alignment: .leading, spacing: 1) {
                HStack(alignment: .firstTextBaseline, spacing: 5) {
                    Text(request.method)
                        .font(.caption.monospaced().weight(.semibold))
                        .lineLimit(1)
                        .fixedSize()
                    Text(request.host)
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
                Text(request.kind == .tunnel ? "Not decrypted" : request.pathAndQuery)
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            VStack(alignment: .trailing, spacing: 1) {
                HStack(spacing: 3) {
                    if request.conditions != nil {
                        Image(systemName: "tortoise.fill")
                            .foregroundStyle(.orange)
                            .imageScale(.small)
                    }
                    Text(durationText)
                }
                Text(sizeText)
            }
            .font(.caption)
            .foregroundStyle(.secondary)
            .monospacedDigit()
            .lineLimit(1)
            .fixedSize()
            .padding(.top, 1)
        }
        .font(.callout)
        .help(request.conditions.map { "\(request.url)\nNetwork conditions: \($0)" } ?? request.url)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(accessibilityText)
    }

    private var durationText: String {
        request.duration.map(NetworkFormat.duration) ?? ""
    }

    private var sizeText: String {
        guard request.kind != .tunnel, request.status != nil else { return "" }
        return NetworkFormat.byteCount(request.responseBodySize)
    }

    private var accessibilityText: String {
        var parts = ["\(request.method) \(request.host)", request.kind == .tunnel ? "not decrypted" : request.pathAndQuery]
        parts.append(request.statusDescription)
        if !durationText.isEmpty { parts.append(durationText) }
        if !sizeText.isEmpty { parts.append(sizeText) }
        if let conditions = request.conditions { parts.append("slowed by network conditions: \(conditions)") }
        return parts.joined(separator: ", ")
    }
}

/// The status code in its colour, a spinner while waiting, a lock for an unread tunnel.
struct NetworkStatusBadge: View {
    let request: NetworkRequest

    var body: some View {
        Group {
            if request.kind == .tunnel {
                Image(systemName: "lock.fill")
                    .foregroundStyle(.secondary)
            } else if case .failed = request.state {
                Image(systemName: "xmark.octagon.fill")
                    .foregroundStyle(.red)
            } else if let status = request.status {
                Text(String(status))
                    .font(.caption.monospaced().weight(.semibold))
                    .foregroundStyle(request.statusTint)
            } else {
                ProgressView()
                    .controlSize(.mini)
            }
        }
        .font(.caption)
        .accessibilityHidden(true)
    }
}

extension NetworkRequest {
    /// 2xx green, 3xx secondary, 4xx orange, 5xx and failures red.
    var statusTint: AnyShapeStyle {
        if case .failed = state { return AnyShapeStyle(Color.red) }
        switch status ?? 0 {
        case 200..<300: return AnyShapeStyle(Color.green)
        case 400..<500: return AnyShapeStyle(Color.orange)
        case 500...: return AnyShapeStyle(Color.red)
        default: return AnyShapeStyle(.secondary)
        }
    }

    /// "200 OK"-style wording for a row or the detail: "Status 404", "Failed", "Pending".
    var statusDescription: String {
        if kind == .tunnel { return "Encrypted, not read" }
        switch state {
        case .failed: return "Failed"
        case .pending: return "Pending"
        case .receiving, .completed:
            guard let status else { return "Pending" }
            return Self.reasonPhrases[status].map { "\(status) \($0)" } ?? String(status)
        }
    }

    /// The usual reason phrases; Foundation's own read oddly ("200 No Error").
    private static let reasonPhrases: [Int: String] = [
        101: "Switching Protocols", 200: "OK", 201: "Created", 202: "Accepted", 204: "No Content",
        206: "Partial Content", 301: "Moved Permanently", 302: "Found", 303: "See Other", 304: "Not Modified",
        307: "Temporary Redirect", 308: "Permanent Redirect", 400: "Bad Request", 401: "Unauthorized",
        403: "Forbidden", 404: "Not Found", 405: "Method Not Allowed", 408: "Request Timeout", 409: "Conflict",
        410: "Gone", 413: "Content Too Large", 415: "Unsupported Media Type", 422: "Unprocessable Content",
        429: "Too Many Requests", 500: "Internal Server Error", 501: "Not Implemented", 502: "Bad Gateway",
        503: "Service Unavailable", 504: "Gateway Timeout",
    ]
}

/// Copy URL and Copy as cURL, for a context menu or a detail toolbar.
struct RequestCopyActions: View {
    let model: NetworkModel
    let request: NetworkRequest

    var body: some View {
        Button("Copy URL", systemImage: "link") { Pasteboard.copy(request.url) }
            .help("Copy the URL")
        Button("Copy as cURL", systemImage: "terminal") {
            Task {
                if let command = await model.curlCommand(for: request.id) { Pasteboard.copy(command) }
            }
        }
        .help("Copy a curl command that repeats the request")
        .disabled(request.kind == .tunnel)
    }
}
