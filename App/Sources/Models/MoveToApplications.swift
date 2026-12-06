import AppKit
import Foundation
import OSLog
import TetherCore

/// The offer, at launch, to move Tether into the Applications folder when it runs from somewhere
/// else (Downloads, the Desktop, a disk image). The decision is a pure function of where the app
/// is; the file work is behind `AppBundleMover`, so tests never copy, trash or relaunch anything.
enum MoveToApplications {
    /// What the launch should do.
    enum Decision: Equatable, Sendable {
        /// Nothing: the app is in an Applications folder, is a development build, or the person
        /// chose not to be asked again.
        case stay
        /// Offer to move the app to `destination` (the new bundle's URL).
        case offer(destination: URL)
        /// macOS runs the app from a randomized read-only copy (App Translocation), so it cannot
        /// move itself: ask the person to move it in Finder.
        case moveInFinder
    }

    /// Where the app is and what it may do.
    struct Context: Sendable {
        /// The running app's bundle.
        var bundleURL: URL
        /// `/Applications`, from `FileManager`.
        var systemApplications: URL
        /// `~/Applications`, from `FileManager`.
        var userApplications: URL
        /// Whether the app may write to `systemApplications` without an administrator password.
        var canWriteSystemApplications: Bool
        /// A debug build, the test host, the demo or a launch with Tether's demo or snapshot
        /// arguments: never offered.
        var isDevelopment: Bool
        /// The person ticked "Do not show this message again".
        var isSuppressed: Bool
    }

    static func decide(_ context: Context) -> Decision {
        guard !context.isSuppressed, !context.isDevelopment else { return .stay }
        let bundle = context.bundleURL.standardizedFileURL
        guard !isBuildProduct(bundle) else { return .stay }
        if isInside(bundle, context.systemApplications) || isInside(bundle, context.userApplications) {
            return .stay
        }
        if bundle.pathComponents.contains("AppTranslocation") { return .moveInFinder }
        let folder = context.canWriteSystemApplications ? context.systemApplications : context.userApplications
        return .offer(destination: folder.appending(path: bundle.lastPathComponent, directoryHint: .isDirectory))
    }

    /// A bundle Xcode built: inside a DerivedData folder, or any `Build/Products` folder (a
    /// project's own build folder or `-derivedDataPath`).
    static func isBuildProduct(_ bundle: URL) -> Bool {
        let components = bundle.pathComponents
        if components.contains("DerivedData") || components.contains(where: { $0.hasSuffix(".noindex") }) { return true }
        return zip(components, components.dropFirst()).contains { $0 == "Build" && $1 == "Products" }
    }

    private static func isInside(_ url: URL, _ folder: URL) -> Bool {
        let folder = folder.standardizedFileURL.pathComponents
        let path = url.pathComponents
        return path.count > folder.count && Array(path.prefix(folder.count)) == folder
    }

    /// Whether this launch is for development: a debug build, or one with Tether's test, demo or
    /// snapshot options.
    static func isDevelopmentLaunch(_ options: LaunchOptions, arguments: [String] = ProcessInfo.processInfo.arguments) -> Bool {
        #if DEBUG
        let debugBuild = true
        #else
        let debugBuild = false
        #endif
        return debugBuild || options.isTestHost || options.usesDemo || options.launchedByAgent
            || arguments.contains { $0.hasPrefix("-Demo") }
    }

    /// The live context for the running app.
    static func liveContext(defaults: UserDefaults = .standard) -> Context {
        let files = FileManager.default
        let system = files.urls(for: .applicationDirectory, in: .localDomainMask).first
            ?? URL(filePath: NSOpenStepRootDirectory()).appending(path: "Applications", directoryHint: .isDirectory)
        let user = files.urls(for: .applicationDirectory, in: .userDomainMask).first
            ?? URL.homeDirectory.appending(path: "Applications", directoryHint: .isDirectory)
        return Context(
            bundleURL: Bundle.main.bundleURL,
            systemApplications: system,
            userApplications: user,
            canWriteSystemApplications: files.isWritableFile(atPath: system.path(percentEncoded: false)),
            isDevelopment: isDevelopmentLaunch(.current),
            isSuppressed: defaults.bool(forKey: Preferences.suppressMoveToApplications)
        )
    }

    /// Moves the bundle: replaces an older copy at the destination (to the Trash), copies the
    /// app there, moves the old copy to the Trash, then starts the copy once this process has
    /// quit and quits. A failure before the copy is in place leaves everything as it was.
    @MainActor
    static func move(from source: URL, to destination: URL, with mover: any AppBundleMover) throws {
        if mover.itemExists(at: destination) {
            try mover.trashItem(at: destination)
        }
        try mover.createFolder(at: destination.deletingLastPathComponent())
        try mover.copyItem(at: source, to: destination)
        // The copy is in place; an old copy that cannot go to the Trash only stays where it was.
        do {
            try mover.trashItem(at: source)
        } catch {
            Logger(subsystem: Tether.identity.loggerSubsystem, category: "Move").error(
                "Could not move the old copy to the Trash: \(error.localizedDescription, privacy: .public)"
            )
        }
        try mover.relaunch(at: destination)
        mover.quit()
    }
}

