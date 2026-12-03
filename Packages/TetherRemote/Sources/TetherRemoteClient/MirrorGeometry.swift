import CoreGraphics
import Foundation

/// Where things are on the mirrored picture. The math lives in the Rust core (shared with other
/// clients); this turns it into CoreGraphics types.
public enum MirrorGeometry {
    /// The device's point size as it looks now: portrait size, turned for landscape.
    public static func uprightSize(of info: StreamInfo, orientation: RemoteOrientation) -> CGSize {
        let size = mirrorUprightSize(native: MirrorSize(width: Double(info.pointWidth), height: Double(info.pointHeight)), orientation: orientation)
        return CGSize(width: size.width, height: size.height)
    }

    /// The rectangle the picture fills inside a view of `viewSize`, keeping its aspect ratio.
    public static func pictureFrame(in viewSize: CGSize, info: StreamInfo, orientation: RemoteOrientation) -> CGRect {
        let content = uprightSize(of: info, orientation: orientation)
        let rect = mirrorAspectFit(
            content: MirrorSize(width: content.width, height: content.height),
            container: MirrorSize(width: viewSize.width, height: viewSize.height)
        )
        return CGRect(x: rect.x, y: rect.y, width: rect.width, height: rect.height)
    }

    /// A point in the view, as normalized native coordinates (0...1 across the portrait screen),
    /// or nil when the point is off the picture. Clamped to the screen's edge, so a drag that
    /// leaves the picture keeps going along the edge.
    public static func normalizedPoint(
        _ point: CGPoint, in viewSize: CGSize, info: StreamInfo, orientation: RemoteOrientation, clamped: Bool = false
    ) -> CGPoint? {
        let native = MirrorSize(width: Double(info.pointWidth), height: Double(info.pointHeight))
        let view = MirrorSize(width: viewSize.width, height: viewSize.height)
        let mirrorPoint = MirrorPoint(x: point.x, y: point.y)
        guard native.width > 0, native.height > 0 else { return nil }
        if !clamped && !mirrorViewPointIsOnPicture(point: mirrorPoint, view: view, native: native, orientation: orientation) {
            return nil
        }
        // The core answers in normalized native coordinates already.
        guard let result = mirrorViewToNative(point: mirrorPoint, view: view, native: native, orientation: orientation) else { return nil }
        return CGPoint(x: result.x, y: result.y)
    }

    /// A touch for `RemoteSession.sendTouches`.
    public static func touch(finger: Int, phase: RemoteTouchPhase, at normalized: CGPoint) -> RemoteTouch {
        RemoteTouch(finger: UInt8(clamping: finger), phase: phase, x: Float(normalized.x), y: Float(normalized.y))
    }

    /// How many quarter turns clockwise turn the native picture upright.
    public static func quarterTurns(_ orientation: RemoteOrientation) -> Int {
        Int(mirrorQuarterTurnsToUpright(orientation: orientation))
    }
}
