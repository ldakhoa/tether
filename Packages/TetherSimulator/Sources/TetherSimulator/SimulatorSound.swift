import CoreAudio
import Darwin
import Foundation
import Synchronization
import TetherCore

// A simulator has no sound device of its own: its apps play through the Mac's output like any
// Mac app. Tether captures that sound with a Core Audio process tap on the simulator's processes
// (everything launchd_sim started), muted while it runs, so the sound goes to the listener and
// not to the Mac's speakers. Stopping the capture removes the tap and the simulator plays on the
// Mac again.
//
// The first tap asks macOS for "System Audio Recording". The Mac app says why in its Info.plist
// (NSAudioCaptureUsageDescription); `tether serve` is a command-line tool, so macOS asks on
// behalf of the app that started it, usually the terminal.

/// What the person reads when macOS has not allowed the capture, on the page and in the log.
public enum SimulatorSoundWording {
    public static let permissionMissing =
        "macOS has not allowed Tether to record this simulator's sound. In System Settings, open Privacy & Security, "
        + "then Screen & System Audio Recording, and allow Tether under System Audio Recording Only (for tether serve, "
        + "allow the terminal you started it from). Then turn the sound on again."

    static func notRunning(_ name: String) -> String {
        "\(name) has no processes running, so there is no sound to capture."
    }
}

/// One process on the Mac, as far as finding a simulator's processes needs.
struct MacProcess: Equatable, Sendable {
    var pid: pid_t
    var parent: pid_t
    var name: String
    /// The arguments it was started with, the executable's path first.
    var arguments: [String]
}

enum SimulatorProcesses {
    static func launchers(ofDevice udid: String, in table: [MacProcess]) -> [pid_t] {
        let folder = "/\(udid)/"
        return table.filter { $0.name == "launchd_sim" && $0.arguments.contains { $0.contains(folder) } }.map(\.pid)
    }

    /// The simulator's processes: its launchd_sim, which names the device's folder in its
    /// arguments, and everything below it. The device set may be any folder.
    static func members(ofDevice udid: String, in table: [MacProcess]) -> [pid_t] {
        let roots = launchers(ofDevice: udid, in: table)
        guard !roots.isEmpty else { return [] }
        var children: [pid_t: [pid_t]] = [:]
        for process in table { children[process.parent, default: []].append(process.pid) }
        var found: [pid_t] = []
        var queue = roots
        var seen = Set<pid_t>()
        while let pid = queue.popLast() {
            guard seen.insert(pid).inserted else { continue }
            found.append(pid)
            queue += children[pid] ?? []
        }
        return found.sorted()
    }

    /// The Mac's processes of this user. Reading them asks for no permission.
    static func read() -> [MacProcess] {
        var mib: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_UID, Int32(getuid())]
        var size = 0
        guard sysctl(&mib, UInt32(mib.count), nil, &size, nil, 0) == 0, size > 0 else { return [] }
        let stride = MemoryLayout<kinfo_proc>.stride
        var processes = [kinfo_proc](repeating: kinfo_proc(), count: size / stride + 16)
        size = processes.count * stride
        guard sysctl(&mib, UInt32(mib.count), &processes, &size, nil, 0) == 0 else { return [] }
        return processes.prefix(size / stride).compactMap { info in
            let pid = info.kp_proc.p_pid
            guard pid > 0 else { return nil }
            let name = withUnsafeBytes(of: info.kp_proc.p_comm) { raw in
                String(decoding: raw.prefix { $0 != 0 }, as: UTF8.self)
            }
            // Only launchd_sim's arguments matter, and reading them costs a call each.
            let arguments = name == "launchd_sim" ? self.arguments(of: pid) : []
            return MacProcess(pid: pid, parent: info.kp_eproc.e_ppid, name: name, arguments: arguments)
        }
    }

    private static func arguments(of pid: pid_t) -> [String] {
        guard let buffer = startValues(of: pid) else { return [] }
        let count = buffer.withUnsafeBytes { Int($0.loadUnaligned(as: Int32.self)) }
        // After the count: the executable's path, padding, then the arguments, each ended by 0.
        var strings: [String] = []
        var start = 4
        var index = 4
        while index < buffer.count, strings.count < count + 1 {
            if buffer[index] == 0 {
                if index > start { strings.append(String(decoding: buffer[start..<index], as: UTF8.self)) }
                start = index + 1
            }
            index += 1
        }
        return strings
    }

    /// Whether the process was started with `entry`, a whole `NAME=value`, among its arguments
    /// or variables. Nothing else of them leaves this function.
    static func environment(of pid: pid_t, contains entry: String) -> Bool {
        guard let buffer = startValues(of: pid) else { return false }
        return Data(buffer).range(of: Data([0] + entry.utf8 + [0])) != nil
    }

    /// `KERN_PROCARGS2`: the number of arguments, the program's path, the arguments and the
    /// variables a process was started with. macOS answers for processes of the same user.
    private static func startValues(of pid: pid_t) -> [UInt8]? {
        var mib: [Int32] = [CTL_KERN, KERN_PROCARGS2, pid]
        var size = 0
        guard sysctl(&mib, 3, nil, &size, nil, 0) == 0, size > 4 else { return nil }
        var buffer = [UInt8](repeating: 0, count: size)
        guard sysctl(&mib, 3, &buffer, &size, nil, 0) == 0, size > 4 else { return nil }
        return Array(buffer.prefix(size))
    }
}

