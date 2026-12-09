import SwiftUI
import TetherNetworkMetrics

struct NetworkMetricsView: View {
    let model: NetworkMetricsModel

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                if model.isCapturing {
                    Button("Stop Capture", systemImage: "stop.fill") { model.stopCapture() }
                } else {
                    Button("Start Capture", systemImage: "record.circle") { model.startCapture() }
                        .buttonStyle(.borderedProminent)
                }
                Spacer(minLength: 4)
                Button("Clear", systemImage: "trash") { model.clear() }
                    .disabled(model.requests.isEmpty)
            }
            .controlSize(.small)
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            Divider()
            if let message = model.errorMessage {
                ErrorBanner(message: message) { model.errorMessage = nil }
            }
            if model.requests.isEmpty {
                ContentUnavailableView(
                    model.isCapturing ? "Waiting for Requests" : "App Metrics",
                    systemImage: "network",
                    description: Text(model.isCapturing
                        ? "Completed requests appear here as your app makes them."
                        : "Capture URLSession metrics from Debug simulator apps that use TetherNetworkMetrics.")
                )
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                List(model.requests.reversed()) { request in
                    NetworkMetricRow(metric: request.metric)
                        .listRowInsets(EdgeInsets(top: 5, leading: 10, bottom: 5, trailing: 10))
                }
                .listStyle(.plain)
            }
        }
    }
}

private struct NetworkMetricRow: View {
    let metric: NetworkTaskMetric

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 6) {
                Text(metric.method)
                    .fontWeight(.semibold)
                if let status = metric.status {
                    Text(String(status))
                        .monospacedDigit()
                        .foregroundStyle(status >= 400 ? Color.red : Color.secondary)
                }
                if let endpoint = metric.endpoint {
                    Text(endpoint)
                        .lineLimit(1)
                        .help(endpoint)
                }
            }
            HStack(spacing: 8) {
                Text(NetworkFormat.duration(Double(metric.durationMilliseconds) / 1_000))
                Label(NetworkFormat.byteCount(metric.requestBytes), systemImage: "arrow.up")
                    .help("Request bytes")
                    .accessibilityLabel("Request bytes: \(NetworkFormat.byteCount(metric.requestBytes))")
                Label(NetworkFormat.byteCount(metric.responseBytes), systemImage: "arrow.down")
                    .help("Response bytes")
                    .accessibilityLabel("Response bytes: \(NetworkFormat.byteCount(metric.responseBytes))")
            }
            .font(.caption.monospacedDigit())
            .foregroundStyle(.secondary)
        }
    }
}
