import Foundation
import TetherCore

public enum PromptEvent: Hashable, Sendable {
    /// A prompt came on screen. Reported once per prompt, not once per read.
    case appeared(Prompt)
    /// The prompt reported before is no longer on screen.
    case disappeared(Prompt)
}

/// Polls a device's accessibility tree and reports prompts appearing and going away.
///
/// Cost: one `watchedTree()` read per interval and a walk of the tree (microseconds). The interval
/// starts at `minimumInterval` and doubles, up to `maximumInterval`, while the tree stays the
/// same; any change brings it back to the minimum, and it stays there while a prompt shows. With
/// the defaults a device with nothing happening is read every 4 s; a simulator read takes about
/// 0.5–1 s of the simulator's accessibility service, an iPhone's one XCUITest snapshot.
///
/// A failed read is skipped (the screen may be changing). The stream ends when the device
/// cannot read its tree at all (`DeviceError.unsupported`) or the consumer stops.
public struct PromptWatcher: Sendable {
    public var session: any DeviceSession
    public var recognizer: PromptRecognizer
    public var minimumInterval: Duration
    public var maximumInterval: Duration
    var sleep: @Sendable (Duration) async throws -> Void

    public init(
        session: any DeviceSession, recognizer: PromptRecognizer = PromptRecognizer(),
        minimumInterval: Duration = .seconds(1), maximumInterval: Duration = .seconds(4)
    ) {
        self.init(session: session, recognizer: recognizer, minimumInterval: minimumInterval, maximumInterval: maximumInterval) {
            try await Task.sleep(for: $0)
        }
    }

    /// With a custom sleep, for tests.
    public init(
        session: any DeviceSession, recognizer: PromptRecognizer = PromptRecognizer(), minimumInterval: Duration,
        maximumInterval: Duration, sleep: @escaping @Sendable (Duration) async throws -> Void
    ) {
        self.session = session
        self.recognizer = recognizer
        self.minimumInterval = minimumInterval
        self.maximumInterval = maximumInterval
        self.sleep = sleep
    }

    public func events() -> AsyncStream<PromptEvent> {
        AsyncStream { continuation in
            let task = Task {
                await run { continuation.yield($0) }
                continuation.finish()
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    /// The polling loop, calling `report` for each event until cancelled or unsupported.
    public func run(report: @Sendable (PromptEvent) -> Void) async {
        var shown: Prompt?
        var lastTree: Int?
        var interval = minimumInterval
        while !Task.isCancelled {
            do {
                let tree = try await session.watchedTree()
                let fingerprint = tree.hashValue
                let prompt = recognizer.recognize(tree, platform: session.device.platform)
                if prompt?.identity != shown?.identity {
                    if let shown { report(.disappeared(shown)) }
                    if let prompt { report(.appeared(prompt)) }
                }
                shown = prompt
                if fingerprint != lastTree || prompt != nil {
                    interval = minimumInterval
                } else {
                    interval = min(interval * 2, maximumInterval)
                }
                lastTree = fingerprint
            } catch let error as DeviceError {
                if case .unsupported = error { return }
            } catch {
                if Task.isCancelled { return }
            }
            do { try await sleep(interval) } catch { return }
        }
    }
}
