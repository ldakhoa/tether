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
    private let sources: [any ViewSnapshotSource]
    /// The source of the last snapshot, which a note's action goes to.
    private let lastSource = Mutex<Int?>(nil)

    public init(_ sources: [any ViewSnapshotSource]) {
        precondition(!sources.isEmpty, "A chain needs at least one source.")
        self.sources = sources
    }

    public func targets() async throws -> [ViewSnapshotTarget] {
        var lastReason: ViewSnapshotError?
        for (index, source) in sources.enumerated() {
            try Task.checkCancellation()
            do {
                let targets = try await source.targets()
                try Task.checkCancellation()
                guard !targets.isEmpty else { continue }
                return targets.map { target in
                    var target = target
                    target.sourceIndexes.append(index)
                    return target
                }
            } catch let error as ViewSnapshotError {
                guard case .noTarget = error else { throw error }
                lastReason = error
            }
        }
        throw lastReason ?? ViewSnapshotError.noTarget("Nothing answered.")
    }

    public func snapshot(of target: ViewSnapshotTarget) async throws -> ViewSnapshot {
        let (index, target) = route(to: target)
        let snapshot = try await sources[index].snapshot(of: target)
        try Task.checkCancellation()
        lastSource.withLock { $0 = index }
        return snapshot
    }

    public func images(for snapshot: ViewSnapshot, of target: ViewSnapshotTarget) -> AsyncStream<ViewSnapshotImage> {
        let (index, target) = route(to: target)
        return sources[index].images(for: snapshot, of: target)
    }

    public func groupImages(for nodeIDs: [String], in snapshot: ViewSnapshot, of target: ViewSnapshotTarget)
        -> AsyncStream<ViewSnapshotImage>
    {
        let (index, target) = route(to: target)
        return sources[index].groupImages(for: nodeIDs, in: snapshot, of: target)
    }

    public func details(for node: ViewSnapshotNode, of target: ViewSnapshotTarget) async throws -> [ViewDetailSection] {
        let (index, target) = route(to: target)
        return try await sources[index].details(for: node, of: target)
    }

    public func perform(_ action: ViewSnapshotAction, progress: @escaping @Sendable (String) -> Void) async throws {
        let index = lastSource.withLock { $0 } ?? sources.count - 1
        try await sources[index].perform(action, progress: progress)
    }

    private func route(to target: ViewSnapshotTarget) -> (Int, ViewSnapshotTarget) {
        var original = target
        let index = original.sourceIndexes.popLast() ?? 0
        return (sources.indices.contains(index) ? index : 0, original)
    }
}
