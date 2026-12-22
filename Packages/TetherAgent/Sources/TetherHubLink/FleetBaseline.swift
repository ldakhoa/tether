import Foundation
internal import TetherCoreFFI

/// The baseline a disposable device is made from: a recipe, or a saved device whose files every
/// new device gets a copy of. While this object exists the version cannot be removed.
///
/// Rust reads and checks the baseline (`tether_hub_link::baseline`), so that the daemon, the
/// command line and the hub link follow one set of rules.
public final class FleetBaseline: Sendable {
    /// `name@version`.
    public let id: String
    /// The device type and runtime, or profile and system image, joined by `@`.
    public let spec: String
    /// The ID the saved device had; nil for a recipe, which has no files to copy.
    public let source: String?
    private let core: FfiFleetBaseline

    /// How a copy went.
    public struct Copy: Sendable, Equatable {
        public let milliseconds: UInt64
        /// False when the volume could not clone and every byte was copied.
        public let cloned: Bool
        /// The entries now directly in the destination.
        public let names: [String]

        public init(milliseconds: UInt64, cloned: Bool, names: [String]) {
            self.milliseconds = milliseconds
            self.cloned = cloned
            self.names = names
        }
    }

    /// Opens exactly the baseline `pin` (`name@version#digest`) of the worker pool at `pool`.
    public init(pool: URL, pin: String) throws {
        do {
            core = try FfiFleetBaseline.open(pool: pool.path(percentEncoded: false), pin: pin)
        } catch let error as FfiFleetBaselineError {
            throw HubLinkError(message: Self.message(error))
        }
        let info = core.info()
        id = info.id
        spec = info.spec
        source = info.source
    }

    /// Copies the saved device's files into the folder `to`, which this makes with `create`. Each
    /// file is checked against the record on the way. After an error nothing of the copy is left.
    /// Blocks; the saved device is only read.
    public func copy(to: URL, create: Bool) throws -> Copy {
        do {
            let made = try core.copyTo(to: to.path(percentEncoded: false), create: create)
            return Copy(milliseconds: made.ms, cloned: made.cloned, names: made.names)
        } catch let error as FfiFleetBaselineError {
            throw HubLinkError(message: Self.message(error))
        }
    }

    private static func message(_ error: FfiFleetBaselineError) -> String {
        switch error {
        case .Refused(let message): message
        }
    }
}
