import Darwin
import Foundation
import Synchronization
import TetherCore

/// Runs the synthetic device against the real receiver on this Mac, in real time over UDP on the
/// loopback interface, and measures the receiving side: frame rate and pacing of the pictures
/// shown, decode time, processor time per frame and how long the picture takes to come back after
/// a loss. Behind `tether-physical stream-simulate`.
///
/// The sender is part of the same process: its coding time and processor use are this Mac's,
/// not a device's, and the process total includes them.
public struct LiveStreamSimulation: Sendable {
    public var profile: DeviceStreamProfile
    public var width: Int
    public var height: Int
    public var megabits: Double
    public var seconds: Double
    public var conditions = NetworkConditions()

    public init(profile: DeviceStreamProfile, width: Int = 1320, height: Int = 2868, megabits: Double? = nil, seconds: Double = 10) {
        self.profile = profile
        self.width = width
        self.height = height
        self.megabits = megabits ?? (profile == .remoteDesktop ? 28 : 6)
        self.seconds = seconds
    }

    public struct Distribution: Codable, Sendable, Equatable {
        public var count: Int
        public var mean: Double
        public var p50: Double
        public var p95: Double
        public var p99: Double
        public var max: Double

        init(_ values: [Double]) {
            let sorted = values.sorted()
            func at(_ fraction: Double) -> Double {
                sorted.isEmpty ? 0 : sorted[Swift.min(sorted.count - 1, Int((Double(sorted.count - 1) * fraction).rounded()))]
            }
            count = sorted.count
            mean = sorted.isEmpty ? 0 : sorted.reduce(0, +) / Double(sorted.count)
            p50 = at(0.5)
            p95 = at(0.95)
            p99 = at(0.99)
            max = sorted.last ?? 0
        }
    }

    public struct Report: Codable, Sendable {
        public var profile: DeviceStreamProfile
        public var width: Int
        public var height: Int
        public var megabits: Double
        public var seconds: Double
        public var answer: DeviceStreamAnswer?
        public var framesSent = 0
        public var keyFramesSent = 0
        public var packetsSent = 0
        public var packetsDropped = 0
        /// Requests for a fresh picture the sender received.
        public var refreshRequests = 0
        public var acknowledgements = 0
        /// The synthetic sender's coding time per frame (this Mac's encoder, not a device's).
        public var encodeMilliseconds: Distribution
        public var framesShown = 0
        /// Pictures shown per second between the first and the last one shown.
        public var shownPerSecond = 0.0
        /// Time between two pictures shown.
        public var intervalMilliseconds: Distribution
        /// From the sender handing a frame's packets to the socket to the picture being shown.
        public var latencyMilliseconds: Distribution
        public var decodeMilliseconds: Distribution
        /// Processor time of the decoding thread per decoded frame.
        public var decodeCPUMilliseconds: Distribution
        /// Processor time of the whole process (sender included) per picture shown.
        public var processCPUMillisecondsPerFrame = 0.0
        /// Pictures whose marks did not read as a frame number and the four strip positions.
        public var wrongPictures = 0
        /// For each burst, seconds from its end to the next picture shown.
        public var burstRecoveries: [Double] = []
        public var longestFreezeMilliseconds = 0.0
        public var statistics: DeviceStreamStatistics?
    }

    /// Runs for `seconds` and reports. `timings` and `record` are written as `DeviceStreamMonitor`
    /// describes.
    public func run(timings: FileHandle? = nil, record: FileHandle? = nil) async -> Report {
        var starter = SyntheticStreamStarter(profile: profile, width: width, height: height, megabits: megabits)
        starter.conditions = conditions
        let monitor = DeviceStreamMonitor(timings: timings, record: record, collect: true)
        let connection = DeviceStreamConnection(address: "::1", starter: starter,
                                                screen: PanelResolution(width: width, height: height), monitor: monitor)
        let shown = Mutex<[(time: Double, frame: Int?)]>([])
        let deadline = HostClock.now + seconds + 0.5
        let cpuBefore = Self.processCPU()
        _ = await connection.run(attached: { HostClock.now < deadline }) { frame in
            let marks = SyntheticEncoder.marks(in: frame.surface)
            let time = HostClock.now
            let first = marks.first.flatMap { $0 }
            let consistent = marks.enumerated().allSatisfy { $0.element?.frame == first?.frame && $0.element?.strip == $0.offset }
            shown.withLock { $0.append((time, consistent ? first?.frame : nil)) }
            return true
        }
        let cpu = Self.processCPU() - cpuBefore
        let sent = starter.report.values
        let pictures = shown.withLock { $0 }
        let times = pictures.map(\.time)
        let intervals = zip(times.dropFirst(), times).map { ($0 - $1) * 1000 }
        let latencies = pictures.compactMap { picture in
            picture.frame.flatMap { sent.sendTimes[$0] }.map { (picture.time - $0) * 1000 }
        }
        let collected = monitor.collected
        var report = Report(profile: profile, width: width, height: height, megabits: megabits, seconds: seconds,
                            answer: monitor.answer, encodeMilliseconds: Distribution(sent.encodeMilliseconds),
                            intervalMilliseconds: Distribution(intervals), latencyMilliseconds: Distribution(latencies),
                            decodeMilliseconds: Distribution(collected.map(\.decodeMilliseconds)),
                            decodeCPUMilliseconds: Distribution(collected.map(\.decodeCPUMilliseconds)))
        report.framesSent = sent.framesSent
        report.keyFramesSent = sent.keyFramesSent
        report.packetsSent = sent.packetsSent
        report.packetsDropped = sent.packetsDropped
        report.refreshRequests = sent.refreshRequests
        report.acknowledgements = sent.acknowledgements
        report.framesShown = pictures.count
        if let first = times.first, let last = times.last, last > first {
            report.shownPerSecond = Double(times.count - 1) / (last - first)
        }
        report.processCPUMillisecondsPerFrame = pictures.isEmpty ? 0 : cpu * 1000 / Double(pictures.count)
        report.wrongPictures = pictures.count { $0.frame == nil }
        report.longestFreezeMilliseconds = intervals.max() ?? 0
        if let start = sent.start {
            report.burstRecoveries = conditions.bursts.compactMap { burst in
                times.first { $0 > start + burst.upperBound }.map { $0 - (start + burst.upperBound) }
            }
        }
        report.statistics = monitor.statistics
        return report
    }

    /// User and system time of this process, in seconds.
    static func processCPU() -> Double {
        var usage = rusage()
        getrusage(RUSAGE_SELF, &usage)
        func seconds(_ value: timeval) -> Double { Double(value.tv_sec) + Double(value.tv_usec) / 1e6 }
        return seconds(usage.ru_utime) + seconds(usage.ru_stime)
    }
}