/// Taps the sound of a set of processes. `CoreAudioProcessTapping` is the real one; tests use a
/// stand-in, and no test creates a real tap, which would ask this Mac for a permission.
protocol AudioProcessTapping: Sendable {
    /// Starts a muted tap on the processes, delivering their mixed sound.
    func tap(processes: [pid_t], deliver: @escaping @Sendable (SoundSamples) -> Void) throws -> any AudioProcessTap
}

protocol AudioProcessTap: AnyObject, Sendable {
    /// Taps these processes instead, as the simulator starts and ends apps.
    func update(processes: [pid_t]) throws
    /// Whether any tapped process is playing sound now, as Core Audio tells it.
    var isAnyProcessPlaying: Bool { get }
    /// Removes the tap: the processes play on the Mac again.
    func stop()
}

/// A simulator's sound, through a muted process tap (see the top of this file).
final class SimulatorSoundCapture: DeviceSoundCapture {
    let mutesTheMac = true
    private let udid: String
    private let name: String
    private let tapping: any AudioProcessTapping
    private let processes: @Sendable () -> [MacProcess]
    private let rescan: Duration
    private let silenceLimit: Duration

    private struct State {
        var generation: UUID?
        var tap: (any AudioProcessTap)?
        var watcher: Task<Void, Never>?
        var heardSound = false
    }
    private let state = Mutex(State())

    init(
        udid: String, name: String, tapping: any AudioProcessTapping = CoreAudioProcessTapping(),
        processes: @escaping @Sendable () -> [MacProcess] = { SimulatorProcesses.read() },
        rescan: Duration = .milliseconds(500), silenceLimit: Duration = .seconds(3)
    ) {
        self.udid = udid
        self.name = name
        self.tapping = tapping
        self.processes = processes
        self.rescan = rescan
        self.silenceLimit = silenceLimit
    }

    func start(
        deliver: @escaping @Sendable (SoundSamples) -> Void,
        ended: @escaping @Sendable ((any Error)?) -> Void
    ) async throws {
        await stop()
        try Task.checkCancellation()
        let pids = SimulatorProcesses.members(ofDevice: udid, in: processes())
        guard !pids.isEmpty else { throw SoundCaptureError.unavailable(SimulatorSoundWording.notRunning(name)) }
        let generation = UUID()
        let tap: any AudioProcessTap
        do {
            tap = try tapping.tap(processes: pids) { [weak self] samples in
                self?.state.withLock { state in
                    guard state.generation == generation else { return }
                    if !state.heardSound && samples.samples.contains(where: { $0 != 0 }) { state.heardSound = true }
                    deliver(samples)
                }
            }
        } catch let error as SoundCaptureError {
            throw error
        } catch {
            throw Self.translate(error)
        }
        let watcher = Task { [weak self, rescan, silenceLimit] in
            var silentFor: Duration = .zero
            while !Task.isCancelled {
                try? await Task.sleep(for: rescan)
                guard !Task.isCancelled, let self else { return }
                let now = SimulatorProcesses.members(ofDevice: self.udid, in: self.processes())
                if now.isEmpty {
                    self.finish(SoundCaptureError.unavailable(SimulatorSoundWording.notRunning(self.name)), ended: ended)
                    return
                }
                try? tap.update(processes: now)
                // macOS gives a tap it has not allowed silence rather than an error. Silence
                // while Core Audio says the simulator plays means the permission is missing.
                let heard = self.state.withLock { $0.heardSound }
                silentFor = !heard && tap.isAnyProcessPlaying ? silentFor + rescan : .zero
                if silentFor >= silenceLimit {
                    self.finish(SoundCaptureError.permissionMissing(SimulatorSoundWording.permissionMissing), ended: ended)
                    return
                }
            }
        }
        state.withLock {
            $0.generation = generation
            $0.tap = tap
            $0.watcher = watcher
            $0.heardSound = false
        }
    }

