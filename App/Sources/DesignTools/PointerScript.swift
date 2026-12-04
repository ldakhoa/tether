import AppKit

/// Plays mouse input over the mirror from a launch argument, so a check can confirm where clicks
/// and drags go (to the device, or to a design tool) without moving the Mac's pointer:
///
/// `-DemoPointerScript "drag 200,700 200,400; click 201,415"` waits `-DemoPointerDelay`
/// seconds (8 by default) after the mirror first shows a screen, then runs each step one and a
/// half seconds apart. Points are upright device points. `click x,y` presses and releases;
/// `drag x1,y1 x2,y2` presses at the first point, moves to the second in ten steps and releases.
/// `command screenshot-frame` (or `screenshot`, `record`) runs the capture command a menu item
/// would; the menu itself follows the focused window, which a background launch never has.
/// `wait 3` pauses that many more seconds.
/// The events go through the window, as the Mac's own would. Ignored in the test host.
@MainActor
enum PointerScript {
    static let scriptKey = "DemoPointerScript"
    static let delayKey = "DemoPointerDelay"

    /// Commands a script can run on the mirror's device.
    enum Command: String, Sendable {
        case screenshot
        case screenshotWithFrame = "screenshot-frame"
        case record
    }

    enum Step: Equatable {
        case click(CGPoint)
        case drag(CGPoint, CGPoint)
        case command(Command)
        case wait(Double)
    }

    /// The steps in `text`; nil if any step cannot be read.
    nonisolated static func steps(from text: String) -> [Step]? {
        var steps: [Step] = []
        for part in text.split(separator: ";") {
            let words = part.split(separator: " ").map(String.init)
            guard let verb = words.first else { continue }
            if verb == "command" {
                guard words.count == 2, let command = Command(rawValue: words[1]) else { return nil }
                steps.append(.command(command))
                continue
            }
            if verb == "wait" {
                guard words.count == 2, let seconds = Double(words[1]), seconds >= 0 else { return nil }
                steps.append(.wait(seconds))
                continue
            }
            let points = words.dropFirst().map(point(from:))
            guard !points.contains(where: { $0 == nil }) else { return nil }
            switch (verb, points.compactMap { $0 }) {
            case ("click", let p) where p.count == 1: steps.append(.click(p[0]))
            case ("drag", let p) where p.count == 2: steps.append(.drag(p[0], p[1]))
            default: return nil
            }
        }
        return steps
    }

    private nonisolated static func point(from text: String) -> CGPoint? {
        let numbers = text.split(separator: ",").compactMap { Double($0) }
        return numbers.count == 2 ? CGPoint(x: numbers[0], y: numbers[1]) : nil
    }

    private static var hasStarted = false

    /// Starts the script once per launch, for the first mirror that shows a screen.
    static func startIfRequested(in view: MirrorNSView) {
        guard !hasStarted, !LaunchOptions.current.isTestHost,
              let text = UserDefaults.standard.string(forKey: scriptKey),
              let steps = steps(from: text), !steps.isEmpty else { return }
        hasStarted = true
        let delay = UserDefaults.standard.object(forKey: delayKey) == nil ? 8 : UserDefaults.standard.double(forKey: delayKey)
        Task { @MainActor [weak view] in
            try? await Task.sleep(for: .seconds(delay))
            for step in steps {
                guard let view else { return }
                await play(step, in: view)
                try? await Task.sleep(for: .seconds(1.5))
            }
        }
    }

    private static func play(_ step: Step, in view: MirrorNSView) async {
        switch step {
        case .click(let point):
            send(.leftMouseDown, at: point, in: view)
            try? await Task.sleep(for: .milliseconds(80))
            send(.leftMouseUp, at: point, in: view)
        case .drag(let start, let end):
            send(.leftMouseDown, at: start, in: view)
            for i in 1...10 {
                try? await Task.sleep(for: .milliseconds(30))
                let t = CGFloat(i) / 10
                send(.leftMouseDragged, at: CGPoint(x: start.x + (end.x - start.x) * t, y: start.y + (end.y - start.y) * t), in: view)
            }
            try? await Task.sleep(for: .milliseconds(80))
            send(.leftMouseUp, at: end, in: view)
        case .command(let command):
            view.onScriptCommand?(command)
        case .wait(let seconds):
            try? await Task.sleep(for: .seconds(seconds))
        }
    }

    private static func send(_ type: NSEvent.EventType, at point: CGPoint, in view: MirrorNSView) {
        guard let window = view.window, let local = view.viewPoint(forUpright: point) else { return }
        let location = view.convert(local, to: nil)
        guard let event = NSEvent.mouseEvent(
            with: type, location: location, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1,
            pressure: type == .leftMouseUp ? 0 : 1
        ) else { return }
        window.sendEvent(event)
    }
}
