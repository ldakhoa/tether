import AppKit
import SwiftUI
import TetherCore

/// One request in full: a summary, then the request's or the response's headers and body.
struct NetworkRequestDetail: View {
    @Bindable var model: NetworkModel
    let request: NetworkRequest

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header
            if request.kind != .tunnel {
                Picker("Part", selection: $model.detailPart) {
                    Text("Request").tag(NetworkBodyPart.request)
                    Text("Response").tag(NetworkBodyPart.response)
                }
                .pickerStyle(.segmented)
                .labelsHidden()
                .controlSize(.small)
                .padding(.horizontal, 10)
                .padding(.bottom, 8)
            }
            Divider()
            if let message = model.errorMessage {
                ErrorBanner(message: message) { model.errorMessage = nil }
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    summary
                    if let conditions = request.conditions {
                        Notice(
                            systemImage: "tortoise.fill",
                            tint: .orange,
                            text: "Network conditions: \(conditions). Tether slowed or failed this on purpose; the timings include it."
                        )
                    }
                    if request.kind == .tunnel {
                        Notice(
                            systemImage: "lock.fill",
                            tint: .secondary,
                            text: "Tether passed this encrypted connection through without reading it. The device doesn’t trust Tether’s certificate yet, the app pins its own certificate, or the host is excluded from capture."
                        )
                    } else {
                        if case .failed(let message) = request.state {
                            Notice(systemImage: "xmark.octagon.fill", tint: .red, text: message)
                        }
                        HeadersSection(headers: headers)
                        BodySection(model: model, request: request, part: model.detailPart)
                    }
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 10)
            }
        }
    }

    private var headers: [NetworkHeader] {
        model.detailPart == .request ? request.requestHeaders : request.responseHeaders
    }

    private var header: some View {
        HStack(spacing: 6) {
            Button {
                model.clearSelection()
            } label: {
                Label("Requests", systemImage: "chevron.left")
            }
            .buttonStyle(.borderless)
            .help("Back to the list")
            Spacer()
            ControlGroup {
                RequestCopyActions(model: model, request: request)
                Button("Save Body…", systemImage: "square.and.arrow.down") { saveBody() }
                    .help("Save the \(model.detailPart.rawValue) body to a file")
                    .disabled(request.kind == .tunnel || bodySize == 0)
            }
            .labelStyle(.iconOnly)
            .fixedSize()
        }
        .controlSize(.small)
        .padding(.horizontal, 10)
        .padding(.top, 10)
        .padding(.bottom, 8)
    }

    private var bodySize: Int64 {
        model.detailPart == .request ? request.requestBodySize : request.responseBodySize
    }

    private var summary: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Text(request.method)
                    .font(.headline.monospaced())
                Text(request.statusDescription)
                    .font(.headline)
                    .foregroundStyle(request.status == nil && request.kind != .tunnel ? AnyShapeStyle(.secondary) : request.statusTint)
                    .lineLimit(1)
            }
            Text(request.url)
                .font(.caption.monospaced())
                .textSelection(.enabled)
                .lineLimit(1...6)
                .fixedSize(horizontal: false, vertical: true)
            Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 10, verticalSpacing: 3) {
                if let duration = request.duration {
                    fact("Duration", NetworkFormat.duration(duration))
                }
                if request.kind != .tunnel {
                    fact("Request", NetworkFormat.byteCount(request.requestBodySize))
                    fact("Response", request.status == nil ? "—" : NetworkFormat.byteCount(request.responseBodySize))
                }
                if let version = request.httpVersion {
                    fact("Protocol", version)
                }
                fact("Started", request.startedAt.formatted(date: .abbreviated, time: .standard))
            }
            .font(.caption)
        }
    }

    private func fact(_ name: String, _ value: String) -> some View {
        GridRow {
            Text(name)
                .foregroundStyle(.secondary)
                .gridColumnAlignment(.trailing)
            Text(value)
                .monospacedDigit()
                .textSelection(.enabled)
                .lineLimit(1)
        }
    }

    private func saveBody() {
        let part = model.detailPart
        var contentType = part == .request ? request.requestHeader("Content-Type") : request.responseHeader("Content-Type")
        if case .loaded(let body?) = model.bodyState(part, of: request.id) { contentType = body.contentType ?? contentType }
        let name = NetworkModel.suggestedFileName(for: part, contentType: contentType)
        guard let url = Files.chooseSaveLocation(suggestedName: name) else { return }
        Task { await model.saveBody(part, of: request.id, to: url) }
    }
}

