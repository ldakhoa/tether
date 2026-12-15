import Foundation
import TetherCore
import TetherSimulatorBridge

extension SimulatorSession: SplitViewInspecting {
    public func splitViewTree() async throws -> (tree: UIElement, left: String?, right: String?) {
        try checkOpen()
        guard let display = display as? SimulatorDisplay else { throw DeviceError.unsupported("Split View without a display") }
        let guest = SimulatorGuest(simctl: simctl, udid: device.id.rawValue)
        if await GuestPreparation.accessibility.prepare(guest) {
            try await Task.sleep(for: .seconds(1))
        }
        let list = try await simctl.check(["spawn", device.id.rawValue, "launchctl", "list"], operation: "identifying visible apps")
        let jobs = list.standardOutput
        let apps = SimulatorMapping.runningApps(fromLaunchctlList: jobs)
        let springBoard = jobs.split(separator: "\n").first { $0.hasSuffix("\tcom.apple.SpringBoard") }
            .flatMap { Int32($0.prefix { $0 != "\t" }) } ?? 0

        let native = display.info.pointSize
        let turn = orientation
        let size = turn.uprightSize(for: native)
        // Sample both the interior and the outside of each half, above and below the midline.
        // A single hit might be a floating window, embedded view or system overlay.
        let columns = device.platform == .iPadOS ? [0.10, 0.24, 0.76, 0.90] : [0.12, 0.36, 0.64, 0.88]
        let upright: [CGPoint] = columns.flatMap { x -> [CGPoint] in
            [0.12, 0.50, 0.88].map { y in CGPoint(x: size.width * x, y: size.height * y) }
        }
        // On Duo the Home Screen and an app can use different accessibility spaces.
        let panel = capabilities.contains(.foldable) ? upright.map { turn.nativePoint(for: $0, in: native) } : []
        let points = (upright + panel).map { NSValue(point: $0) }
        let (root, hits): (UIElement?, [Int32]) = try await awaitBridge(timeout: .seconds(7), operation: "reading Split View") { resume in
            TSBAccessibility.readSplitView(of: self.bridgeDevice, displayID: display.accessibilityDisplayID,
                                           springBoardPID: springBoard, points: points, timeout: 5) { root, hits, error in
                if let error {
                    resume(.failure(DeviceError.from(error, operation: "reading Split View")))
                } else {
                    resume(.success((root.map(AccessibilityConversion.element(from:)), hits.map(\.int32Value))))
                }
            }
        }
        var tree = root ?? UIElement(role: "Screen", frame: CGRect(origin: .zero, size: native))
        // SpringBoard on the Duo may already report its elements in panel space.
        if turn.isLandscape == (tree.frame.width > tree.frame.height) {
            tree = SimulatorOrientation.nativeTree(tree, orientation: turn, nativeSize: native)
        }
        tree.frame = CGRect(origin: .zero, size: native)
        tree.identifier = "com.apple.springboard"
        func app(_ pid: Int32?) -> String? {
            guard let pid else { return nil }
            return pid == springBoard ? "com.apple.springboard" : apps[pid]
        }
        let owners = Self.splitViewOwners(hits)
        return (tree, app(owners.0), app(owners.1))
    }

    /// Prefer the orientation with coverage of both halves. Never combine hits from
    /// different coordinate spaces or guess when two complete readings disagree.
    static func splitViewOwners(_ hits: [Int32]) -> (Int32?, Int32?) {
        guard hits.count == 12 || hits.count == 24 else { return (nil, nil) }
        func pair(_ samples: ArraySlice<Int32>) -> (Int32?, Int32?) {
            (splitViewOwner(samples.prefix(6)), splitViewOwner(samples.suffix(6)))
        }
        let upright = pair(hits.prefix(12))
        guard hits.count == 24 else { return upright }
        let panel = pair(hits.suffix(12))
        guard panel.0 != nil, panel.1 != nil else { return upright }
        if upright.0 != nil, upright.1 != nil, upright != panel { return (nil, nil) }
        return panel
    }

    /// A process must answer at both horizontal positions and at two or more heights.
    static func splitViewOwner(_ samples: ArraySlice<Int32>) -> Int32? {
        guard samples.count == 6 else { return nil }
        let owners = Set(samples.filter { $0 > 0 })
        guard owners.count == 1, let pid = owners.first,
              samples.prefix(3).contains(pid), samples.suffix(3).contains(pid),
              Set(samples.enumerated().compactMap { $0.element == pid ? $0.offset % 3 : nil }).count >= 2
        else { return nil }
        return pid
    }
}
