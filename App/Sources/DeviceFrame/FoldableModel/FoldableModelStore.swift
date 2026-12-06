import Foundation
import os
import RealityKit
import TetherCore

/// Where Xcode keeps its model of the foldable iPhone. The model is Xcode's: it is read from the
/// Xcode the simulators run from and never copied.
@MainActor
enum FoldableModelLocator {
    /// The developer directory (`…/Xcode.app/Contents/Developer`) of the Xcode the simulators
    /// run from. Set once the simulator backend has found it; demo mode and tests leave it nil,
    /// and the foldable is drawn in 2D.
    static var developerDirectory: URL? {
        didSet {
            guard developerDirectory != oldValue else { return }
            FoldableModelStore.shared.reset()
        }
    }

    /// The model file inside an Xcode, from its developer directory.
    nonisolated static func modelURL(developerDirectory: URL) -> URL {
        developerDirectory
            .deletingLastPathComponent()
            .appending(path: "SharedFrameworks/DeviceKit.framework/Versions/A/PlugIns/CoreDevicePopDeviceKitExtension.devicekitplugin/Contents/Resources/V68.usdz")
    }
}

/// Loads the foldable's model once, in the background of the first mirror that wants it, and
/// hands each mirror its own copy of the entity.
@MainActor
final class FoldableModelStore {
    static let shared = FoldableModelStore()
    /// Posted on the main thread when the model has loaded.
    static let didLoad = Notification.Name("FoldableModelStoreDidLoad")

    private enum State {
        case idle
        case loading(URL)
        case loaded(FoldableModel)
        case failed
    }

    private var state = State.idle
    private let log = Logger(subsystem: Tether.identity.loggerSubsystem, category: "Mirror")

    /// A copy of the model for one mirror to draw, or nil while there is none: no Xcode known
    /// yet, still loading, or the model was missing or not understood (logged once).
    func instance() -> FoldableModel? {
        switch state {
        case .loaded(let model): return model.copy()
        case .loading, .failed: return nil
        case .idle:
            guard let developer = FoldableModelLocator.developerDirectory else { return nil }
            load(FoldableModelLocator.modelURL(developerDirectory: developer))
            return nil
        }
    }

    /// Loads `url` now, for tests that ask for the model explicitly.
    func load(_ url: URL) {
        state = .loading(url)
        Task { @MainActor in
            do {
                let model = try await FoldableModel.load(contentsOf: url)
                guard case .loading(let current) = state, current == url else { return }
                state = .loaded(model)
                NotificationCenter.default.post(name: Self.didLoad, object: self)
            } catch {
                guard case .loading(let current) = state, current == url else { return }
                state = .failed
                log.notice("The foldable iPhone is drawn in 2D: \(String(describing: error), privacy: .public)")
            }
        }
    }

    /// Marks the model given up on, for a mirror that could not draw it.
    func giveUp(because reason: String) {
        state = .failed
        log.notice("The foldable iPhone is drawn in 2D: \(reason, privacy: .public)")
    }

    func reset() { state = .idle }
}
