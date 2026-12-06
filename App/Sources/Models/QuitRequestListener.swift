import AppKit
import Foundation
import TetherCore

/// Quits Tether when `tether app quit` asks, as Tether ▸ Quit Tether does: the app delegate gets
/// the same chance to take simulators off the capture proxy and shut them down.
///
/// The command posts a distributed notification whose object is the process id it read from the
/// server's state file, so it quits exactly the copy that owns the socket even when another copy
/// of Tether (a development build, say) runs beside it. A notification needs no Automation
/// permission, unlike an Apple Event.
@MainActor
final class QuitRequestListener: NSObject {
    /// The notification `tether app quit` posts. Its object is the target's process id, in decimal.
    /// Named after the running build (`dev.tether.Tether.quitRequest` for the release), so each
    /// build hears only the requests addressed to it.
    nonisolated static let name = Notification.Name(Tether.identity.quitRequestName)

    private let center: DistributedNotificationCenter
    private let name: Notification.Name
    private let quit: @MainActor () -> Void

    /// Listens for requests addressed to `processID` until the listener is released.
    init(
        name: Notification.Name = QuitRequestListener.name,
        processID: Int32 = ProcessInfo.processInfo.processIdentifier,
        center: DistributedNotificationCenter = .default(),
        quit: @escaping @MainActor () -> Void = {
            // Not from inside this task: `terminate` waits for the app's last work in a nested
            // run loop, and that work answers on the main queue, which does not run while one of
            // its own jobs (this task) is still running. A run-loop block runs outside the queue.
            RunLoop.main.perform(inModes: [.common]) {
                MainActor.assumeIsolated { NSApp?.terminate(nil) }
            }
            CFRunLoopWakeUp(CFRunLoopGetMain())
        }
    ) {
        self.center = center
        self.name = name
        self.quit = quit
        super.init()
        // Delivered even while Tether is in the background, which is where it usually is when a
        // terminal asks it to quit.
        center.addObserver(
            self, selector: #selector(requested(_:)), name: name, object: String(processID),
            suspensionBehavior: .deliverImmediately
        )
    }

    isolated deinit {
        center.removeObserver(self, name: name, object: nil)
    }

    @objc nonisolated private func requested(_ notification: Notification) {
        Task { @MainActor [weak self] in self?.quit() }
    }
}
