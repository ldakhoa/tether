import SwiftUI
import TetherCore

/// The live log: filter controls, a bounded list of lines, pause, clear and follow.
struct LogSection: View {
    @Bindable var model: LogStreamModel
    @State private var selection = Set<LogLine.ID>()
    @State private var isAtBottom = true
    @State private var hasStarted = false

    var body: some View {
        VStack(spacing: 0) {
            controls
            Divider()
            if let message = model.errorMessage {
                ErrorBanner(message: message) { model.errorMessage = nil }
            }
            lines
            Divider()
            statusBar
        }
        .task(id: model.filter) {
            // Wait for typing to settle before reconnecting with the new filter.
            if hasStarted {
                try? await Task.sleep(for: .milliseconds(350))
                if Task.isCancelled { return }
            }
            hasStarted = true
            await model.run()
        }
    }

    private var controls: some View {
        let platform = model.session.device.platform
        return VStack(spacing: 6) {
            HStack(spacing: 6) {
                TextField(
                    model.isAndroid ? "Package or Tag" : "Process",
                    text: $model.process,
                    prompt: Text(model.isAndroid ? "Package or Tag" : "Process")
                )
                    .textFieldStyle(.roundedBorder)
                    .frame(minWidth: 60)
                Picker("Level", selection: $model.minimumLevel) {
                    ForEach(LogLevel.allCases, id: \.self) { level in
                        Text(level.title(for: platform)).tag(level)
                    }
                }
                .labelsHidden()
                .fixedSize()
                .help("Lowest level shown")
            }
            HStack(spacing: 6) {
                SearchField("Message Contains", text: $model.text)
                Group {
                    if model.isPaused {
                        Button("Resume", systemImage: "play.fill") { model.resume() }
                            .help(model.isAndroid ? "Resume logcat" : "Resume the log")
                    } else {
                        Button("Pause", systemImage: "pause.fill") { model.pause() }
                            .help(model.isAndroid ? "Pause logcat" : "Pause the log")
                    }
                    Button("Clear", systemImage: "trash") {
                        selection = []
                        model.clear()
                    }
                    .help("Clear the lines shown")
                    Toggle("Follow", systemImage: "arrow.down.to.line", isOn: $model.followsNewLines)
                        .toggleStyle(.button)
                        .help("Keep the newest line in sight")
                }
                .labelStyle(.iconOnly)
                .buttonStyle(.borderless)
            }
        }
        .controlSize(.small)
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
    }

    @ViewBuilder
    private var lines: some View {
        if model.lines.isEmpty {
            ContentUnavailableView(
                model.isLive
                    ? (model.isAndroid ? "Waiting for Logcat" : "Waiting for Log Lines")
                    : (model.isAndroid ? "No Logcat Lines" : "No Log Lines"),
                systemImage: "text.alignleft",
                description: Text(model.isPaused
                    ? (model.isAndroid ? "Logcat is paused." : "The log is paused.")
                    : "Lines matching the filter appear here as the device writes them.")
            )
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ScrollViewReader { proxy in
                List(model.lines, selection: $selection) { line in
                    LogRow(line: line, platform: model.session.device.platform)
                        .id(line.id)
                        .listRowInsets(EdgeInsets(top: 1, leading: 6, bottom: 1, trailing: 6))
                }
                .listStyle(.plain)
                .environment(\.defaultMinListRowHeight, 14)
                .contextMenu(forSelectionType: LogLine.ID.self) { ids in
                    Button("Copy") { Pasteboard.copy(model.text(of: ids)) }
                        .disabled(ids.isEmpty)
                }
                .onCopyCommand {
                    let text = model.text(of: selection)
                    return text.isEmpty ? [] : [NSItemProvider(object: text as NSString)]
                }
                .onScrollGeometryChange(for: Bool.self) { geometry in
                    geometry.contentOffset.y + geometry.containerSize.height >= geometry.contentSize.height - 24
                } action: { _, atBottom in
                    isAtBottom = atBottom
                }
                .onScrollPhaseChange { _, phase in
                    // Only the person's own scrolling changes Follow, not lines arriving.
                    if phase == .interacting || phase == .decelerating {
                        if !isAtBottom { model.followsNewLines = false }
                    } else if phase == .idle, isAtBottom, !model.followsNewLines {
                        model.followsNewLines = true
                    }
                }
                .onChange(of: model.lines.last?.id) { _, id in
                    if let id, model.followsNewLines { proxy.scrollTo(id, anchor: .bottom) }
                }
                .onChange(of: model.followsNewLines) { _, follows in
                    if follows, let id = model.lines.last?.id { proxy.scrollTo(id, anchor: .bottom) }
                }
                .onAppear {
                    if let id = model.lines.last?.id { proxy.scrollTo(id, anchor: .bottom) }
                }
            }
        }
    }

    private var statusBar: some View {
        HStack(spacing: 6) {
            Circle()
                .fill(model.isPaused ? Color.orange : model.isLive ? Color.green : Color.secondary)
                .frame(width: 6, height: 6)
                .accessibilityHidden(true)
            Text(statusText)
                .lineLimit(1)
            Spacer(minLength: 4)
            Text("\(model.lines.count.formatted()) lines")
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
            return model.pendingCount == 0 ? "Paused" : "Paused · \(model.pendingCount.formatted()) new"
        }
        return model.isLive ? "Live" : "Not connected"
    }
}

private struct LogRow: View {
    let line: LogLine
    let platform: DevicePlatform

    private var sourceLabel: String {
        let entry = line.entry
        if platform == .android, let tag = entry.category, !tag.isEmpty, tag != entry.process {
            return "\(entry.process) · \(tag)"
        }
        return entry.process
    }

    var body: some View {
        let entry = line.entry
        HStack(alignment: .top, spacing: 6) {
            RoundedRectangle(cornerRadius: 1)
                .fill(entry.level.tint)
                .frame(width: 3)
                .padding(.vertical, 1)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                HStack(spacing: 6) {
                    Text(entry.date, format: LogLine.timeFormat)
                    Text(sourceLabel)
                        .lineLimit(1)
                        .truncationMode(.tail)
                    Spacer(minLength: 0)
                }
                .font(.caption2.monospaced())
                .foregroundStyle(.secondary)
                Text(entry.message)
                    .foregroundStyle(entry.level.textStyle)
                    .lineLimit(4)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .font(.caption.monospaced())
        .help(line.formatted)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(entry.level.title(for: platform)), \(sourceLabel): \(entry.message)")
    }
}

extension LogLevel {
    /// The marker colour of a line at this level.
    var tint: Color {
        switch self {
        case .debug: .gray.opacity(0.5)
        case .info: .gray
        case .notice: .blue
        case .error: .red
        case .fault: .purple
        }
    }

    /// The message colour: secondary for chatter, red and purple for problems.
    var textStyle: AnyShapeStyle {
        switch self {
        case .debug: AnyShapeStyle(.secondary)
        case .info, .notice: AnyShapeStyle(.primary)
        case .error: AnyShapeStyle(Color.red)
        case .fault: AnyShapeStyle(Color.purple)
        }
    }
}