/// A tinted box with a symbol and one or two sentences.
private struct Notice: View {
    let systemImage: String
    let tint: Color
    let text: String

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Image(systemName: systemImage)
                .foregroundStyle(tint)
                .accessibilityHidden(true)
            Text(text)
                .font(.callout)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(8)
        .background(tint.opacity(0.12), in: .rect(cornerRadius: 6))
    }
}

/// A caption above a card, with an optional button at the trailing edge.
private struct SectionTitle<Accessory: View>: View {
    let title: String
    @ViewBuilder var accessory: Accessory

    var body: some View {
        HStack(spacing: 6) {
            Text(title)
                .font(.subheadline.weight(.medium))
                .foregroundStyle(.secondary)
                .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 4)
            accessory
                .font(.caption)
                .foregroundStyle(.secondary)
        }
        .padding(.leading, 4)
    }
}

// MARK: - Headers

private struct HeadersSection: View {
    let headers: [NetworkHeader]

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            SectionTitle(title: "Headers") {
                if !headers.isEmpty {
                    Button("Copy All Headers", systemImage: "doc.on.doc") {
                        Pasteboard.copy(headers.map { "\($0.name): \($0.value)" }.joined(separator: "\n"))
                    }
                    .labelStyle(.iconOnly)
                    .buttonStyle(.borderless)
                    .controlSize(.small)
                    .help("Copy all headers")
                }
            }
            if headers.isEmpty {
                Text("No headers")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .padding(.leading, 4)
            } else {
                InspectorCard {
                    ForEach(Array(headers.enumerated()), id: \.offset) { index, header in
                        if index > 0 { RowDivider() }
                        HeaderRow(header: header)
                    }
                }
            }
        }
    }
}

private struct HeaderRow: View {
    let header: NetworkHeader

    var body: some View {
        HStack(alignment: .top, spacing: 6) {
            VStack(alignment: .leading, spacing: 1) {
                Text(header.name)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                Text(header.value)
                    .font(.caption.monospaced())
                    .textSelection(.enabled)
                    .lineLimit(1...4)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Button("Copy \(header.name)", systemImage: "doc.on.doc") { Pasteboard.copy(header.value) }
                .labelStyle(.iconOnly)
                .buttonStyle(.borderless)
                .controlSize(.mini)
                .foregroundStyle(.tertiary)
                .help("Copy the value")
        }
        .padding(.vertical, 6)
        .contextMenu {
            Button("Copy Value") { Pasteboard.copy(header.value) }
            Button("Copy Header") { Pasteboard.copy("\(header.name): \(header.value)") }
        }
    }
}

// MARK: - Body

private struct BodySection: View {
    let model: NetworkModel
    let request: NetworkRequest
    let part: NetworkBodyPart

    /// Bodies longer than this are shown cut, so a large response stays quick to show.
    private static let displayLimit = 200_000

    private struct LoadKey: Hashable {
        let id: NetworkRequest.ID
        let part: NetworkBodyPart
        let state: NetworkRequest.State
        let size: Int64
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            SectionTitle(title: "Body") {
                if size > 0 { Text(NetworkFormat.byteCount(size)).monospacedDigit() }
            }
            content
        }
        .task(id: LoadKey(id: request.id, part: part, state: request.state, size: size)) {
            guard size > 0 || part == .response && request.status != nil else { return }
            await model.loadBody(part, of: request.id)
        }
    }

