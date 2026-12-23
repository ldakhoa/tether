import Foundation
import Synchronization
import TetherCore

/// What a session knows about the CoreDevice display stream of a device without panels.
struct DisplayStreamState {
    var policy = MirrorSourcePolicy()
    var adaptation = ProfileAdaptation()
    /// Whether this Mac decodes 4:4:4 in hardware, once that has been answered.
    var decodes444: Bool?
    /// The stream running now and what it measured.
    var running: MirrorCandidate?
    var monitor: DeviceStreamMonitor?
    /// It has not shown a picture yet.
    var starting = false
    /// Set to end the running stream: the link cannot carry its profile, or can carry a sharper one.
    var stopRequested = false
    /// The stream ended because the device was locked or its screen off, and starts again when this
    /// is over.
    var waitsFor: DeviceScreenState?
    /// Neither profile could be started over USB: the mirror uses macOS's screen capture until
    /// the connection changes, or tries the stream again when that cannot be opened.
    var capturesInstead = false

    init(timing: PhysicalDeviceBackend.WatchTiming) {
        policy.firstRetry = timing.streamRetry / .seconds(1)
        policy.probation = timing.streamProbation / .seconds(1)
    }
}

extension PhysicalDeviceSession {
    /// Whether this device's mirror can come from the CoreDevice display stream: the device offers
    /// it, Tether's stream helper is installed, and the device has no panels (a foldable's panels
    /// stream through `PanelStream`).
    var offersDisplayStream: Bool {
        mayStream && deviceCtl.panelPreview != nil && !capabilities.contains(.foldable)
            && PhysicalMapping.offersDisplayStream(features: record.features)
    }

    /// Whether the device streams its display to this session, or is starting or stopping to.
    var isStreaming: Bool { mirror.withLock { $0.displayStream.running != nil || $0.streamingPanel != nil } }

    func usesDisplayStream(_ mirror: Mirror) -> Bool {
        offersDisplayStream && !mirror.displayStream.capturesInstead
    }

    /// Whether the mirror belongs on macOS's screen capture while the device is on USB.
    func wantsCapture(_ mirror: Mirror) -> Bool {
        !mirror.captureIsSilent && (mirror.prefersSound || !usesDisplayStream(mirror))
    }

    /// Streams the display into `display` (a screenshot display, which shows screenshots whenever
    /// no stream picture comes) for as long as someone watches it and it is the session's display.
    /// Each round asks the source policy which profile to try on the current link, runs it until
    /// it ends, and tells the policy how it went. What is not the profile's doing does not count
    /// against it: nobody wants the stream any more, the device is locked, or its stream server is
    /// busy for a moment.
    func streamDisplay(_ display: PollingDisplay) async {
        guard let helper = deviceCtl.panelPreview else { return }
        let decodes444 = await self.decodes444()
        mirror.withLock { $0.displayStream.decodes444 = decodes444 }
        var busyAnswers = 0
        while !Task.isCancelled, self.display === display {
            let connection = device.connection ?? .wifi
            let link: MirrorLink = connection == .usb ? .usb : .wifi
            let availability = MirrorSourcePolicy.Availability(links: [link], deviceStream: true, decodes444: decodes444)
            let now = HostClock.now
            let action = mirror.withLock { mirror -> MirrorSourcePolicy.Action? in
                // A display shown before this one is still stopping its stream, or the mirror is
                // moving to macOS's screen capture.
                let moving = mirror.displayStream.capturesInstead && mirror.following != nil
                guard mirror.displayStream.running == nil, !moving else { return nil }
                let action = mirror.displayStream.policy.decide(availability, at: now)
                // Screenshots are always there underneath: they count as started at once.
                if case .start(let candidate) = action, candidate.kind == .screenshots {
                    _ = mirror.displayStream.policy.started(candidate, at: now)
                    return nil
                }
                switch action {
                case .start(let next), .replace(_, let next):
                    mirror.displayStream.running = next
                    mirror.displayStream.starting = true
                case .stop, nil: break
                }
                return action
            }
            let candidate: MirrorCandidate
            switch action {
            case .start(let next), .replace(_, let next): candidate = next
            case .stop, nil:
                if link == .usb { giveUpOnUSB(decodes444: decodes444, at: now) }
                do { try await Task.sleep(for: .milliseconds(250)) } catch { return }
                continue
            }
            guard let profile = candidate.kind.profile else {
                finish(candidate) { $0.ended(candidate) }
                continue
            }
            var pause = Duration.milliseconds(250)
            switch await runDisplayStream(candidate, profile: profile, availability: availability, connection: connection,
                                          display: display, helper: helper) {
            case .unwanted:
                busyAnswers = 0
                finish(candidate) { $0.ended(candidate) }
            case .busy(let reason):
                // Most likely a stream of ours that is still stopping.
                busyAnswers += 1
                if busyAnswers <= Self.busyRetries {
                    finish(candidate) { $0.ended(candidate) }
                    pause = timing.streamBusyRetry
                } else {
                    busyAnswers = 0
                    finish(candidate) { $0.busy(on: link, reason: reason, at: HostClock.now) }
                }
            case .stopped(let reason, let time):
                busyAnswers = 0
                let screen = await readScreenState()
                if !isWanted(display, over: connection) || Task.isCancelled {
                    finish(candidate) { $0.ended(candidate) }
                } else if let screen, screen != .available {
                    finish(candidate, waitingFor: screen) { $0.ended(candidate) }
                    for await state in screenStateUpdates() where state == .available { break }
                    mirror.withLock { $0.displayStream.waitsFor = nil }
                } else {
                    finish(candidate) { $0.stopped(candidate, reason: reason, at: time) }
                }
            }
            do { try await Task.sleep(for: pause) } catch { return }
        }
    }

