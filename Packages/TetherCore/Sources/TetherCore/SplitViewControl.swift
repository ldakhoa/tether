import CoreGraphics
import Foundation

/// Backends that can see beyond the frontmost app supply the system controls and the bundle
/// identifiers seen across each half of the screen. An inconclusive half stays nil.
public protocol SplitViewInspecting: DeviceSession {
    func splitViewTree() async throws -> (tree: UIElement, left: String?, right: String?)
}

extension DeviceSession {
    /// Arranges the current app or the two visible apps. Choosing the second app is a separate
    /// action. A completed gesture alone never counts as a change of layout.
    public func controlSplitView(action: String) async throws -> String {
        try await SplitViewControl(session: self).perform(action)
    }
}

struct SplitViewControl {
    let session: any DeviceSession
    var sleep: @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) }

    private enum Action: String {
        case status, left, right, swap, pin, unpin
        case fullLeft = "full_left", fullRight = "full_right"
        case homeLeft = "home_left", homeRight = "home_right"
    }

    private var duo: Bool { session.device.platform == .iOS }

    func perform(_ name: String) async throws -> String {
        guard let action = Action(rawValue: name) else {
            throw DeviceError.operationFailed("Unknown Split View action “\(name)”.")
        }
        guard session.device.platform == .iPadOS || (duo && session.capabilities.contains(.foldable)) else {
            throw DeviceError.unsupported("Split View (requires an iPad or iPhone Duo)")
        }
        if duo {
            let posture = try await session.postureState()
            guard [.open, .halfOpen].contains(posture.posture),
                  posture.hingeAngle.map({ $0 > DevicePosture.coverDisplayClosing }) ?? true,
                  try await session.refreshOrientation().isLandscape else {
                let message = "Open iPhone Duo in landscape to use Split View."
                if action == .status { return message }
                throw DeviceError.operationFailed(message)
            }
        } else if action == .pin || action == .unpin {
            throw DeviceError.unsupported("pairing Split View apps (iPhone Duo only)")
        }
        guard session.capabilities.contains(.uiTree) else {
            throw DeviceError.unsupported("reading the accessibility tree needed to verify Split View")
        }
        let before = try await read()
        if action != .status && !session.capabilities.contains(.touch) { throw DeviceError.unsupported("touch input") }
        try Task.checkCancellation()
        switch action {
        case .left, .right:
            let left = action == .left
            guard let app = before.fullApp else {
                throw DeviceError.operationFailed("Open one app full screen first. \(before.summary)")
            }
            if duo {
                try await moveApp(in: before, from: 0.5, toLeft: left)
            } else {
                try await tileOnIPad(in: before, app: app, left: left)
            }
            return try await verify(before, name) { after in
                after.split && after.app(left) == app && after.app(!left) != nil && after.app(!left) != app
            }
        case .swap:
            guard before.hasTwoApps, before.left != before.right else {
                throw DeviceError.operationFailed("Swapping requires two distinguishable apps in Split View.")
            }
            if duo {
                try await moveApp(in: before, from: 0.25, toLeft: false)
            } else {
                let button = try before.multitaskingButton(onLeft: true)
                try await session.swipe(from: button.center, to: before.point(0.90, 0.45), duration: .milliseconds(650))
            }
            return try await verify(before, name) { $0.hasTwoApps && $0.left == before.right && $0.right == before.left }
        case .fullLeft, .fullRight, .unpin:
            // Dragging to an edge ends the pairing on Duo. Keep the left app for unpin.
            if action == .unpin {
                guard before.hasTwoApps else { throw DeviceError.operationFailed("Open the app pair in Split View first.") }
                if before.paired == false { return before.summary }
            }
            let left = action != .fullRight
            guard before.split, before.left != before.right, let keep = before.app(left), keep != Layout.home else {
                throw DeviceError.operationFailed("Cannot identify the app to keep full screen. \(before.summary)")
            }
            if let handle = before.handle(duo: duo) {
                try await session.swipe(from: handle, to: before.point(left ? 1 : 0, 0.5), duration: .milliseconds(500))
            } else {
                // iPad can expose both window buttons without giving the divider a frame.
                guard let button = before.windowButton(onLeft: left) else {
                    throw DeviceError.operationFailed("Cannot locate the iPad’s divider or the requested window’s controls.")
                }
                try await session.tap(at: button.center)
                let titles = ["full screen", "enter full screen", "zoom"]
                let menu = try await waitForChange(from: before) { $0.button(titles) != nil }
                guard let choice = menu.button(titles) else {
                    throw DeviceError.operationFailed("The window menu did not offer Full Screen.")
                }
                try await session.tap(at: choice.center)
            }
            return try await verify(before, name) { $0.fullApp == keep }
        case .homeLeft, .homeRight:
            let left = action == .homeLeft
            guard before.hasTwoApps else {
                throw DeviceError.operationFailed("Open two apps in Split View first. \(before.summary)")
            }
            if duo {
                let x = left ? 0.25 : 0.75
                try await session.swipe(from: before.point(x, 1), to: before.point(x, 0.5), duration: .milliseconds(250))
            } else {
                let button = try before.multitaskingButton(onLeft: left)
                try await session.swipe(from: button.center, to: before.point(left ? 0.25 : 0.75, 0.55),
                                        duration: .milliseconds(400))
            }
            return try await verify(before, name) { $0.split && $0.app(left) == Layout.home && $0.app(!left) == before.app(!left) }
        case .pin:
            guard before.hasTwoApps else { throw DeviceError.operationFailed("Open two apps in Split View first.") }
            guard let paired = before.paired, let divider = before.divider else {
                throw DeviceError.unsupported("reading the divider’s pairing state. Tap the divider to pair the apps")
            }
            if paired { return before.summary }
            try await session.tap(at: divider.center)
            return try await verify(before, name) { $0.paired == true && $0.left == before.left && $0.right == before.right }
        case .status:
            return before.summary
        }
    }

    private func read() async throws -> Layout {
        try Task.checkCancellation()
        let orientation = try await session.refreshOrientation()
        let snapshot: (tree: UIElement, left: String?, right: String?)
        if let inspecting = session as? any SplitViewInspecting {
            snapshot = try await inspecting.splitViewTree()
        } else {
            snapshot = (try await session.uiTree(), nil, nil)
        }
        let size = session.display?.info.pointSize ?? snapshot.tree.frame.size
        guard size.width.isFinite, size.height.isFinite, min(size.width, size.height) > 0,
              !duo || (orientation.isLandscape && size.height > size.width), session.orientation == orientation else {
            throw DeviceError.operationFailed("Cannot determine a stable display for Split View.")
        }
        return Layout(tree: snapshot.tree, left: snapshot.left, right: snapshot.right, size: size, orientation: orientation)
    }

    /// Animations and accessibility updates can arrive separately. Never repeat the input.
    private func verify(_ before: Layout, _ action: String, matches: (Layout) -> Bool) async throws -> String {
        // During the transition the moving app can briefly cover one half of Home.
        try await sleep(.milliseconds(450))
        let after = try await waitForChange(from: before, matches: matches)
        guard matches(after) else {
            throw DeviceError.operationFailed("Could not verify Split View “\(action)” after sending input. \(after.summary)")
        }
        return after.summary
    }

    private func waitForChange(from before: Layout, matches: (Layout) -> Bool) async throws -> Layout {
        let deadline = ContinuousClock.now + .seconds(4)
        var current = before
        for _ in 0..<5 {
            try await sleep(.milliseconds(350))
            current = try await read()
            guard current.size == before.size, current.orientation == before.orientation else {
                throw DeviceError.operationFailed("The display changed while arranging Split View. Check status again.")
            }
            if matches(current) || ContinuousClock.now >= deadline { break }
        }
        return current
    }

    /// On older iPads the three dots open the Split View submenu. Windowed Apps has a
    /// press-and-hold menu with layouts instead. Only choose controls in the system menu.
    private func tileOnIPad(in before: Layout, app: String, left: Bool) async throws {
        let options = left
            ? ["left split", "left split view", "left and right", "left & right", "tile left", "left"]
            : ["right split", "right split view", "right and left", "right & left", "tile right", "right"]
        var current = before
        if current.windowControls == nil && current.multitasking == nil {
            // Full-screen iPadOS 27 hides these controls behind the app's name. On 26 the
            // menu bar comes down from the top edge.
            let major = Int(session.device.osVersion.prefix { $0.isNumber }) ?? 0
            if major == 26 {
                try await session.swipe(from: before.point(0.5, 0), to: before.point(0.5, 0.12), duration: .milliseconds(260))
            } else {
                let title = session.capabilities.contains(.apps)
                    ? try await session.installedApps().first { $0.bundleID == app }?.name ?? app : app
                guard major >= 27, let menu = before.button([title.lowercased()], atTop: true) else {
                    throw DeviceError.operationFailed("Show the iPad’s window controls first. Check Settings > Multitasking & Gestures.")
                }
                try await session.tap(at: menu.center)
            }
            current = try await waitForChange(from: current) { $0.windowControls != nil }
        }
        if let controls = current.windowControls {
            try await session.longPress(at: controls.center, duration: .milliseconds(650))
        } else if let controls = current.multitasking {
            try await session.tap(at: controls.center)
        } else {
            throw DeviceError.operationFailed("Show Window Controls or Multitasking Controls on the iPad first. Check Settings > Multitasking & Gestures.")
        }
        current = try await waitForChange(from: current) { $0.button(options + ["split view"]) != nil }
        if let split = current.button(["split view"]), current.button(options) == nil {
            try await session.tap(at: split.center)
            current = try await waitForChange(from: current) { $0.button(options) != nil }
        }
        guard let choice = current.button(options) else {
            throw DeviceError.operationFailed("The iPad did not offer the requested side in its window menu.")
        }
        try await session.tap(at: choice.center)
    }

    /// Duo's switcher needs one continuous touch. Pausing before the sideways leg picks up the
    /// app, whereas lifting at the midpoint would leave the switcher on screen.
    private func moveApp(in layout: Layout, from x: CGFloat, toLeft: Bool) async throws {
        let start = layout.point(x, 1)
        let middle = layout.point(x, 0.5)
        let end = layout.point(toLeft ? 0.08 : 0.92, 0.5)
        var point = start
        try await session.sendTouch(.began, at: start)
        do {
            for (a, b, hold) in [(start, middle, 420), (middle, end, 160)] {
                for step in 1...18 {
                    try await sleep(.milliseconds(16))
                    let progress = CGFloat(step) / 18
                    point = CGPoint(x: a.x + (b.x - a.x) * progress, y: a.y + (b.y - a.y) * progress)
                    try await session.sendTouch(.moved, at: point)
                }
                try await sleep(.milliseconds(hold))
                try await session.sendTouch(.moved, at: point)
            }
            try await session.sendTouch(.ended, at: end)
        } catch {
            try? await session.sendTouch(.cancelled, at: point)
            throw error
        }
    }
}

