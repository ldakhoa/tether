import AppKit
import ScreenCaptureKit
import Synchronization

/// Which frame each refresh showed, from a capture of the part of the display where this tool's window is:
/// a check of what `DisplayWatch` says.
///
/// It captures the display and not the window. A picture of one window is made for the capture alone, later
/// in the refresh than that of the display, and has newer frames in it than anyone sees.
final class Glass: NSObject, SCStreamOutput, SCStreamDelegate, Sendable {
    private struct State {
        var seen: [Records<(number: Int, time: TimeInterval)>]
        var error: String?
    }

    /// Where in the window each mirror is, from left to right.
    private let places: [Range<CGFloat>]
    private let state: Mutex<State>
    @MainActor private var stream: SCStream?

    init(places: [Range<CGFloat>], frames: Int) {
        self.places = places
        state = Mutex(State(seen: places.map { _ in Records(room: frames, filledWith: (-1, 0)) }))
    }

    /// For each mirror, its frames' numbers modulo 65,536 and the time of the refresh that first
    /// showed each.
    var seen: [[(number: Int, time: TimeInterval)]] { state.withLock { $0.seen.map { Array($0.all) } } }
    var error: String? { state.withLock { $0.error } }

    @MainActor
    func start(window: NSWindow, screen: NSScreen) async throws {
        let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: false)
        let displayID = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? CGDirectDisplayID
        guard let own = content.windows.first(where: { $0.windowID == CGWindowID(window.windowNumber) }),
              let display = content.displays.first(where: { $0.displayID == displayID })
        else { throw Failure("The capture does not list this tool's window.") }
        // Nobody else's window may be in the picture.
        let above = CGWindowListCopyWindowInfo([.optionOnScreenAboveWindow], CGWindowID(window.windowNumber)) as? [[String: Any]] ?? []
        for other in above where other[kCGWindowOwnerPID as String] as? pid_t != getpid() && (other[kCGWindowAlpha as String] as? Double ?? 1) > 0 {
            guard let bounds = (other[kCGWindowBounds as String] as? NSDictionary).flatMap({ CGRect(dictionaryRepresentation: $0) }),
                  !bounds.intersects(own.frame)
            else { throw Failure("Another window lies over this tool's. Find a free place for it with --at.") }
        }
        // The strip with the numbers is enough, and little work for the window server.
        let strip = CGRect(x: window.frame.minX - screen.frame.minX, y: screen.frame.maxY - window.frame.maxY,
                           width: window.frame.width, height: (window.frame.height / 24).rounded(.down))
        let configuration = SCStreamConfiguration()
        configuration.sourceRect = strip
        configuration.width = Int(strip.width)
        configuration.height = Int(strip.height)
        configuration.minimumFrameInterval = .zero
        configuration.queueDepth = 8
        configuration.pixelFormat = kCVPixelFormatType_32BGRA
        configuration.showsCursor = false
        let stream = SCStream(filter: SCContentFilter(display: display, excludingWindows: []), configuration: configuration, delegate: self)
        try stream.addStreamOutput(self, type: .screen, sampleHandlerQueue: DispatchQueue(label: "capture", qos: .userInteractive))
        try await stream.startCapture()
        self.stream = stream
    }

    @MainActor
    func stop() async {
        try? await stream?.stopCapture()
        stream = nil
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer, of type: SCStreamOutputType) {
        guard type == .screen, let buffer = sample.imageBuffer,
              let info = (CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false) as? [[SCStreamFrameInfo: Any]])?.first,
              info[.status] as? Int == SCFrameStatus.complete.rawValue, let ticks = info[.displayTime] as? UInt64
        else { return }
        let numbers = places.map { NumberedPictures.number(in: buffer, columns: $0) }
        state.withLock { state in
            for (mirror, number) in numbers.enumerated() where state.seen[mirror].all.last?.number != number {
                state.seen[mirror].append((number, TimeInterval(ticks) / ticksPerSecond))
            }
        }
    }

    func stream(_ stream: SCStream, didStopWithError error: any Error) {
        state.withLock { $0.error = error.localizedDescription }
    }
}
