import Foundation
import TetherCore
internal import TetherCoreFFI

/// Why this Mac did not make the device a booking asked for. The words are the ones the hub gives
/// whoever booked it.
public enum HubCreationFailure: String, Error, Sendable, CaseIterable {
    /// It is no longer installed.
    case notOffered = "not_offered"
    /// This worker makes one already, or the Mac stayed too busy for the finished device.
    case busy
    /// The worker pool has no free place or is being drained.
    case poolFull = "pool_full"
    case lowDisk = "low_disk"
    case lowMemory = "low_memory"
    /// The simulator or emulator tools failed to make it.
    case create
    /// It was made and did not start.
    case boot
    case cancelled
}

/// Makes one device in its life, for the booking the hub names. The link asks only for what its
/// rules allow and `blueprints()` lists, and never for a second device.
public protocol HubDeviceMaker: Sendable {
    /// The devices this Mac could make now, and the models it could make with another system
    /// installed; nil when that could not be read.
    func blueprints() async -> [DeviceBlueprint]?
    /// Why this Mac has no room for a new emulator, or else a new simulator, now; nil when it has,
    /// and the place in the pool is taken then. Asked before anything is begun, so that the hub can
    /// ask another Mac. Returns at once.
    func noRoom(emulator: Bool) -> HubCreationFailure?
    /// Whether the pool has no place for one now. Only a look, which takes nothing.
    func isFull(emulator: Bool) -> Bool
    /// Makes a device and leaves it shut down.
    func create(template: DeviceTemplate.ID, runtime: OSRuntime.ID) async throws(HubCreationFailure) -> DeviceID
    /// Starts the device it made and returns once the device can be used.
    func boot(serviceTier: SimulatorServiceTier?) async throws(HubCreationFailure)
    /// Nobody uses the device: delete it, also one that is still being made. Returns at once.
    func discard()
}

extension HubLink {
    /// What a worker that starts without a device may make when a booking asks for one.
    public struct Creation: Sendable {
        /// The operator's rules as JSON: a platform, models and systems. The link checks every
        /// request of the hub against them.
        public let rules: String
        public let maker: any HubDeviceMaker

        public init(rules: String, maker: any HubDeviceMaker) {
            self.rules = rules
            self.maker = maker
        }

        /// What rules may ask for.
        public enum Platforms: String, Sendable {
            case ios, android, any
        }

        /// Reads `rules` as the link will. Returns the platforms they are for, or throws an error
        /// whose description says what is wrong.
        public static func platforms(rules: String) throws -> Platforms {
            do {
                let name = try creationPlatform(rules: rules)
                guard let platforms = Platforms(rawValue: name) else {
                    throw HubLinkError(message: "The rules name an unknown platform.")
                }
                return platforms
            } catch let error as FfiHubLinkError {
                throw HubLinkError(message: error.message)
            }
        }
    }
}

final class DeviceMakerBridge: FfiDeviceMaker {
    private let maker: any HubDeviceMaker

    init(_ maker: any HubDeviceMaker) { self.maker = maker }

    func installed() async -> FfiInstalled? {
        guard let found = await maker.blueprints() else { return nil }
        return Self.installed(found)
    }

    /// Only devices with a public image name are offered: a custom image has none, and nobody
    /// could ask for it by name.
    static func installed(_ blueprints: [DeviceBlueprint]) -> FfiInstalled {
        let waiting = blueprints.filter { $0.systems != nil }
        let models = waiting.map { model in
            FfiModel(
                platform: model.platform.rawValue, name: model.modelName, minOs: model.systems?.oldest,
                maxOs: model.systems?.newest, facts: FfiDeviceFacts(model.facts))
        }
        let offers = blueprints.compactMap { blueprint -> (FfiOffer, DeviceCapabilities)? in
            guard blueprint.systems == nil else { return nil }
            let kind: DeviceKind = blueprint.platform == .android ? .emulator : .simulator
            guard let image = workerImage(blueprint.runtimeID, kind: kind, platform: blueprint.platform) else { return nil }
            let offer = FfiOffer(
                platform: blueprint.platform.rawValue, name: blueprint.modelName, osVersion: blueprint.osVersion,
                template: blueprint.templateID, runtime: blueprint.runtimeID, image: image,
                facts: FfiDeviceFacts(blueprint.facts)
            )
            return (offer, blueprint.capabilities)
        }
        // One answer for several of them, so only what every one of them can do. Where no system is
        // installed the models answer that wait for one.
        func shared(_ emulators: Bool?) -> UInt32? {
            func able(_ all: [(isEmulator: Bool, can: DeviceCapabilities)]) -> [DeviceCapabilities] {
                all.filter { emulators == nil || $0.isEmulator == emulators }.map(\.can)
            }
            let made = able(offers.map { ($0.0.platform == DevicePlatform.android.rawValue, $0.1) })
            let some = made.isEmpty ? able(waiting.map { ($0.platform == .android, $0.capabilities) }) : made
            guard let first = some.first else { return nil }
            return some.dropFirst().reduce(first) { $0.intersection($1) }.rawValue
        }
        return FfiInstalled(
            offers: offers.map(\.0), capabilities: shared(nil) ?? 0, simulators: shared(false), emulators: shared(true),
            models: models)
    }

    func noRoom(emulator: Bool) -> String? { maker.noRoom(emulator: emulator)?.rawValue }
    func isFull(emulator: Bool) -> Bool { maker.isFull(emulator: emulator) }

    func createDevice(template: String, runtime: String) async -> FfiMade {
        do {
            return .made(device: try await maker.create(template: template, runtime: runtime).rawValue)
        } catch {
            return .failed(reason: error.rawValue)
        }
    }

    func bootCreated(serviceTier: String?) async -> String? {
        var tier: SimulatorServiceTier?
        if let serviceTier {
            tier = try? JSONDecoder().decode(SimulatorServiceTier.self, from: Data(serviceTier.utf8))
            guard tier != nil else { return HubCreationFailure.boot.rawValue }
        }
        do {
            try await maker.boot(serviceTier: tier)
            return nil
        } catch {
            return error.rawValue
        }
    }

    func discardCreated() { maker.discard() }
}
