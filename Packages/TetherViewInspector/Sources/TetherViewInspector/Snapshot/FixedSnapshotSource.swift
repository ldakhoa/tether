import Foundation

/// A source that always shows the same snapshot, with its images, and details made from the
/// nodes themselves: for demo mode and snapshot tests.
public struct FixedSnapshotSource: ViewSnapshotSource {
    public let snapshot: ViewSnapshot
    public let target: ViewSnapshotTarget
    /// More sections for some nodes, by node id, shown after the ones made from the node.
    public let extraDetails: [String: [ViewDetailSection]]

    public init(snapshot: ViewSnapshot, bundleIdentifier: String? = nil, extraDetails: [String: [ViewDetailSection]] = [:]) {
        self.snapshot = snapshot
        self.extraDetails = extraDetails
        target = ViewSnapshotTarget(
            id: bundleIdentifier ?? snapshot.appName, stableKey: bundleIdentifier ?? snapshot.appName,
            name: snapshot.appName, detail: bundleIdentifier)
    }

    public func targets() async throws -> [ViewSnapshotTarget] { [target] }

    public func snapshot(of target: ViewSnapshotTarget) async throws -> ViewSnapshot { snapshot }

    public func images(for snapshot: ViewSnapshot, of target: ViewSnapshotTarget) -> AsyncStream<ViewSnapshotImage> {
        AsyncStream { $0.finish() }
    }

    public func details(for node: ViewSnapshotNode, of target: ViewSnapshotTarget) async throws -> [ViewDetailSection] {
        Self.details(of: node) + (extraDetails[node.id] ?? [])
    }

    /// What can be told from the node alone: its geometry and visibility.
    public static func details(of node: ViewSnapshotNode) -> [ViewDetailSection] {
        let bounds = CGRect(origin: node.boundsOrigin, size: node.frame.size)
        return [
            ViewDetailSection(
                id: "layout", title: "Layout",
                rows: [
                    ViewDetailRow(id: "frame", title: "Frame", value: ViewValueFormat.rect(node.frame), rect: node.frame),
                    ViewDetailRow(
                        id: "screen", title: "On Screen", value: ViewValueFormat.rect(node.screenFrame),
                        rect: node.screenFrame),
                    ViewDetailRow(
                        id: "bounds", title: "Bounds", value: ViewValueFormat.rect(bounds), rect: bounds),
                ]),
            ViewDetailSection(
                id: "view", title: "View",
                rows: [
                    ViewDetailRow(id: "hidden", title: "Hidden", value: node.isHidden ? "Yes" : "No", flag: node.isHidden),
                    ViewDetailRow(id: "alpha", title: "Opacity", value: ViewValueFormat.number(node.alpha)),
                    ViewDetailRow(id: "children", title: "Subviews", value: String(node.childIDs.count)),
                ]),
        ]
    }
}
