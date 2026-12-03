import CoreAudio
import Foundation

/// An audio device on this Mac that a simulator can play through or listen to.
public struct AudioDevice: Identifiable, Hashable, Sendable {
    /// Core Audio's persistent device UID, as `AudioRoute.device(uid:)` takes it.
    public var uid: String
    public var name: String
    public var id: String { uid }

    public init(uid: String, name: String) {
        self.uid = uid
        self.name = name
    }
}

/// Lists the Mac's audio devices for the Output and Input pop-ups.
public protocol AudioDeviceProvider: Sendable {
    func outputDevices() -> [AudioDevice]
    func inputDevices() -> [AudioDevice]
}

/// A fixed list, for tests and previews.
public struct FixedAudioDeviceProvider: AudioDeviceProvider {
    public var outputs: [AudioDevice]
    public var inputs: [AudioDevice]

    public init(outputs: [AudioDevice] = [], inputs: [AudioDevice] = []) {
        self.outputs = outputs
        self.inputs = inputs
    }

    public func outputDevices() -> [AudioDevice] { outputs }
    public func inputDevices() -> [AudioDevice] { inputs }
}

/// Reads the devices from Core Audio.
public struct CoreAudioDeviceProvider: AudioDeviceProvider {
    public init() {}

    public func outputDevices() -> [AudioDevice] { devices(scope: kAudioObjectPropertyScopeOutput) }
    public func inputDevices() -> [AudioDevice] { devices(scope: kAudioObjectPropertyScopeInput) }

    private func devices(scope: AudioObjectPropertyScope) -> [AudioDevice] {
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioHardwarePropertyDevices,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        var size: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(AudioObjectID(kAudioObjectSystemObject), &address, 0, nil, &size) == noErr
        else { return [] }
        var ids = [AudioObjectID](repeating: 0, count: Int(size) / MemoryLayout<AudioObjectID>.size)
        guard AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &address, 0, nil, &size, &ids) == noErr
        else { return [] }
        return ids.compactMap { id in
            guard Self.channelCount(of: id, scope: scope) > 0,
                let uid = Self.string(kAudioDevicePropertyDeviceUID, of: id),
                let name = Self.string(kAudioObjectPropertyName, of: id)
            else { return nil }
            return AudioDevice(uid: uid, name: name)
        }
        .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }

    private static func channelCount(of device: AudioObjectID, scope: AudioObjectPropertyScope) -> Int {
        var address = AudioObjectPropertyAddress(
            mSelector: kAudioDevicePropertyStreamConfiguration,
            mScope: scope,
            mElement: kAudioObjectPropertyElementMain
        )
        var size: UInt32 = 0
        guard AudioObjectGetPropertyDataSize(device, &address, 0, nil, &size) == noErr, size > 0 else { return 0 }
        let raw = UnsafeMutableRawPointer.allocate(byteCount: Int(size), alignment: MemoryLayout<AudioBufferList>.alignment)
        defer { raw.deallocate() }
        guard AudioObjectGetPropertyData(device, &address, 0, nil, &size, raw) == noErr else { return 0 }
        let list = UnsafeMutableAudioBufferListPointer(raw.assumingMemoryBound(to: AudioBufferList.self))
        return list.reduce(0) { $0 + Int($1.mNumberChannels) }
    }

    private static func string(_ selector: AudioObjectPropertySelector, of device: AudioObjectID) -> String? {
        var address = AudioObjectPropertyAddress(
            mSelector: selector,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain
        )
        var value: Unmanaged<CFString>?
        var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        guard AudioObjectGetPropertyData(device, &address, 0, nil, &size, &value) == noErr,
            let value
        else { return nil }
        return value.takeRetainedValue() as String
    }
}
