import CoreGraphics
import Foundation
import Testing
@testable import TetherWebInspector

@Suite struct ListingTests {
    let device = WebInspectorDevice(simulator: "SIM")

    @Test func proxyPagesBelongToTheirHostApp() {
        let apps = [
            WebInspectorApplicationRecord(identifier: "PID:1", bundleIdentifier: "dev.example.app", name: "Example"),
            WebInspectorApplicationRecord(
                identifier: "PID:2", bundleIdentifier: "com.apple.WebKit.WebContent", name: "WebContent", isProxy: true,
                hostIdentifier: "PID:1"),
        ]
        let listing = WebInspectorListing.make(
            device: device, applications: apps,
            listings: ["PID:2": [WebInspectorPageRecord(identifier: 7, title: "T", url: "file:///index.html", type: "WIRTypeWebPage")]],
            timedOut: ["PID:1"])
        #expect(listing.pages.count == 1)
        let page = listing.pages[0]
        #expect(page.id == "PID:2/7")
        #expect(page.bundleIdentifier == "dev.example.app")
        #expect(page.applicationName == "Example")
        #expect(page.kind == .page)
        #expect(listing.applications[0].listingTimedOut)
        #expect(listing.page("dev.example.app") == page)
        #expect(listing.page("7") == page)
        #expect(listing.page("PID:2/7") == page)
        #expect(listing.page("nothing") == nil)
        #expect(listing.emptyReason == nil)
    }

    @Test func emptyReasons() {
        #expect(WebInspectorListing(device: device, applications: []).emptyReason == .noApplications)
        let listing = WebInspectorListing.make(
            device: device,
            applications: [WebInspectorApplicationRecord(identifier: "PID:1", bundleIdentifier: "dev.example.app", name: "Example")],
            listings: ["PID:1": []], timedOut: [])
        #expect(listing.emptyReason == .noInspectablePages(applications: ["Example"]))
        #expect(listing.emptyReason?.description.contains("isInspectable") == true)
    }

    @Test func kindsAndWebViews() {
        #expect(WebPageKind(wireType: "WIRTypeWebPage") == .page)
        #expect(WebPageKind(wireType: "WIRTypeWeb") == .web)
        #expect(WebPageKind(wireType: "WIRTypeJavaScript") == .javaScript)
        #expect(WebPageKind(wireType: "WIRTypeSomethingElse") == .other)
        let listing = WebInspectorListing.make(
            device: device,
            applications: [WebInspectorApplicationRecord(identifier: "PID:1", bundleIdentifier: "b", name: "n")],
            listings: [
                "PID:1": [
                    WebInspectorPageRecord(identifier: 1, type: "WIRTypeJavaScript"),
                    WebInspectorPageRecord(identifier: 2, type: "WIRTypeWebPage"),
                ]
            ], timedOut: [])
        #expect(listing.webViews.map(\.pageIdentifier) == [2])
    }
}

@Suite struct ScreenMappingTests {
    let viewport = WebViewport(innerWidth: 402, innerHeight: 700, screenWidth: 402, screenHeight: 874)

    @Test func mapsIntoTheContentFrame() {
        let element = WebElementRect(rect: CGRect(x: 40, y: 200, width: 120, height: 60), viewport: viewport)
        let frame = CGRect(x: 0, y: 122, width: 402, height: 700)
        #expect(WebScreenMapping.screenRect(of: element, contentFrame: frame) == CGRect(x: 40, y: 322, width: 120, height: 60))
        #expect(WebScreenMapping.tapPoint(of: element, contentFrame: frame) == CGPoint(x: 100, y: 352))
    }

    @Test func followsPinchZoomAndClipsToTheVisiblePart() {
        // Zoomed 2x and panned: the visual viewport is half as wide and offset.
        var zoomed = viewport
        zoomed.visualWidth = 201
        zoomed.visualHeight = 350
        zoomed.visualOffsetX = 20
        zoomed.visualOffsetY = 180
        zoomed.visualScale = 2
        let element = WebElementRect(rect: CGRect(x: 40, y: 200, width: 120, height: 60), viewport: zoomed)
        let frame = CGRect(x: 0, y: 0, width: 402, height: 700)
        #expect(WebScreenMapping.screenRect(of: element, contentFrame: frame) == CGRect(x: 40, y: 40, width: 240, height: 120))

        let offscreen = WebElementRect(rect: CGRect(x: 10, y: 3000, width: 50, height: 20), viewport: viewport)
        #expect(offscreen.visibleRect == nil)
        #expect(WebScreenMapping.tapPoint(of: offscreen, contentFrame: frame) == nil)

        // Half in view: the tap goes to the middle of the visible half.
        let edge = WebElementRect(rect: CGRect(x: 0, y: 680, width: 100, height: 40), viewport: viewport)
        #expect(WebScreenMapping.tapPoint(of: edge, contentFrame: frame) == CGPoint(x: 50, y: 690))
    }

    @Test func fullWidthFrameStartsAtTop() {
        // Measured in Safari on an iPhone 17 simulator: CSS y 200 drew at screen y 262.
        let safari = WebViewport(innerWidth: 402, innerHeight: 714, screenWidth: 402, screenHeight: 874)
        let frame = WebScreenMapping.fullWidthContentFrame(viewport: safari, screenWidth: 402, top: 62)
        #expect(frame == CGRect(x: 0, y: 62, width: 402, height: 714))
        let element = WebElementRect(rect: CGRect(x: 40, y: 200, width: 120, height: 60), viewport: safari)
        #expect(WebScreenMapping.tapPoint(of: element, contentFrame: frame) == CGPoint(x: 100, y: 292))
    }

    @Test func viewportPointInvertsTheMapping() {
        let frame = CGRect(x: 0, y: 122, width: 402, height: 700)
        #expect(WebScreenMapping.viewportPoint(of: CGPoint(x: 100, y: 352), viewport: viewport, contentFrame: frame) == CGPoint(x: 100, y: 230))
        // Outside the web view: nothing to pick.
        #expect(WebScreenMapping.viewportPoint(of: CGPoint(x: 100, y: 50), viewport: viewport, contentFrame: frame) == nil)
        // Zoomed 2x and panned: a screen point maps back through the visual viewport.
        var zoomed = viewport
        zoomed.visualWidth = 201
        zoomed.visualHeight = 350
        zoomed.visualOffsetX = 20
        zoomed.visualOffsetY = 180
        zoomed.visualScale = 2
        let full = CGRect(x: 0, y: 0, width: 402, height: 700)
        #expect(WebScreenMapping.viewportPoint(of: CGPoint(x: 40, y: 40), viewport: zoomed, contentFrame: full) == CGPoint(x: 40, y: 200))
    }

    @Test func documentRectAddsScroll() {
        var scrolled = viewport
        scrolled.scrollY = 500
        let element = WebElementRect(rect: CGRect(x: 1, y: 2, width: 3, height: 4), viewport: scrolled)
        #expect(element.documentRect == CGRect(x: 1, y: 502, width: 3, height: 4))
    }
}