    /// How often a start is repeated when the device's stream server is busy, before the stream
    /// there is taken for another viewer's.
    private static let busyRetries = 3

    /// How a stream came to its end.
    private enum StreamEnd {
        /// Nobody wants it any more, here or on this link, or the session itself moved on.
        case unwanted
        /// The device's stream server runs another stream.
        case busy(reason: String)
        /// It could not start, or stopped by itself at `time`.
        case stopped(reason: String, time: Double)
    }

    /// Clears the way for the next stream and tells the policy about this one, in one step: a viewer
    /// who has come back may be waiting to start.
    private func finish(_ candidate: MirrorCandidate, waitingFor screen: DeviceScreenState? = nil,
                        _ tell: (inout MirrorSourcePolicy) -> Void) {
        mirror.withLock { mirror in
            mirror.displayStream.running = nil
            mirror.displayStream.starting = false
            mirror.displayStream.waitsFor = screen
            tell(&mirror.displayStream.policy)
        }
    }

    /// Whether `display` is still what the session shows, over the same connection.
    private func isWanted(_ display: PollingDisplay, over connection: DeviceConnection) -> Bool {
        mirror.withLock { mirror in
            !mirror.invalidated && mirror.polling === display && (mirror.device.connection ?? .wifi) == connection
        }
    }

    /// Over USB, when both profiles are waiting out failures, macOS's screen capture is the better
    /// fallback than screenshots: hand the mirror to it until the connection changes. Without camera
    /// access it cannot be opened; it is then left alone for `captureRetry`, and the stream is tried
    /// again when its pause is over. One that was opened and sent no picture is not tried again.
    private func giveUpOnUSB(decodes444: Bool, at time: Double) {
        mirror.withLock { mirror in
            let policy = mirror.displayStream.policy
            let streams: [MirrorSourceKind] = decodes444 ? [.remoteDesktop, .standard] : [.standard]
            let waiting = streams.allSatisfy { (policy.failures[MirrorCandidate(.usb, $0)]?.retryAt ?? -.infinity) > time }
            guard waiting, mirror.displayStream.running == nil, !mirror.captureIsSilent, !mirror.invalidated,
                  mirror.following == nil else { return }
            if let missed = mirror.captureMissedAt, ContinuousClock.now - missed < captureRetry { return }
            mirror.displayStream.capturesInstead = true
            mirror.wanted = .usb
            mirror.following = Task { [weak self] in await self?.followConnection() }
        }
    }