private extension SplitViewControl {
    struct Layout {
        static let home = "com.apple.springboard"
        let size: CGSize
        let orientation: DeviceOrientation
        let left: String?
        let right: String?
        let divider: UIElement?
        let controls: [UIElement]
        private let full: String?
        private let dividerFraction: CGFloat?
        private let conflictingWindows: Bool

        init(tree: UIElement, left: String?, right: String?, size: CGSize, orientation: DeviceOrientation) {
            self.size = size
            self.orientation = orientation
            let screen = CGRect(origin: .zero, size: orientation.uprightSize(for: size))
            func visible(_ node: UIElement) -> Bool {
                node.isEnabled && !node.frame.isEmpty && CGRect(origin: .zero, size: size).contains(node.center)
            }
            func rect(_ node: UIElement) -> CGRect { orientation.uprightRect(for: node.frame, in: size) }
            // A split inside one app (a sidebar, two columns, an AXSplitGroup) is not evidence
            // of system multitasking. Only count identified apps that span the screen vertically.
            let system = tree.identifier == Self.home || tree.label == "SpringBoard" || tree.role == "Screen"
            // The generic uiTree root always covers the display, even if its app is tiled.
            let apps = tree.children.filter { node in
                node.role == "Application" && node.identifier != Self.home && node.label != "SpringBoard"
                    && visible(node) && rect(node).intersection(screen).height >= screen.height * 0.85
            }
            func window(_ filter: (CGRect) -> Bool) -> UIElement? {
                let matches = apps.filter { filter(rect($0)) }
                return matches.count == 1 ? matches.first : nil
            }
            let whole = window { abs($0.minX) <= 12 && abs($0.maxX - screen.width) <= 12 }
            let lhs = window { abs($0.minX) <= 12 && (0.25...0.75).contains($0.width / screen.width) }
            let rhs = window { abs($0.maxX - screen.width) <= 12 && (0.25...0.75).contains($0.width / screen.width) }
            full = whole?.identifier ?? whole?.label
            // An app can label a button "Left" or "Window Controls" too. Never act on one.
            let shell = system ? tree.children.filter { $0.role != "Application" }.flatMap { $0.flattened() }.filter(visible) : []
            let search = shell.first { $0.identifier == "spotlight-search-button" }
            let icons = shell.filter { $0.role == "Icon" && rect($0).midY < screen.height * 0.8 }
            func home(onLeft: Bool) -> String? {
                if let search {
                    let x = rect(search).midX / screen.width
                    if (onLeft && x < 0.42) || (!onLeft && x > 0.58) { return Self.home }
                }
                // Exclude the Dock, which also appears over apps. Home icons must be on just one side.
                return icons.count >= 3 && icons.allSatisfy { (rect($0).midX < screen.midX) == onLeft } ? Self.home : nil
            }
            self.left = left ?? lhs?.identifier ?? lhs?.label ?? (rhs != nil ? home(onLeft: true) : nil)
            self.right = right ?? rhs?.identifier ?? rhs?.label ?? (lhs != nil ? home(onLeft: false) : nil)
            if let lhs, let rhs, (0...36).contains(rect(rhs).minX - rect(lhs).maxX) {
                dividerFraction = (rect(lhs).maxX + rect(rhs).minX) / 2 / screen.width
            } else {
                dividerFraction = nil
            }
            conflictingWindows = left == nil && right == nil && (
                (lhs != nil && rhs != nil && dividerFraction == nil) || (whole != nil && (lhs != nil || rhs != nil)))
            divider = shell.first { node in
                let frame = rect(node)
                return node.role != "StaticText" && node.label?.lowercased() == "split view divider"
                    && frame.width <= 80 && (0.20...0.80).contains(frame.midX / screen.width)
                    && abs(frame.midY - screen.midY) <= screen.height * 0.2
            }
            controls = shell.filter {
                ["Button", "MenuButton", "MenuItem", "MenuBarItem", "PopUpButton"].contains($0.role)
            }
        }