/// The person's answer to the move alert.
struct MoveToApplicationsAnswer: Equatable, Sendable {
    var moves: Bool
    /// "Do not show this message again" was ticked.
    var suppress: Bool
}

/// The file work of moving the app. The live one uses `FileManager`, `NSWorkspace` and
/// `NSApplication`; tests use a fake that records the steps.
@MainActor
protocol AppBundleMover {
    func itemExists(at url: URL) -> Bool
    func createFolder(at url: URL) throws
    func copyItem(at source: URL, to destination: URL) throws
    func trashItem(at url: URL) throws
    /// Starts the app at `url` once this process has exited.
    func relaunch(at url: URL) throws
    func quit()
}

/// Runs the launch offer: decides, asks, remembers "do not show again" and moves.
@MainActor
struct MoveToApplicationsFlow {
    var defaults: UserDefaults
    var mover: any AppBundleMover
    /// Shows the alert for a decision and returns the answer.
    var ask: (MoveToApplications.Decision) -> MoveToApplicationsAnswer
    /// Tells the person a move failed.
    var report: (Error) -> Void

    /// Returns the decision it acted on.
    @discardableResult
    func run(_ context: MoveToApplications.Context) -> MoveToApplications.Decision {
        let decision = MoveToApplications.decide(context)
        guard decision != .stay else { return decision }
        let answer = ask(decision)
        if answer.suppress { defaults.set(true, forKey: Preferences.suppressMoveToApplications) }
        if answer.moves, case .offer(let destination) = decision {
            do {
                try MoveToApplications.move(from: context.bundleURL, to: destination, with: mover)
            } catch {
                report(error)
            }
        }
        return decision
    }
}

/// Moves the real app. Used only by the shipping app's launch.
@MainActor
struct LiveAppBundleMover: AppBundleMover {
    private var files: FileManager { .default }

    func itemExists(at url: URL) -> Bool {
        files.fileExists(atPath: url.path(percentEncoded: false))
    }

    func createFolder(at url: URL) throws {
        try files.createDirectory(at: url, withIntermediateDirectories: true)
    }

    func copyItem(at source: URL, to destination: URL) throws {
        try files.copyItem(at: source, to: destination)
    }

    func trashItem(at url: URL) throws {
        try files.trashItem(at: url, resultingItemURL: nil)
    }

    func relaunch(at url: URL) throws {
        // A second copy started now would find this one's server socket still in use: wait for
        // this process to exit, then open the new copy.
        let process = Process()
        process.executableURL = URL(filePath: "/bin/sh")
        process.arguments = [
            "-c", "while kill -0 \"$0\" 2>/dev/null; do sleep 0.2; done; exec /usr/bin/open \"$1\"",
            String(ProcessInfo.processInfo.processIdentifier), url.path(percentEncoded: false),
        ]
        try process.run()
    }

    func quit() {
        // The move is offered from a task on the main actor, and quitting from inside one leaves
        // the app's last work waiting for the main queue (see `HeadlessSession.terminate`).
        HeadlessSession.terminate()
    }
}

/// The standard alerts for the offer.
@MainActor
enum MoveToApplicationsAlert {
    static let title = "Move to Applications folder?"
    static let message = "Tether works best from the Applications folder. It can move itself there and open again."
    static let moveButton = "Move to Applications Folder"
    static let dontMoveButton = "Do Not Move"
    static let translocatedTitle = "Move Tether to the Applications folder"
    static let translocatedMessage = "Tether can’t move itself from where macOS opened it. Quit Tether, drag it to the Applications folder in Finder, and open it from there."

    static func ask(_ decision: MoveToApplications.Decision) -> MoveToApplicationsAnswer {
        let alert = NSAlert()
        alert.showsSuppressionButton = true
        alert.suppressionButton?.title = "Do not show this message again"
        switch decision {
        case .offer:
            alert.messageText = title
            alert.informativeText = message
            alert.addButton(withTitle: moveButton)
            alert.addButton(withTitle: dontMoveButton)
        case .moveInFinder, .stay:
            alert.messageText = translocatedTitle
            alert.informativeText = translocatedMessage
            alert.addButton(withTitle: "OK")
        }
        let response = alert.runModal()
        return MoveToApplicationsAnswer(
            moves: decision != .moveInFinder && response == .alertFirstButtonReturn,
            suppress: alert.suppressionButton?.state == .on
        )
    }

    static func report(_ error: Error) {
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = "Tether couldn’t be moved to the Applications folder."
        alert.informativeText = error.localizedDescription
        alert.addButton(withTitle: "OK")
        alert.runModal()
    }

    /// The launch step: offers the move in the shipping app only.
    static func offerAtLaunch() {
        let context = MoveToApplications.liveContext()
        guard MoveToApplications.decide(context) != .stay else { return }
        NSApp.activate()
        MoveToApplicationsFlow(defaults: .standard, mover: LiveAppBundleMover(), ask: ask, report: report).run(context)
    }
}
