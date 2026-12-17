import AudioToolbox
import CoreAudio
import Foundation
import Synchronization
import TetherCore
import TetherSimulatorBridge

extension SimulatorSession: DeviceMicrophoneProvider {
    public var supportsMicrophone: Bool { microphoneUID != nil }

    private var microphoneUID: String? {
        let environment = ProcessInfo.processInfo.environment
        guard device.platform == .iOS || device.platform == .iPadOS,
              environment["TETHER_SIMULATOR_MICROPHONE_DEVICE"] == device.id.rawValue,
              let uid = environment["TETHER_SIMULATOR_MICROPHONE_UID"], !uid.isEmpty,
              uid != TSBAudioSystemDefaultUID else { return nil }
        return uid
    }

    public func openMicrophone() async throws -> any DeviceMicrophone {
        guard let uid = microphoneUID else { throw DeviceError.unsupported("simulator microphone") }
        return try await runBlocking { [self] in
            try checkOpen()
            let routes = try TSBAudioRoutes(device: bridgeDevice)
            guard let audioID = HostAudio.ids().first(where: { HostAudio.string(kAudioDevicePropertyDeviceUID, of: $0) == uid })
            else { throw DeviceError.unsupported("virtual microphone") }
            return try SimulatorMicrophone(deviceID: audioID) { [weak self] in
                guard let self, (try? self.checkOpen()) != nil,
                      (try? routes.hostDeviceUID(forInput: true)) == uid,
                      let output = try? routes.hostDeviceUID(forInput: false), output != uid else { return false }
                return HostAudio.dedicatedLoopback(audioID, uid: uid)
            }
        }
    }
}

extension HostAudio {
    static func dedicatedLoopback(_ deviceID: AudioObjectID, uid: String) -> Bool {
        func property(_ selector: AudioObjectPropertySelector, on object: AudioObjectID) -> UInt32? {
            var address = AudioObjectPropertyAddress(mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal,
                                                     mElement: kAudioObjectPropertyElementMain)
            var value: UInt32 = 0
            var size = UInt32(MemoryLayout<UInt32>.size)
            guard AudioObjectGetPropertyData(object, &address, 0, nil, &size, &value) == noErr else { return nil }
            return value
        }
        let defaults = [kAudioHardwarePropertyDefaultInputDevice, kAudioHardwarePropertyDefaultOutputDevice,
                        kAudioHardwarePropertyDefaultSystemOutputDevice]
        for selector in defaults {
            guard let current = property(selector, on: AudioObjectID(kAudioObjectSystemObject)), current != deviceID else { return false }
        }
        return property(kAudioDevicePropertyTransportType, on: deviceID) == kAudioDeviceTransportTypeVirtual
            && property(kAudioDevicePropertyDeviceIsAlive, on: deviceID) == 1
            && string(kAudioDevicePropertyDeviceUID, of: deviceID) == uid
            && hasStreams(deviceID, input: true) && hasStreams(deviceID, input: false)
    }
}

final class MicrophoneBuffer: Sendable {
    private struct State {
        var samples = [Float](repeating: 0, count: MicrophonePCM.frames * 3)
        var head = 0
        var count = 0
        var stopped = false
        var lastWrite = ContinuousClock.now
    }
    private let state = Mutex(State())

    func offer(_ data: Data, now: ContinuousClock.Instant = .now) -> Bool {
        guard data.count == MicrophonePCM.bytes else { return false }
        return state.withLock { state in
            guard !state.stopped else { return false }
            if now - state.lastWrite > .milliseconds(100) { state.count = 0 }
            state.lastWrite = now
            let capacity = state.samples.count
            let excess = max(0, state.count + MicrophonePCM.frames - capacity)
            state.head = (state.head + excess) % capacity
            state.count -= excess
            data.withUnsafeBytes { bytes in
                for index in 0..<MicrophonePCM.frames {
                    let sample = bytes.loadUnaligned(fromByteOffset: index * 2, as: Int16.self)
                    state.samples[(state.head + state.count) % capacity] = Float(Int16(littleEndian: sample)) / 32768
                    state.count += 1
                }
            }
            return true
        }
    }

    func render(_ output: UnsafeMutableBufferPointer<Float>, now: ContinuousClock.Instant = .now) {
        output.update(repeating: 0)
        state.withLockIfAvailable { state in
            guard !state.stopped, now - state.lastWrite < .milliseconds(100) else { state.count = 0; return }
            let frames = min(output.count / 2, state.count)
            for index in 0..<frames {
                let sample = state.samples[state.head]
                output[index * 2] = sample
                output[index * 2 + 1] = sample
                state.head = (state.head + 1) % state.samples.count
            }
            state.count -= frames
        }
    }

