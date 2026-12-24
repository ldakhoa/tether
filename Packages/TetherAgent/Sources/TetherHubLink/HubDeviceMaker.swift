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
    /// The devices this Mac could make now; nil when that could not be read.
    func blueprints() async -> [DeviceBlueprint]?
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

        /// Reads `rules` as the link will. Returns whether they are for Android emulators, or
        /// throws an error whose description says what is wrong.
        public static func isAndroid(rules: String) throws -> Bool {
            do {
                return try creationPlatform(rules: rules) == "android"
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
        let offers = blueprints.compactMap { blueprint -> (FfiOffer, DeviceCapabilities)? in
            let kind: DeviceKind = blueprint.platform == .android ? .emulator : .simulator
            guard let image = workerImage(blueprint.runtimeID, kind: kind, platform: blueprint.platform) else { return nil }
            let offer = FfiOffer(
                platform: blueprint.platform.rawValue, name: blueprint.modelName, osVersion: blueprint.osVersion,
                template: blueprint.templateID, runtime: blueprint.runtimeID, image: image,
                facts: FfiDeviceFacts(blueprint.facts)
            )
            return (offer, blueprint.capabilities)
        }
        // One answer for all of them, so only what every one of them can do.
        let shared = offers.dropFirst().reduce(offers.first?.1 ?? []) { $0.intersection($1.1) }
        return FfiInstalled(offers: offers.map(\.0), capabilities: shared.rawValue)
    }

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
