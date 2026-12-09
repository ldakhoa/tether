import Foundation
import Observation
import TetherCore
import TetherNetworkMetrics

@Observable @MainActor
final class NetworkMetricsModel {
    struct Request: Identifiable {
        let id: Int
        let metric: NetworkTaskMetric
    }

    private let session: any DeviceSession
    private static let filter = LogFilter(subsystem: TetherNetworkMetrics.subsystem, minimumLevel: .debug)
    private static let requestLimit = 2_000
    private var nextID = 0
    private var lastClearedAt = Date.distantPast

    private(set) var requests: [Request] = []
    private(set) var captureID: UUID?
    var errorMessage: String?
    var isCapturing: Bool { captureID != nil }

    init(session: any DeviceSession) {
        self.session = session
    }

    func startCapture() {
        guard captureID == nil else { return }
        errorMessage = nil
        captureID = UUID()
    }

    func stopCapture() {
        captureID = nil
    }

    func clear() {
        lastClearedAt = .now
        requests.removeAll(keepingCapacity: true)
    }

    func run(_ id: UUID) async {
        guard captureID == id, !Task.isCancelled else { return }
        defer {
            if captureID == id { stopCapture() }
        }
        do {
            for try await entry in session.logStream(matching: Self.filter) {
                guard captureID == id, !Task.isCancelled else { return }
                guard entry.date >= lastClearedAt, entry.category == TetherNetworkMetrics.category,
                    let metric = NetworkTaskMetric.decode(logMessage: entry.message)
                else { continue }

                if requests.count == Self.requestLimit { requests.removeFirst() }
                requests.append(Request(id: nextID, metric: metric))
                nextID += 1
            }
        } catch {
            if captureID == id, !Task.isCancelled { errorMessage = describe(error) }
        }
    }
}