    private var size: Int64 {
        part == .request ? request.requestBodySize : request.responseBodySize
    }

    @ViewBuilder
    private var content: some View {
        let state = model.bodyState(part, of: request.id)
        if part == .response && request.status == nil {
            placeholder(request.state == .pending ? "Waiting for the response…" : "No response")
        } else if size == 0 && state == nil {
            placeholder("No body")
        } else {
            switch state {
            case .loading, nil:
                ProgressView()
                    .controlSize(.small)
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 12)
            case .failed(let message):
                Notice(systemImage: "exclamationmark.triangle.fill", tint: .orange, text: message)
            case .loaded(nil):
                placeholder("No body")
            case .loaded(let body?):
                if body.data.isEmpty {
                    placeholder("No body")
                } else {
                    loaded(body)
                }
            }
        }
    }

    @ViewBuilder
    private func loaded(_ body: NetworkBody) -> some View {
        let fallbackType = part == .request ? request.requestHeader("Content-Type") : request.responseHeader("Content-Type")
        VStack(alignment: .leading, spacing: 6) {
            if body.isTruncated {
                Label("Only the first \(NetworkFormat.byteCount(Int64(body.data.count))) were captured.", systemImage: "scissors")
                    .font(.caption)
                    .foregroundStyle(.orange)
            }
            switch NetworkFormat.content(of: body, fallbackContentType: fallbackType) {
            case .json(let text), .text(let text):
                BodyText(text: text, limit: Self.displayLimit)
            case .image(let data):
                if let image = NSImage(data: data) {
                    VStack(alignment: .leading, spacing: 4) {
                        Image(nsImage: image)
                            .resizable()
                            .scaledToFit()
                            .frame(maxWidth: min(image.size.width, 280), maxHeight: 240, alignment: .leading)
                            .accessibilityLabel("Image body")
                        Text("\(Int(image.size.width)) × \(Int(image.size.height)) · \(NetworkFormat.byteCount(Int64(data.count)))")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(8)
                    .background(.fill.quaternary, in: .rect(cornerRadius: 12))
                } else {
                    binary(data.count, NetworkFormat.mediaType(body.contentType ?? fallbackType) ?? "image")
                }
            case .binary(let count, let type):
                binary(count, type)
            }
        }
    }

    private func binary(_ count: Int, _ type: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "doc.zipper")
                .foregroundStyle(.secondary)
                .accessibilityHidden(true)
            Text("\(count.formatted()) bytes of \(type)")
                .font(.callout)
                .lineLimit(2)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button("Save…") { save() }
                .controlSize(.small)
        }
        .padding(10)
        .background(.fill.quaternary, in: .rect(cornerRadius: 12))
    }

    private func placeholder(_ text: String) -> some View {
        Text(text)
            .font(.callout)
            .foregroundStyle(.secondary)
            .padding(.leading, 4)
    }

    private func save() {
        var contentType = part == .request ? request.requestHeader("Content-Type") : request.responseHeader("Content-Type")
        if case .loaded(let body?) = model.bodyState(part, of: request.id) { contentType = body.contentType ?? contentType }
        guard let url = Files.chooseSaveLocation(
            suggestedName: NetworkModel.suggestedFileName(for: part, contentType: contentType)
        ) else { return }
        Task { await model.saveBody(part, of: request.id, to: url) }
    }
}

/// Selectable monospaced text in a card, cut at `limit` characters.
private struct BodyText: View {
    let text: String
    let limit: Int

    var body: some View {
        let isCut = text.count > limit
        VStack(alignment: .leading, spacing: 6) {
            Text(isCut ? String(text.prefix(limit)) : text)
                .font(.caption.monospaced())
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
            if isCut {
                Text("Showing the first \(limit.formatted()) characters. Save the body to see all of it.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(8)
        .background(.fill.quaternary, in: .rect(cornerRadius: 12))
    }
}
