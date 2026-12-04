import CoreGraphics
import Foundation

/// Maps rectangles in a page to the device screen.
///
/// The page only knows CSS pixels relative to its viewport; it does not know where its web view
/// sits on the screen. Given that (`contentFrame`, the screen rectangle in points where the
/// page's visual viewport is drawn, from the web view's frame in the accessibility tree or the
/// app's own layout), an element's rectangle maps linearly: one CSS pixel is
/// `contentFrame.width / visualWidth` points, which folds in pinch zoom and page scale.
public enum WebScreenMapping {
    /// The element's rectangle on the screen, in points.
    public static func screenRect(of element: WebElementRect, contentFrame: CGRect) -> CGRect {
        let viewport = element.viewport
        let scale = viewport.visualWidth > 0 ? contentFrame.width / viewport.visualWidth : 1
        return CGRect(
            x: contentFrame.minX + (element.rect.minX - viewport.visualOffsetX) * scale,
            y: contentFrame.minY + (element.rect.minY - viewport.visualOffsetY) * scale,
            width: element.rect.width * scale, height: element.rect.height * scale)
    }

    /// Where a point on the screen is in the page: CSS pixels in the layout viewport, as
    /// `document.elementFromPoint` takes them (the inverse of `screenRect`). Nil when the point is
    /// outside `contentFrame`.
    public static func viewportPoint(of screenPoint: CGPoint, viewport: WebViewport, contentFrame: CGRect) -> CGPoint? {
        guard contentFrame.width > 0, contentFrame.contains(screenPoint) else { return nil }
        let scale = viewport.visualWidth > 0 ? contentFrame.width / viewport.visualWidth : 1
        return CGPoint(
            x: viewport.visualOffsetX + (screenPoint.x - contentFrame.minX) / scale,
            y: viewport.visualOffsetY + (screenPoint.y - contentFrame.minY) / scale)
    }

    /// The point to tap the element at: the centre of its part inside both the visual viewport and
    /// `contentFrame`. Nil when none of it is on screen (scroll it into view first).
    public static func tapPoint(of element: WebElementRect, contentFrame: CGRect) -> CGPoint? {
        guard let visible = element.visibleRect else { return nil }
        let mapped = screenRect(of: WebElementRect(rect: visible, viewport: element.viewport), contentFrame: contentFrame)
        let onScreen = mapped.intersection(contentFrame)
        guard !onScreen.isNull, !onScreen.isEmpty else { return nil }
        return CGPoint(x: onScreen.midX, y: onScreen.midY)
    }

    /// The content frame of a web view that spans the screen's width and whose page starts `top`
    /// points below the top of the screen; its height comes from the viewport. This fits Safari on
    /// iPhone in its default layout: the page starts at the bottom of the status bar (the safe
    /// area's top inset, 62 points on iPhone 17), and the floating toolbar covers the bottom. The
    /// top differs with the device and with Safari's layout (a top address bar, a scrolled page
    /// whose bars have collapsed), so measure before relying on it.
    public static func fullWidthContentFrame(viewport: WebViewport, screenWidth: CGFloat, top: CGFloat) -> CGRect {
        let scale = viewport.visualWidth > 0 ? screenWidth / viewport.visualWidth : 1
        return CGRect(x: 0, y: top, width: screenWidth, height: viewport.visualHeight * scale)
    }
}