    private func finish(_ error: SoundCaptureError, ended: @Sendable ((any Error)?) -> Void) {
        let tap = state.withLock { state -> (any AudioProcessTap)? in
            defer { state = State() }
            return state.tap
        }
        guard let tap else { return }
        tap.stop()
        ended(error)
    }

    func stop() async {
        let (tap, watcher) = state.withLock { state in
            defer { state = State() }
            return (state.tap, state.watcher)
        }
        watcher?.cancel()
        await watcher?.value
        tap?.stop()
    }

    static func translate(_ error: any Error) -> SoundCaptureError {
        if let failure = error as? CoreAudioProcessTapping.Failure, failure.status == kAudioDevicePermissionsError {
            return .permissionMissing(SimulatorSoundWording.permissionMissing)
        }
        return .unavailable("Tether could not capture the simulator's sound: \(error.localizedDescription)")
    }
}

extension SimulatorSession {
    public var soundUnavailable: String? { nil }

    public func makeSoundCapture() -> (any DeviceSoundCapture)? {
        SimulatorSoundCapture(udid: device.id.rawValue, name: device.name)
    }
}

// MARK: Core Audio

/// The real tap: a `CATapDescription` over the processes, muted, inside a private aggregate
/// device whose input Tether reads. Nothing in Tether's tests runs this.
final class CoreAudioProcessTapping: AudioProcessTapping {
    struct Failure: Error, LocalizedError {
        let step: String
        let status: OSStatus
        var errorDescription: String? { "\(step) failed (\(status))" }
    }

    func tap(processes: [pid_t], deliver: @escaping @Sendable (SoundSamples) -> Void) throws -> any AudioProcessTap {
        try CoreAudioTap(pids: processes, deliver: deliver)
    }
}

private final class CoreAudioTap: AudioProcessTap, @unchecked Sendable {
    // Set once in init and read-only after, apart from `objects`, which is under `lock`.
    private var tapID = AudioObjectID(kAudioObjectUnknown)
    private var aggregateID = AudioObjectID(kAudioObjectUnknown)
    private var procID: AudioDeviceIOProcID?
    private let lock = Mutex<[AudioObjectID]>([])
    private let tapUUID = UUID()
    private let queue = DispatchQueue(label: "dev.tether.simulator-sound", qos: .userInitiated)

    init(pids: [pid_t], deliver: @escaping @Sendable (SoundSamples) -> Void) throws {
        let objects = Self.processObjects(pids)
        lock.withLock { $0 = objects }
        let description = Self.description(of: objects)
        description.uuid = tapUUID
        var tap = AudioObjectID(kAudioObjectUnknown)
        try Self.check("Creating the tap", AudioHardwareCreateProcessTap(description, &tap))
        tapID = tap
        do {
            let tapUID = try Self.string(tap, kAudioTapPropertyUID)
            var format = AudioStreamBasicDescription()
            var size = UInt32(MemoryLayout<AudioStreamBasicDescription>.size)
            var address = Self.address(kAudioTapPropertyFormat)
            try Self.check("Reading the tap's format", AudioObjectGetPropertyData(tap, &address, 0, nil, &size, &format))
            let aggregate: [String: Any] = [
                kAudioAggregateDeviceNameKey: "Tether Simulator Sound",
                kAudioAggregateDeviceUIDKey: UUID().uuidString,
                kAudioAggregateDeviceIsPrivateKey: true,
                kAudioAggregateDeviceIsStackedKey: false,
                kAudioAggregateDeviceTapAutoStartKey: true,
                kAudioAggregateDeviceTapListKey: [[kAudioSubTapUIDKey: tapUID, kAudioSubTapDriftCompensationKey: true]],
            ]
            var device = AudioObjectID(kAudioObjectUnknown)
            try Self.check("Creating the capture device", AudioHardwareCreateAggregateDevice(aggregate as CFDictionary, &device))
            aggregateID = device
            let rate = Int(format.mSampleRate)
            let channels = Int(format.mChannelsPerFrame)
            let interleaved = format.mFormatFlags & kAudioFormatFlagIsNonInterleaved == 0
            var proc: AudioDeviceIOProcID?
            try Self.check("Reading the tap", AudioDeviceCreateIOProcIDWithBlock(&proc, device, queue) { _, input, _, _, _ in
                let samples = Self.samples(input, channels: channels, interleaved: interleaved)
                if !samples.isEmpty { deliver(SoundSamples(sampleRate: rate, channels: channels, samples: samples)) }
            })
            procID = proc
            try Self.check("Starting the capture", AudioDeviceStart(device, proc))
        } catch {
            stop()
            throw error
        }
    }

