import Synchronization

/// Counts what people do to each device themselves that can change its screen: in the Mac app, on the
/// mirror or with a menu or the inspector (launching an app, opening a link, changing a setting), or
/// from a paired browser or companion app.
///
/// An agent that taps at bare coordinates took them from a screen it read earlier. The core compares
/// this count with the one from that read, and refuses the tap when a person used the device in
/// between. What an agent sends is not counted, nor is input Tether never sees, such as a touch in
/// Simulator.app or a finger on a real device.
public final class PersonInput: Sendable {
    /// The one every session of this process is counted in.
    public static let shared = PersonInput()

    private let counts = Mutex<[DeviceID: UInt64]>([:])

    public init() {}

    /// A person's input is about to reach the device. Called before it is delivered, so that an
    /// agent's tap cannot slip in between.
    public func note(_ device: DeviceID) {
        counts.withLock { $0[device, default: 0] += 1 }
    }

    /// Counts these touches unless they only move fingers already down: the press and the lift are
    /// enough, and a drag sends many moves a second.
    public func note(_ touches: [TouchPoint], on device: DeviceID) {
        guard touches.contains(where: { $0.phase != .moved }) else { return }
        note(device)
    }

    public func count(for device: DeviceID) -> UInt64 {
        counts.withLock { $0[device] ?? 0 }
    }
}