    /// Runs one stream until it ends. `running` stays set: the caller clears it with `finish`.
    private func runDisplayStream(_ candidate: MirrorCandidate, profile: DeviceStreamProfile,
                                  availability: MirrorSourcePolicy.Availability, connection: DeviceConnection,
                                  display: PollingDisplay, helper: URL) async -> StreamEnd {
        let monitor = DeviceStreamMonitor()
        mirror.withLock { mirror in
            mirror.displayStream.monitor = monitor
            mirror.displayStream.stopRequested = false
            mirror.displayStream.adaptation = ProfileAdaptation()
        }
        defer {
            mirror.withLock { mirror in
                mirror.displayStream.monitor = nil
                mirror.displayStream.starting = false
            }
        }
        let (address, displayID): (String, Int)
        switch await streamTarget(over: connection) {
        case .found(let found, let display): (address, displayID) = (found, display)
        case .moved: return .unwanted
        case .unreachable:
            guard !Task.isCancelled, isWanted(display, over: connection) else { return .unwanted }
            return .stopped(reason: "The device's display service could not be reached", time: HostClock.now)
        }
        let starter: any DeviceStreamStarter = streamStarter?(profile)
            ?? HelperStreamStarter(helper: helper, arguments: ["--stream", device.id.rawValue, "display=\(displayID)"],
                                   options: ["--profile", profile.rawValue, "--ledger", streamLedger.folder.path])
        let (size, colorSpaceName) = (displayInfo.pixelSize, displayInfo.colorSpaceName)
        let stream = DeviceStreamConnection(address: address, starter: starter,
                                            screen: PanelResolution(width: Int(size.width), height: Int(size.height)), monitor: monitor)
        let watcher = Task { [weak self] in await self?.adapt(candidate, availability: availability, monitor: monitor) }
        defer { watcher.cancel() }
        let endedAt = Mutex<Double?>(nil)
        let delivered = await stream.run(attached: { [weak self] in
            guard let self, self.isWanted(display, over: connection) else { return false }
            return !self.mirror.withLock { $0.displayStream.stopRequested }
        }, receive: { [weak self] frame in
            guard let self, self.display === display else { return false }
            display.show(frame, undeclared: colorSpaceName)
            display.setLiveStream(true)
            self.mirror.withLock { mirror in
                if mirror.displayStream.policy.pending?.candidate == candidate {
                    _ = mirror.displayStream.policy.started(candidate, at: HostClock.now)
                    mirror.displayStream.starting = false
                }
            }
            return true
        }, ended: {
            endedAt.withLock { $0 = HostClock.now }
            // Screenshots take over now, while the device is told to stop.
            display.setLiveStream(false)
        })
        let time = endedAt.withLock { $0 } ?? HostClock.now
        let (stopRequested, shownAt) = mirror.withLock { ($0.displayStream.stopRequested, $0.displayStream.policy.currentSince) }
        guard !Task.isCancelled, !stopRequested, isWanted(display, over: connection) else { return .unwanted }
        if delivered { return .stopped(reason: "The stream ended after \(Int((time - shownAt).rounded())) s", time: time) }
        guard let answer = monitor.answer else { return .stopped(reason: "The stream did not start", time: time) }
        guard let error = answer.error else { return .stopped(reason: "The device sent no picture", time: time) }
        return answer.busy == true ? .busy(reason: error) : .stopped(reason: error, time: time)
    }

    /// Once a second, decides from what the stream measured whether the link can carry the
    /// Remote Desktop profile; after a minute of good stream, forgets the profile's past failures.
    /// A standard stream that has been good for `streamSteady` gives way to the Remote Desktop
    /// profile once that one's pause is over and the screen is still: nobody sees the change then.
    private func adapt(_ candidate: MirrorCandidate, availability: MirrorSourcePolicy.Availability, monitor: DeviceStreamMonitor) async {
        while !Task.isCancelled {
            do { try await Task.sleep(for: .seconds(1)) } catch { return }
            guard let statistics = monitor.statistics, statistics.frames > 0 else { continue }
            let now = HostClock.now
            let isScreenAvailable = self.isScreenAvailable
            let bad = mirror.withLock { mirror -> String? in
                guard !mirror.displayStream.stopRequested else { return nil }
                switch mirror.displayStream.adaptation.second(statistics, at: now) {
                case .keep: break
                case .settled: mirror.displayStream.policy.healthy(candidate)
                case .downgrade(let reason): return candidate.kind == .remoteDesktop ? reason : nil
                }
                if statistics.isStill, isScreenAvailable,
                   mirror.displayStream.adaptation.isGood(for: timing.streamSteady / .seconds(1), at: now),
                   mirror.displayStream.policy.offersSharperStream(than: candidate, availability, at: now) {
                    mirror.displayStream.policy.ended(candidate)
                    mirror.displayStream.stopRequested = true
                }
                return nil
            }
            guard let bad else { continue }
            // A device that is locked stops in the middle of a picture, which looks like a bad link. The
            // stream then ends by itself, or goes on once the device is unlocked.
            if let screen = await readScreenState(), screen != .available { continue }
            mirror.withLock { mirror in
                // Asking took a moment, and this stream may be over.
                guard !Task.isCancelled, mirror.displayStream.monitor === monitor, !mirror.displayStream.stopRequested else { return }
                mirror.displayStream.policy.failed(candidate, reason: bad, at: HostClock.now)
                mirror.displayStream.stopRequested = true
            }
        }
    }

    private enum StreamTarget {
        /// The device's address on the CoreDevice tunnel and the identifier of its main display.
        case found(address: String, display: Int)
        /// The device is on another connection than the session knew, which follows it now.
        case moved
        case unreachable
    }

