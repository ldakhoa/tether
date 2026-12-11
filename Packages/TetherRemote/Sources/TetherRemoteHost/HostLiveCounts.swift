#if os(macOS)
import Synchronization

/// How many of the host's streaming objects exist right now, for the statistics log.
///
/// A browser that switches devices, folds a foldable, hides its page or opens a second one starts
/// and stops streams all the time. Each count must come back to where it was once the switching
/// is over; a count that only grows means something is kept alive, or kept running, by mistake.
///
/// Each server keeps its own counts, so that its log, and a test, sees only its own streams.
/// Objects made outside a server (in a test of one of them) count in `unowned`.
final class HostLiveCounts: Sendable {
    enum Kind: Int, CaseIterable, Sendable {
        /// Client connections (`HostClientSession`) that exist.
        case sessions
        /// `StreamPipeline`s that exist, stopped or not.
        case pipelines
        /// Pipelines not yet stopped.
        case runningPipelines
        /// H.264 encoders (`VideoEncoder`) that exist.
        case encoders
        /// 3D foldable animators (`Foldable3DAnimator`) that exist, stopped or not.
        case animators
        /// Animators not yet stopped.
        case runningAnimators
        /// RealityKit renderers (`Foldable3DRenderer`) that exist.
        case renderers
        /// Shell renders under way.
        case renders
        /// Animation loops ticking.
        case loops

        var name: String {
            switch self {
            case .sessions: "sessions"
            case .pipelines: "pipelines"
            case .runningPipelines: "running"
            case .encoders: "encoders"
            case .animators: "animators"
            case .runningAnimators: "animating"
            case .renderers: "renderers"
            case .renders: "renders"
            case .loops: "loops"
            }
        }
    }

    /// For objects made without a server.
    static let unowned = HostLiveCounts()

    private let counts = Mutex([Int](repeating: 0, count: Kind.allCases.count))

    init() {}

    func add(_ kind: Kind, _ delta: Int = 1) {
        counts.withLock { $0[kind.rawValue] += delta }
    }

    func remove(_ kind: Kind) {
        add(kind, -1)
    }

    func value(_ kind: Kind) -> Int {
        counts.withLock { $0[kind.rawValue] }
    }

    /// One line, `live sessions 1 pipelines 2 running 1 …`, in `Kind` order.
    func describe() -> String {
        let values = counts.withLock { $0 }
        return "live " + Kind.allCases.map { "\($0.name) \(values[$0.rawValue])" }.joined(separator: " ")
    }
}
#endif