        var split: Bool {
            !conflictingWindows && (divider != nil || dividerFraction != nil || (left != nil && right != nil && left != right))
        }
        var hasTwoApps: Bool { split && left != nil && right != nil && left != Self.home && right != Self.home }
        func app(_ onLeft: Bool) -> String? { onLeft ? left : right }
        var fullApp: String? {
            guard !split, !conflictingWindows, left == right else { return nil }
            let app = left ?? full
            return app == Self.home || app == "SpringBoard" ? nil : app
        }
        var paired: Bool? {
            switch divider?.value?.lowercased() {
            case "paired", "pinned": true
            case "unpaired", "unpinned": false
            default: nil
            }
        }
        var summary: String {
            func title(_ app: String?) -> String { app == Self.home ? "Home Screen" : app ?? "unknown" }
            if split {
                let pairing = paired.map { $0 ? " Paired." : " Unpaired." } ?? ""
                return "Split View — left: \(title(left)), right: \(title(right)).\(pairing)"
            }
            if let fullApp { return "Full screen — \(fullApp)." }
            if left == Self.home && right == Self.home { return "Home Screen." }
            return "The accessibility tree does not establish a Split View layout."
        }

        /// Fractions of the upright picture, kept inside the display even at the edges.
        func point(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            let screen = orientation.uprightSize(for: size)
            let upright = CGPoint(x: max(0.5, min(screen.width - 0.5, screen.width * x)),
                                  y: max(0.5, min(screen.height - 0.5, screen.height * y)))
            return orientation.nativePoint(for: upright, in: size)
        }