    func stop() {
        state.withLock { state in
            state.stopped = true
            state.count = 0
            state.samples.withUnsafeMutableBufferPointer { $0.update(repeating: 0) }
        }
    }
}

private final class SimulatorMicrophone: DeviceMicrophone, @unchecked Sendable {
    private final class Output: @unchecked Sendable {
        let unit: AudioUnit
        let buffer = MicrophoneBuffer()

        init(_ unit: AudioUnit) { self.unit = unit }

        func targets(_ device: AudioDeviceID) -> Bool {
            var current = AudioDeviceID(kAudioObjectUnknown)
            var size = UInt32(MemoryLayout<AudioDeviceID>.size)
            return AudioUnitGetProperty(unit, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global,
                                        0, &current, &size) == noErr && current == device
        }

        func dispose() {
            AudioOutputUnitStop(unit)
            AudioUnitUninitialize(unit)
            AudioComponentInstanceDispose(unit)
        }
    }

    private let output: Output
    private let stopped = Mutex(false)
    private let queue = DispatchQueue(label: "dev.tether.simulator.microphone")
    private let monitor: any DispatchSourceTimer

    init(deviceID: AudioDeviceID, valid: @escaping @Sendable () -> Bool) throws {
        let failure = DeviceError.unsupported("a dedicated 48 kHz virtual audio route")
        var description = AudioComponentDescription(componentType: kAudioUnitType_Output,
            componentSubType: kAudioUnitSubType_HALOutput, componentManufacturer: kAudioUnitManufacturer_Apple,
            componentFlags: 0, componentFlagsMask: 0)
        var instance: AudioUnit?
        guard valid(), let component = AudioComponentFindNext(nil, &description),
              AudioComponentInstanceNew(component, &instance) == noErr, let unit = instance else { throw failure }
        let output = Output(unit)
        var target = deviceID
        var format = AudioStreamBasicDescription(mSampleRate: Float64(MicrophonePCM.rate), mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagsNativeFloatPacked, mBytesPerPacket: 8, mFramesPerPacket: 1,
            mBytesPerFrame: 8, mChannelsPerFrame: 2, mBitsPerChannel: 32, mReserved: 0)
        var callback = AURenderCallbackStruct(inputProc: { context, _, _, _, frames, list in
            guard let list, list.pointee.mNumberBuffers == 1, let data = list.pointee.mBuffers.mData,
                  Int(list.pointee.mBuffers.mDataByteSize) >= Int(frames) * 8 else { return kAudio_ParamError }
            let buffer = Unmanaged<MicrophoneBuffer>.fromOpaque(context).takeUnretainedValue()
            buffer.render(UnsafeMutableBufferPointer(start: data.assumingMemoryBound(to: Float.self), count: Int(frames) * 2))
            return noErr
        }, inputProcRefCon: Unmanaged.passUnretained(output.buffer).toOpaque())
        guard AudioUnitSetProperty(unit, kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, 0,
                                   &target, UInt32(MemoryLayout.size(ofValue: target))) == noErr,
              AudioUnitSetProperty(unit, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, 0,
                                   &format, UInt32(MemoryLayout.size(ofValue: format))) == noErr,
              AudioUnitSetProperty(unit, kAudioUnitProperty_SetRenderCallback, kAudioUnitScope_Input, 0,
                                   &callback, UInt32(MemoryLayout.size(ofValue: callback))) == noErr,
              AudioUnitInitialize(unit) == noErr, output.targets(deviceID), valid(), AudioOutputUnitStart(unit) == noErr else {
            output.dispose()
            throw failure
        }
        self.output = output
        monitor = DispatchSource.makeTimerSource(queue: queue)
        monitor.schedule(deadline: .now() + .milliseconds(100), repeating: .milliseconds(100))
        monitor.setEventHandler { [weak self] in
            if !output.targets(deviceID) || !valid() { self?.stop() }
        }
        monitor.activate()
    }

    deinit { stop() }

    func offer(_ pcm16LittleEndian: Data) -> Bool { output.buffer.offer(pcm16LittleEndian) }

    func stop() {
        let first = stopped.withLock { stopped in
            defer { stopped = true }
            return !stopped
        }
        guard first else { return }
        output.buffer.stop()
        monitor.cancel()
        queue.async { [output] in output.dispose() }
    }
}