    /// Looks up where the device can be reached, for a stream meant to run over `connection`.
    private func streamTarget(over connection: DeviceConnection) async -> StreamTarget {
        guard let devices = try? await deviceCtl.run(["list", "devices"], as: DeviceListResult.self,
                                                     operation: "locate the video tunnel", timeout: .seconds(5)),
              let listed = devices.devices.first(where: { $0.identifier == device.id.rawValue }) else { return .unreachable }
        // The tunnel goes over the cable or the air whichever the session believes, and what is allowed
        // and measured depends on that: no stream starts before the session knows.
        if follows(listed, awayFrom: connection) { return .moved }
        guard PhysicalMapping.offersDisplayStream(features: listed.featureIdentifiers),
              let address = PhysicalMapping.tunnelAddress(of: listed),
              let displays = try? await readDisplays(timeout: .seconds(10)),
              let display = displays.primary?.displayId else { return .unreachable }
        return .found(address: address, display: display)
    }

    /// Has the session follow a device that is listed on another connection than `connection`. False
    /// when it is still there, or its connection is of a kind that says nothing.
    func follows(_ listed: DCDevice, awayFrom connection: DeviceConnection) -> Bool {
        guard let descriptor = PhysicalMapping.record(for: listed)?.descriptor, let now = descriptor.connection,
              now != connection else { return false }
        follow(descriptor)
        return true
    }

    /// The mirror's source in a few words from what the running stream measured, for example
    /// "HEVC 4:4:4 · 60 fps · 28 Mbit/s · Wi-Fi", with the reason when a lesser source is in use.
    /// A still screen reads "HEVC 4:4:4 · Wi-Fi": the device sends nothing while nothing moves.
    /// While screenshots are shown it says what the stream is waiting for. Nil when the display stream
    /// plays no part.
    var displayStreamDescription: String? {
        mirror.withLock { mirror -> String? in
            guard usesDisplayStream(mirror), mirror.panel == nil, mirror.capture == nil else { return nil }
            let state = mirror.displayStream
            let link = state.running?.link ?? (mirror.device.connection == .usb ? .usb : .wifi)
            let availability = MirrorSourcePolicy.Availability(links: [link], deviceStream: true, decodes444: state.decodes444 ?? true)
            let reason = state.policy.reason(availability, at: HostClock.now)
            if state.running != nil, mirror.polling?.receivingVideo == true, let statistics = state.monitor?.statistics {
                return statistics.description(over: link, reason: reason)
            }
            let detail: String? = if state.starting {
                "starting"
            } else if let screen = state.waitsFor {
                screen == .locked || screen == .asleep(locked: true) ? "the device is locked" : "the screen is off"
            } else {
                state.policy.failures.filter { $0.key.link == link }.min { $0.key.kind < $1.key.kind }?.value.reason
            }
            return ["Screenshots", link.displayName, detail.map { "display stream: \($0)" }].compactMap { $0 }.joined(separator: " · ")
        }
    }
}

extension DeviceStreamStatistics {
    /// The running stream in a few words. `reason` says why the sharper profile is not in use.
    func description(over link: MirrorLink, reason: String? = nil) -> String {
        var parts = [profile.displayName]
        if !isStill {
            parts.append("\(Int(shownPerSecond.rounded())) fps")
            let rate = megabitsPerSecond
            parts.append(rate < 10 ? String(format: "%.1f Mbit/s", rate) : "\(Int(rate.rounded())) Mbit/s")
        }
        parts.append(link.displayName)
        if profile == .standard, let reason { parts.append("4:4:4 off: \(reason)") }
        return parts.joined(separator: " · ")
    }
}

/// What this Mac can do with the display stream.
enum DeviceStreamSupport {
    private static let cached = Mutex<Bool?>(nil)

    /// Whether this Mac decodes HEVC 4:4:4 in hardware, found by coding one small 4:4:4 picture
    /// and decoding it with a decoder that must be hardware. Answered once per process.
    static func decodes444InHardware() async -> Bool {
        if let known = cached.withLock({ $0 }) { return known }
        let answer = await Task.detached(priority: .utility) { probe444() }.value
        cached.withLock { $0 = answer }
        return answer
    }

    static func probe444() -> Bool {
        guard let encoder = SyntheticEncoder(width: 256, height: 256, tiles: 1, chroma444: true, bitsPerSecond: 2_000_000),
              let pictures = encoder.frame(0, key: true), let units = pictures.first else { return false }
        return PanelHEVC.decodesInHardware(units)
    }
}