        func handle(duo: Bool) -> CGPoint? {
            if let divider { return divider.center }
            if let dividerFraction { return point(dividerFraction, 0.5) }
            // Duo always divides its inner display equally. A resized iPad divider can be anywhere.
            if duo && split { return point(0.5, 0.5) }
            return nil
        }

        private func top(_ node: UIElement) -> Bool {
            orientation.uprightPoint(for: node.center, in: size).y <= 80
        }

        func button(_ options: [String], atTop: Bool = false) -> UIElement? {
            for title in options {
                let matches = controls.filter { $0.label?.lowercased() == title && (!atTop || top($0)) }
                if matches.count == 1 { return matches.first }
            }
            return nil
        }

        var multitasking: UIElement? { controls.first(where: isMultitasking) }
        var windowControls: UIElement? { button(["window controls"], atTop: true) }

        func windowButton(onLeft: Bool) -> UIElement? {
            let buttons = controls.filter { top($0) && $0.label?.lowercased() == "window controls" }
            guard buttons.count == 2 else { return nil }
            let sorted = buttons.sorted {
                orientation.uprightPoint(for: $0.center, in: size).x < orientation.uprightPoint(for: $1.center, in: size).x
            }
            return onLeft ? sorted.first : sorted.last
        }

        private func isMultitasking(_ node: UIElement) -> Bool {
            let title = node.label?.lowercased() ?? ""
            return top(node) && (title == "multitasking controls" || title.hasSuffix(", multitasking controls"))
        }

        func multitaskingButton(onLeft: Bool) throws -> UIElement {
            let matches = controls.filter { node in
                let x = orientation.uprightPoint(for: node.center, in: size).x
                return isMultitasking(node) && (x < orientation.uprightSize(for: size).width / 2) == onLeft
            }
            guard matches.count == 1, let button = matches.first else {
                throw DeviceError.unsupported("this gesture without the iPad’s Multitasking Controls")
            }
            return button
        }
    }
}