    deinit { stop() }

    func update(processes: [pid_t]) throws {
        let objects = Self.processObjects(processes)
        guard objects != lock.withLock({ $0 }) else { return }
        var description: CATapDescription? = Self.description(of: objects)
        description?.uuid = tapUUID
        var address = Self.address(kAudioTapPropertyDescription)
        try Self.check("Updating the tap", withUnsafeMutablePointer(to: &description) { pointer in
            AudioObjectSetPropertyData(tapID, &address, 0, nil, UInt32(MemoryLayout<CATapDescription?>.size), pointer)
        })
        lock.withLock { $0 = objects }
    }

    var isAnyProcessPlaying: Bool {
        lock.withLock { $0 }.contains { object in
            var running: UInt32 = 0
            var size = UInt32(MemoryLayout<UInt32>.size)
            var address = Self.address(kAudioProcessPropertyIsRunningOutput)
            return AudioObjectGetPropertyData(object, &address, 0, nil, &size, &running) == noErr && running != 0
        }
    }

    func stop() {
        if aggregateID != kAudioObjectUnknown {
            if let procID {
                AudioDeviceStop(aggregateID, procID)
                AudioDeviceDestroyIOProcID(aggregateID, procID)
            }
            AudioHardwareDestroyAggregateDevice(aggregateID)
            aggregateID = AudioObjectID(kAudioObjectUnknown)
        }
        procID = nil
        if tapID != kAudioObjectUnknown {
            AudioHardwareDestroyProcessTap(tapID)
            tapID = AudioObjectID(kAudioObjectUnknown)
        }
    }

    private static func description(of objects: [AudioObjectID]) -> CATapDescription {
        let description = CATapDescription(stereoMixdownOfProcesses: objects)
        description.name = "Tether Simulator Sound"
        description.isPrivate = true
        description.muteBehavior = .muted
        return description
    }

    /// The Core Audio objects of the processes that have one (a process gets one once it uses audio).
    private static func processObjects(_ pids: [pid_t]) -> [AudioObjectID] {
        pids.compactMap { pid in
            var pid = pid
            var object = AudioObjectID(kAudioObjectUnknown)
            var size = UInt32(MemoryLayout<AudioObjectID>.size)
            var address = address(kAudioHardwarePropertyTranslatePIDToProcessObject)
            let status = AudioObjectGetPropertyData(
                AudioObjectID(kAudioObjectSystemObject), &address, UInt32(MemoryLayout<pid_t>.size), &pid, &size, &object)
            return status == noErr && object != kAudioObjectUnknown ? object : nil
        }
    }

    private static func samples(_ list: UnsafePointer<AudioBufferList>, channels: Int, interleaved: Bool) -> [Float] {
        let buffers = UnsafeMutableAudioBufferListPointer(UnsafeMutablePointer(mutating: list))
        if interleaved {
            guard let buffer = buffers.first, let data = buffer.mData else { return [] }
            let count = Int(buffer.mDataByteSize) / MemoryLayout<Float>.size
            return Array(UnsafeBufferPointer(start: data.assumingMemoryBound(to: Float.self), count: count))
        }
        let planes = buffers.prefix(channels).map { buffer -> UnsafeBufferPointer<Float> in
            UnsafeBufferPointer(
                start: buffer.mData?.assumingMemoryBound(to: Float.self),
                count: Int(buffer.mDataByteSize) / MemoryLayout<Float>.size)
        }
        guard let frames = planes.map(\.count).min(), frames > 0 else { return [] }
        var out = [Float]()
        out.reserveCapacity(frames * planes.count)
        for frame in 0..<frames {
            for plane in planes { out.append(plane[frame]) }
        }
        return out
    }

    private static func address(_ selector: AudioObjectPropertySelector) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress(mSelector: selector, mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
    }

    private static func string(_ object: AudioObjectID, _ selector: AudioObjectPropertySelector) throws -> String {
        var address = address(selector)
        var value: Unmanaged<CFString>?
        var size = UInt32(MemoryLayout<Unmanaged<CFString>?>.size)
        try check("Reading the tap", AudioObjectGetPropertyData(object, &address, 0, nil, &size, &value))
        guard let value else { throw CoreAudioProcessTapping.Failure(step: "Reading the tap", status: kAudioHardwareUnspecifiedError) }
        return value.takeRetainedValue() as String
    }

    private static func check(_ step: String, _ status: OSStatus) throws {
        guard status == noErr else { throw CoreAudioProcessTapping.Failure(step: step, status: status) }
    }
}
