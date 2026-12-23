import Dispatch
import Synchronization
import TetherCore

/// Brings the frames of a live display to the presenter that shows them, without the main thread,
/// which may be busy with a layout for longer than a frame lasts.
///
/// Only a change of the display itself (its size, its colours) goes to the main thread first: what is
/// drawn around the picture has to change with it. No frame goes past it.
@MainActor
public final class DisplayFeed {
    /// More frames than come at once after a pause in the connection. Of a consumer that got only the
    /// newest, the ones before it would be missing on screen, each for a refresh.
    private static let keeping = 4

    private let target: Target
    private let task: Task<Void, Never>

    /// Where frames go, which the main thread changes while frames come in.
    private final class Target: Sendable {
        private struct State {
            var presenter: FramePresenter?
            var after: UInt64?
            var info: DisplayInfo
            /// The last frame that came, for a presenter that comes just after it.
            var newest: (frame: DisplayFrame, colorSpaceName: String?)?
        }

        private let state: Mutex<State>

        init(info: DisplayInfo) { state = Mutex(State(info: info)) }

        func set(_ presenter: FramePresenter?, after sequence: UInt64?) {
            state.withLock { state in
                state.presenter = presenter
                state.after = sequence
                // Within the lock: the frame after this one waits for it.
                if let presenter, let (frame, colorSpaceName) = state.newest, !isPast(frame, state) {
                    presenter.present(frame, colorSpaceName: colorSpaceName)
                }
            }
        }

        /// The presenter that `frame` is for.
        func presenter(for frame: DisplayFrame, colorSpaceName: String?) -> FramePresenter? {
            state.withLock { state in
                state.newest = (frame, colorSpaceName)
                return isPast(frame, state) ? nil : state.presenter
            }
        }

        func isPast(_ frame: DisplayFrame) -> Bool { state.withLock { isPast(frame, $0) } }

        /// Whether `frame` is the first with a changed display.
        func noteChange(to info: DisplayInfo, by frame: DisplayFrame) -> Bool {
            state.withLock { state in
                guard !isPast(frame, state), state.info != info else { return false }
                state.info = info
                return true
            }
        }

        private func isPast(_ frame: DisplayFrame, _ state: State) -> Bool {
            state.after.map { frame.sequence <= $0 } ?? false
        }
    }

    /// - Parameter onChange: Called when the display's `info` has changed, with the first frame after
    ///   that, unless nobody keeps the feed any more. The frames that follow wait until it returns.
    public init(_ display: any DeviceDisplay, onChange: @escaping @MainActor (DisplayFrame) -> Void) {
        let target = Target(info: display.info)
        self.target = target
        let frames = display.frames(keeping: Self.keeping)
        // A thread of its own: the shared ones may all be busy, with an encoder or a long answer.
        let queue = DispatchQueue(label: "dev.tether.display-feed", qos: .userInteractive)
        task = Task.detached(executorPreference: queue) {
            for await frame in frames {
                let info = display.info(of: frame)
                if target.noteChange(to: info, by: frame) {
                    // The main thread may have given this feed up while the frame waited for it.
                    await MainActor.run { if !Task.isCancelled { onChange(frame) } }
                }
                guard !Task.isCancelled else { return }
                target.presenter(for: frame, colorSpaceName: info.colorSpaceName)?.present(frame, colorSpaceName: info.colorSpaceName)
            }
        }
    }

    deinit { task.cancel() }

    /// Shows the frames after the one numbered `sequence` in `presenter`, also one that has come already: the
    /// device may not draw another for a long time. In nothing when `presenter` is nil.
    ///
    /// - Parameter sequence: The last frame that is not for it: one it has already, or one that must
    ///   not be seen.
    public func show(in presenter: FramePresenter?, after sequence: UInt64?) {
        target.set(presenter, after: sequence)
    }

    /// Whether `frame` is one of those that the presenter is not to show.
    public func isPast(_ frame: DisplayFrame) -> Bool { target.isPast(frame) }
}
