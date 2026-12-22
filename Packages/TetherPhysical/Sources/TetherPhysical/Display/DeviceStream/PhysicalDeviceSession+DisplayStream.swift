import Foundation
import Synchronization
import TetherCore

/// What a session knows about the CoreDevice display stream of a device without panels.
struct DisplayStreamState {
    var policy = MirrorSourcePolicy()
    var adaptation = ProfileAdaptation()
    /// The stream running now and what it measured.
    var running: MirrorCandidate?
    var link: MirrorLink?
    var monitor: DeviceStreamMonitor?
    /// Set to end the running stream (the link cannot carry its profile).
    var stopRequested = false
    /// Neither profile could be started over USB: the mirror uses macOS's screen capture until
    /// the connection changes, or tries the stream again when that cannot be opened.
    var capturesInstead = false

    init(firstRetry: Duration) {
        policy.firstRetry = firstRetry / .seconds(1)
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

    func usesDisplayStream(_ mirror: Mirror) -> Bool {
        offersDisplayStream && !mirror.displayStream.capturesInstead
    }

    /// Whether the mirror belongs on macOS's screen capture while the device is on USB.
    func wantsCapture(_ mirror: Mirror) -> Bool {
        mirror.prefersSound || !usesDisplayStream(mirror)
    }

    /// Whether the device streams its display to this session, or is starting or stopping to.
    var isStreaming: Bool { mirror.withLock { $0.displayStream.running != nil || $0.streamingPanel != nil } }

    /// Streams the display into `display` (a screenshot display, which shows screenshots whenever
    /// no stream picture comes) for as long as someone watches it and it is the session's display.
    /// Each round asks the source policy which profile to try on the current link, runs it until
    /// it ends, and tells the policy how it went.
    func streamDisplay(_ display: PollingDisplay) async {
        guard let helper = deviceCtl.panelPreview else { return }
        let decodes444 = await DeviceStreamSupport.decodes444InHardware()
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
                case .start(let next), .replace(_, let next): mirror.displayStream.running = next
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
                mirror.withLock { $0.displayStream.running = nil }
                continue
            }
            await runDisplayStream(candidate, profile: profile, connection: connection, display: display, helper: helper)
            do { try await Task.sleep(for: .milliseconds(250)) } catch { return }
        }
    }

    /// Over USB, when both profiles are waiting out failures, macOS's screen capture is the better
    /// fallback than screenshots: hand the mirror to it until the connection changes. Without camera
    /// access it cannot be opened; it is then left alone for `captureRetry`, and the stream is tried
    /// again when its pause is over.
    private func giveUpOnUSB(decodes444: Bool, at time: Double) {
        mirror.withLock { mirror in
            let policy = mirror.displayStream.policy
            let streams: [MirrorSourceKind] = decodes444 ? [.remoteDesktop, .standard] : [.standard]
            let waiting = streams.allSatisfy { (policy.failures[MirrorCandidate(.usb, $0)]?.retryAt ?? -.infinity) > time }
            guard waiting, mirror.displayStream.running == nil, !mirror.invalidated, mirror.following == nil else { return }
            if let missed = mirror.captureMissedAt, ContinuousClock.now - missed < captureRetry { return }
            mirror.displayStream.capturesInstead = true
            mirror.wanted = .usb
            mirror.following = Task { [weak self] in await self?.followConnection() }
        }
    }

    private func runDisplayStream(_ candidate: MirrorCandidate, profile: DeviceStreamProfile, connection: DeviceConnection,
                                  display: PollingDisplay, helper: URL) async {
        let monitor = DeviceStreamMonitor()
        mirror.withLock { mirror in
            mirror.displayStream.link = candidate.link
            mirror.displayStream.monitor = monitor
            mirror.displayStream.stopRequested = false
            mirror.displayStream.adaptation = ProfileAdaptation()
        }
        defer {
            display.setLiveStream(false)
            mirror.withLock { mirror in
                mirror.displayStream.running = nil
                mirror.displayStream.monitor = nil
            }
        }
        guard let (address, displayID) = await streamTarget() else {
            fail(candidate, reason: "The device's display service could not be reached")
            return
        }
        let starter: any DeviceStreamStarter = streamStarter?(profile) ?? HelperStreamStarter(helper: helper, arguments: ["--stream", device.id.rawValue, "display=\(displayID)"],
                                          options: ["--profile", profile.rawValue, "--ledger", streamLedger.folder.path])
        let (size, colorSpaceName) = (displayInfo.pixelSize, displayInfo.colorSpaceName)
        let stream = DeviceStreamConnection(address: address, starter: starter,
                                            screen: PanelResolution(width: Int(size.width), height: Int(size.height)), monitor: monitor)
        let watcher = Task { [weak self] in await self?.adapt(candidate, monitor: monitor) }
        defer { watcher.cancel() }
        let delivered = await stream.run(attached: { [weak self] in
            self?.mirror.withLock { mirror in
                !mirror.invalidated && mirror.polling === display && mirror.device.connection == connection
                    && !mirror.displayStream.stopRequested
            } ?? false
        }, receive: { [weak self] frame in
            guard let self, self.display === display else { return false }
            display.show(frame, undeclared: colorSpaceName)
            display.setLiveStream(true)
            self.mirror.withLock { mirror in
                if mirror.displayStream.policy.pending?.candidate == candidate {
                    _ = mirror.displayStream.policy.started(candidate, at: HostClock.now)
                }
            }
            return true
        }, ended: {
            // Screenshots take over now, while the device is told to stop.
            display.setLiveStream(false)
        })
        let (stopRequested, sameLink) = mirror.withLock { ($0.displayStream.stopRequested, $0.device.connection == connection) }
        if stopRequested { return }
        if !delivered {
            let answer = monitor.answer
            let reason = answer?.error ?? (sameLink ? "The device sent no picture" : nil)
            if let reason { fail(candidate, reason: reason) } else { end(candidate) }
        } else {
            // It ran and stopped: the link changed, or the device ended it. Try again from the top.
            end(candidate)
        }
    }

    private func fail(_ candidate: MirrorCandidate, reason: String) {
        mirror.withLock { $0.displayStream.policy.failed(candidate, reason: reason, at: HostClock.now) }
    }

    private func end(_ candidate: MirrorCandidate) {
        mirror.withLock { $0.displayStream.policy.ended(candidate) }
    }

    /// Once a second, decides from what the stream measured whether the link can carry the
    /// Remote Desktop profile; after a minute of good stream, forgets the profile's past failures.
    private func adapt(_ candidate: MirrorCandidate, monitor: DeviceStreamMonitor) async {
        while !Task.isCancelled {
            do { try await Task.sleep(for: .seconds(1)) } catch { return }
            guard let statistics = monitor.statistics, statistics.frames > 0 else { continue }
            let now = HostClock.now
            mirror.withLock { mirror in
                switch mirror.displayStream.adaptation.second(statistics, at: now) {
                case .keep: break
                case .settled: mirror.displayStream.policy.healthy(candidate)
                case .downgrade(let reason):
                    guard candidate.kind == .remoteDesktop else { return }
                    mirror.displayStream.policy.failed(candidate, reason: reason, at: now)
                    mirror.displayStream.stopRequested = true
                }
            }
        }
    }

    /// The device's address on the CoreDevice tunnel and the identifier of its main display.
    private func streamTarget() async -> (address: String, display: Int)? {
        guard let devices = try? await deviceCtl.run(["list", "devices"], as: DeviceListResult.self,
                                                     operation: "locate the video tunnel", timeout: .seconds(5)),
              let listed = devices.devices.first(where: { $0.identifier == device.id.rawValue }),
              PhysicalMapping.offersDisplayStream(features: listed.featureIdentifiers),
              let address = PhysicalMapping.tunnelAddress(of: listed),
              let displays = try? await readDisplays(timeout: .seconds(10)),
              let display = displays.primary?.displayId else { return nil }
        return (address, display)
    }

    /// The mirror's source in a few words from what the running stream measured, for example
    /// "HEVC 4:4:4 · 60 fps · 28 Mbit/s · Wi-Fi", with the reason when a lesser source is in use.
    /// A still screen reads "HEVC 4:4:4 · Wi-Fi": the device sends nothing while nothing moves.
    /// Nil when the display stream plays no part.
    var displayStreamDescription: String? {
        mirror.withLock { mirror -> String? in
            guard usesDisplayStream(mirror), mirror.panel == nil, mirror.capture == nil else { return nil }
            let state = mirror.displayStream
            let link = state.link ?? (mirror.device.connection == .usb ? .usb : .wifi)
            let availability = MirrorSourcePolicy.Availability(links: [link], deviceStream: true, decodes444: DeviceStreamSupport.knownDecodes444 ?? true)
            let reason = state.policy.reason(availability, at: HostClock.now)
            if state.running != nil, mirror.polling?.receivingVideo == true, let statistics = state.monitor?.statistics {
                return statistics.description(over: link, reason: reason)
            }
            let failure = state.policy.failures.filter { $0.key.link == link }.min { $0.key.kind < $1.key.kind }?.value.reason
            return ["Screenshots", link.displayName, failure.map { "display stream: \($0)" }].compactMap { $0 }.joined(separator: " · ")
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

    /// Whether `decodes444InHardware` has been answered, and its answer.
    static var knownDecodes444: Bool? { cached.withLock { $0 } }

    /// Whether this Mac decodes HEVC 4:4:4 in hardware, found by coding one small 4:4:4 picture
    /// and decoding it with a decoder that must be hardware. Answered once per process.
    static func decodes444InHardware() async -> Bool {
        if let known = knownDecodes444 { return known }
        let answer = await Task.detached(priority: .utility) { probe444() }.value
        cached.withLock { $0 = answer }
        return answer
    }

    private static func probe444() -> Bool {
        guard let encoder = SyntheticEncoder(width: 256, height: 256, tiles: 1, chroma444: true, bitsPerSecond: 2_000_000),
              let pictures = encoder.frame(0, key: true), let units = pictures.first else { return false }
        return PanelHEVC.decodesInHardware(units)
    }
}
