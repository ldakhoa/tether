import Foundation
import Synchronization

/// Several sources tried in order on every load, the first with something to show winning: on an
/// iPhone or iPad simulator, LookinServer (when the app includes it), then Tether's view probe
/// (when Tether launched the app with it), then the screen's accessibility elements.
///
/// A source with nothing at all (`ViewSnapshotError.noTarget`) passes to the next. Anything else
/// it reports, such as its app being in the background or a failure, is what the window shows:
/// those are for the person to fix, and the next source would only hide them. Each snapshot
/// carries its own source's kind and note.
public final class SnapshotSourceChain: ViewSnapshotSource {
    private struct State {
        /// Which source each target of the last listing came from, by target id.
        var sourceByTarget: [String: Int] = [:]
        /// The source of the last snapshot, which a note's action goes to.
        var lastSource: Int?
    }

    private let sources: [any ViewSnapshotSource]
    private let state = Mutex(State())

    public init(_ sources: [any ViewSnapshotSource]) {
        precondition(!sources.isEmpty, "A chain needs at least one source.")
        self.sources = sources
    }

    public func targets() async throws -> [ViewSnapshotTarget] {
        var lastReason: ViewSnapshotError?
        for (index, source) in sources.enumerated() {
            do {
                let targets = try await source.targets()
                guard !targets.isEmpty else { continue }
                state.withLock { state in
                    state.sourceByTarget = Dictionary(targets.map { ($0.id, index) }, uniquingKeysWith: { first, _ in first })
                }
                return targets
            } catch let error as ViewSnapshotError {
                guard case .noTarget = error else { throw error }
                lastReason = error
            }
        }
        state.withLock { $0.sourceByTarget = [:] }
        throw lastReason ?? ViewSnapshotError.noTarget("Nothing answered.")
    }

    public func snapshot(of target: ViewSnapshotTarget) async throws -> ViewSnapshot {
        let index = index(for: target)
        let snapshot = try await sources[index].snapshot(of: target)
        state.withLock { $0.lastSource = index }
        return snapshot
    }

    public func images(for snapshot: ViewSnapshot, of target: ViewSnapshotTarget) -> AsyncStream<ViewSnapshotImage> {
        sources[index(for: target)].images(for: snapshot, of: target)
    }

    public func details(for node: ViewSnapshotNode, of target: ViewSnapshotTarget) async throws -> [ViewDetailSection] {
        try await sources[index(for: target)].details(for: node, of: target)
    }

    public func perform(_ action: ViewSnapshotAction, progress: @escaping @Sendable (String) -> Void) async throws {
        let index = state.withLock { $0.lastSource } ?? sources.count - 1
        try await sources[index].perform(action, progress: progress)
    }

    private func index(for target: ViewSnapshotTarget) -> Int {
        state.withLock { $0.sourceByTarget[target.id] } ?? 0
    }
}
